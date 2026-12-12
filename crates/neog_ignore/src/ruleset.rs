//! Compiled rule sets: gitignore syntax, split into tiers that run cheapest first.
//!
//! Every rule keeps its position in the source file. A lookup wants the last rule that
//! matches, so it runs the tiers in order and stops as soon as the best rule found beats every
//! rule left in the later tiers.

use crate::ends::EndFilter;
use crate::error::GlobError;
use crate::glob::{Glob, Token, tokens_match};
use crate::hash::NameMap;

/// Tiers, in lookup order: exact name, extension, name prefix, name glob, path glob.
const TIER_COUNT: usize = 5;
const TIER_EXACT: usize = 0;
const TIER_EXTENSION: usize = 1;
const TIER_PREFIX: usize = 2;
const TIER_GLOB: usize = 3;
const TIER_PATH: usize = 4;

/// One gitignore line, after the syntax around the glob is stripped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LineSpec {
    /// A leading `!`.
    pub(crate) negated: bool,
    /// A trailing `/`: the rule applies to directories only.
    pub(crate) dir_only: bool,
    /// The glob holds a `/` or starts with one, so it matches a path, not a name.
    pub(crate) anchored: bool,
    /// The glob text.
    pub(crate) pattern: String,
}

/// Parses one gitignore line. `None` for comments and blank lines.
pub(crate) fn parse_line(line: &str) -> Option<LineSpec> {
    if line.starts_with('#') {
        return None;
    }
    let mut line = line;
    if !line.ends_with("\\ ") {
        line = line.trim_end();
    }
    let mut negated = false;
    let mut is_absolute = false;
    if line.starts_with("\\!") || line.starts_with("\\#") {
        line = &line[1..];
    } else {
        if let Some(rest) = line.strip_prefix('!') {
            negated = true;
            line = rest;
        }
        if let Some(rest) = line.strip_prefix('/') {
            is_absolute = true;
            line = rest;
        }
    }
    let mut dir_only = false;
    if let Some(rest) = line.strip_suffix('/') {
        dir_only = true;
        line = rest.strip_suffix('\\').unwrap_or(rest);
    }
    if line.is_empty() {
        return None;
    }
    let anchored = is_absolute || line.contains('/');
    let mut pattern = line.to_owned();
    if pattern.ends_with("/**") {
        pattern.push_str("/*");
    }
    assert!(!pattern.is_empty());
    assert!(!(dir_only && pattern.ends_with('/') && pattern.len() == 1) || anchored);
    Some(LineSpec {
        negated,
        dir_only,
        anchored,
        pattern,
    })
}

/// Properties of one rule, indexed by its position in the set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rule {
    negated: bool,
    dir_only: bool,
}

/// What a matching rule does to the entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Drop the entry.
    Ignore,
    /// Keep the entry, and skip the sources of lower precedence.
    Whitelist,
}

/// The rule that won a lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    /// Position of the rule in its source, counted from 0.
    pub rule_index: u32,
    /// The rule starts with `!`.
    pub is_negated: bool,
}

impl Hit {
    /// A plain ignore source: a match drops the entry, a negated match keeps it.
    pub(crate) fn verdict(self) -> Verdict {
        if self.is_negated {
            Verdict::Whitelist
        } else {
            Verdict::Ignore
        }
    }
}

#[derive(Debug)]
struct Seq {
    tokens: Vec<Token>,
    index: u32,
    case_insensitive: bool,
}

impl Seq {
    /// Adds the endings of an entry name that matches this sequence. A name holds no `/`, so
    /// the part of a closing literal after its last `/` is what the name ends with. A
    /// sequence that closes with a wildcard, or with a `/`, can end any way.
    fn add_ends(&self, filter: &mut EndFilter) {
        let Some(Token::Lit(bytes)) = self.tokens.last() else {
            return filter.allow_any();
        };
        match bytes.rsplit(|&byte| byte == b'/').next() {
            Some(tail) if !tail.is_empty() => filter.add_tail(tail, self.case_insensitive),
            _ => filter.allow_any(),
        }
    }
}

/// A parsed set of rules from one source.
#[derive(Debug, Default)]
pub struct RuleSet {
    rules: Vec<Rule>,
    exact: NameMap<Vec<u32>>,
    extension: NameMap<Vec<(u32, Vec<u8>)>>,
    prefix: Vec<(Vec<u8>, u32)>,
    globs: Vec<Seq>,
    paths: Vec<Seq>,
    max_after: [Option<u32>; TIER_COUNT],
    /// The endings of an entry name that matches some rule.
    ends: EndFilter,
}

enum Placement {
    Name(Vec<Token>),
    Path(Vec<Token>),
}

/// Decides whether an alternative can be matched against the entry name alone.
fn place(tokens: Vec<Token>, anchored: bool) -> Placement {
    assert!(
        tokens
            .iter()
            .skip(1)
            .all(|token| *token != Token::RecPrefix),
        "** leads only"
    );
    if tokens == [Token::RecPrefix] {
        return Placement::Name(vec![Token::Star]);
    }
    let skip = usize::from(anchored && tokens.first() == Some(&Token::RecPrefix));
    if anchored && skip == 0 {
        return Placement::Path(tokens);
    }
    let simple = tokens[skip..].iter().all(|token| match token {
        Token::Lit(bytes) => !bytes.contains(&b'/'),
        Token::Any | Token::Star | Token::Class(_) => true,
        Token::RecPrefix | Token::RecSuffix | Token::RecMiddle => false,
    });
    if !simple {
        return Placement::Path(tokens);
    }
    let mut body = tokens;
    body.drain(..skip);
    Placement::Name(body)
}

/// Builds a [`RuleSet`] one rule at a time.
#[derive(Debug, Default)]
pub struct RuleSetBuilder {
    set: RuleSet,
}

impl RuleSetBuilder {
    /// An empty builder.
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn add_spec(
        &mut self,
        spec: &LineSpec,
        case_insensitive: bool,
    ) -> Result<(), GlobError> {
        assert!(
            !spec.pattern.is_empty(),
            "the line parser drops empty patterns"
        );
        let glob = Glob::new(&spec.pattern, case_insensitive)?;
        let index = u32::try_from(self.set.rules.len()).unwrap_or(u32::MAX);
        assert!(index < u32::MAX, "rule indexes fit in 32 bits");
        self.set.rules.push(Rule {
            negated: spec.negated,
            dir_only: spec.dir_only,
        });
        let alternatives = glob.into_alternatives();
        assert!(!alternatives.is_empty());
        for tokens in alternatives {
            match place(tokens, spec.anchored) {
                Placement::Name(body) => self.add_name(index, body, case_insensitive),
                Placement::Path(full) => self.set.paths.push(Seq {
                    tokens: full,
                    index,
                    case_insensitive,
                }),
            }
        }
        Ok(())
    }

    fn add_name(&mut self, index: u32, body: Vec<Token>, case_insensitive: bool) {
        assert!(
            body.iter()
                .all(|token| !matches!(token, Token::RecPrefix | Token::RecSuffix))
        );
        assert!(
            (index as usize) < self.set.rules.len(),
            "the rule exists before it is placed"
        );
        let set = &mut self.set;
        match (&body[..], case_insensitive) {
            ([Token::Lit(name)], false) => set.exact.entry(name.clone()).or_default().push(index),
            ([Token::Star, Token::Lit(suffix)], false) if suffix.first() == Some(&b'.') => {
                let dot = suffix.iter().rposition(|&byte| byte == b'.').unwrap_or(0);
                let key = suffix[dot + 1..].to_vec();
                set.extension
                    .entry(key)
                    .or_default()
                    .push((index, suffix.clone()));
            }
            ([Token::Lit(start), Token::Star], false) => set.prefix.push((start.clone(), index)),
            _ => set.globs.push(Seq {
                tokens: body,
                index,
                case_insensitive,
            }),
        }
    }

    /// Adds one gitignore line. Comments and blank lines add nothing.
    pub fn add_line(&mut self, line: &str, case_insensitive: bool) -> Result<(), GlobError> {
        match parse_line(line) {
            Some(spec) => self.add_spec(&spec, case_insensitive),
            None => Ok(()),
        }
    }

    /// Adds a name-only glob, as file types do. It never carries a `/`.
    pub fn add_name_glob(&mut self, glob: &str, negated: bool) -> Result<(), GlobError> {
        assert!(!glob.is_empty(), "a type glob is not empty");
        let spec = LineSpec {
            negated,
            dir_only: false,
            anchored: false,
            pattern: glob.to_owned(),
        };
        let before = self.set.rules.len();
        let added = self.add_spec(&spec, false);
        assert_eq!(self.set.rules.len(), before + usize::from(added.is_ok()));
        added
    }

    /// Rules added so far.
    pub fn len(&self) -> usize {
        self.set.rules.len()
    }

    /// True when no rule was added.
    pub fn is_empty(&self) -> bool {
        self.set.rules.is_empty()
    }

    /// Finishes the set.
    pub fn build(mut self) -> RuleSet {
        let set = &mut self.set;
        let top = |indexes: &mut dyn Iterator<Item = u32>| indexes.max();
        let tier_max = [
            top(&mut set.exact.values().flatten().copied()),
            top(&mut set.extension.values().flatten().map(|entry| entry.0)),
            top(&mut set.prefix.iter().map(|entry| entry.1)),
            top(&mut set.globs.iter().map(|seq| seq.index)),
            top(&mut set.paths.iter().map(|seq| seq.index)),
        ];
        let mut later = None;
        for tier in (0..TIER_COUNT).rev() {
            set.max_after[tier] = later;
            later = later.max(tier_max[tier]);
        }
        assert!(set.max_after[TIER_COUNT - 1].is_none());
        set.ends = name_ends(set);
        let top_index = set.rules.len().checked_sub(1);
        assert!(
            later.map(|index| index as usize) <= top_index,
            "no tier holds a missing rule"
        );
        self.set
    }
}

/// The endings an entry name can have and still match some rule of the set.
fn name_ends(set: &RuleSet) -> EndFilter {
    let mut filter = EndFilter::EMPTY;
    for name in set.exact.keys() {
        filter.add_tail(name, false);
    }
    for suffix in set.extension.values().flatten().map(|entry| &entry.1) {
        filter.add_tail(suffix, false);
    }
    if !set.prefix.is_empty() {
        filter.allow_any();
    }
    for seq in set.globs.iter().chain(&set.paths) {
        seq.add_ends(&mut filter);
    }
    filter
}

impl RuleSet {
    /// Parses the bytes of an ignore file. Lines that are not UTF-8 are skipped, and a bad glob
    /// is skipped with a message in the second value.
    pub fn from_ignore_file(contents: &[u8], case_insensitive: bool) -> (Self, Vec<String>) {
        let contents = contents.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(contents);
        let mut builder = RuleSetBuilder::new();
        let mut warnings = Vec::new();
        for (number, raw) in contents.split(|&byte| byte == b'\n').enumerate() {
            let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
            let Ok(line) = std::str::from_utf8(raw) else {
                continue;
            };
            if let Err(error) = builder.add_line(line, case_insensitive) {
                warnings.push(format!("line {}: {error}", number + 1));
            }
        }
        assert!(warnings.len() <= number_of_lines(contents));
        assert!(builder.len() <= number_of_lines(contents));
        (builder.build(), warnings)
    }

    /// True when some rule needs the path, not just the entry name.
    pub fn has_path_rules(&self) -> bool {
        !self.paths.is_empty()
    }

    /// Number of rules.
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    /// True when the set holds no rule.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    fn admits(&self, index: u32, is_dir: bool) -> bool {
        assert!((index as usize) < self.rules.len());
        let rule = &self.rules[index as usize];
        is_dir || !rule.dir_only
    }

    fn exact_hit(&self, name: &[u8], is_dir: bool) -> Option<u32> {
        assert!(!name.is_empty(), "a name is never empty");
        let indexes = self.exact.get(name)?;
        assert!(
            indexes.windows(2).all(|pair| pair[0] < pair[1]),
            "indexes ascend"
        );
        indexes
            .iter()
            .rev()
            .copied()
            .find(|&index| self.admits(index, is_dir))
    }

    fn extension_hit(&self, name: &[u8], is_dir: bool) -> Option<u32> {
        assert!(!name.is_empty());
        if self.extension.is_empty() {
            return None;
        }
        let dot = memchr::memrchr(b'.', name)?;
        let entries = self.extension.get(&name[dot + 1..])?;
        assert!(!entries.is_empty(), "a key has at least one rule");
        let mut best = None;
        for (index, suffix) in entries {
            if name.ends_with(suffix) && self.admits(*index, is_dir) {
                best = best.max(Some(*index));
            }
        }
        best
    }

    fn prefix_hit(&self, name: &[u8], is_dir: bool) -> Option<u32> {
        assert!(self.prefix.iter().all(|(start, _)| !start.is_empty()));
        let mut best = None;
        for (start, index) in &self.prefix {
            if name.starts_with(start) && self.admits(*index, is_dir) {
                best = best.max(Some(*index));
            }
        }
        best
    }

    fn seq_hit(&self, seqs: &[Seq], text: &[u8], is_dir: bool) -> Option<u32> {
        assert!(
            seqs.iter()
                .all(|seq| (seq.index as usize) < self.rules.len())
        );
        let mut best = None;
        for seq in seqs {
            let better = best < Some(seq.index);
            if better && self.admits(seq.index, is_dir) {
                if tokens_match(&seq.tokens, text, seq.case_insensitive) {
                    best = Some(seq.index);
                }
            }
        }
        assert!(best.is_none_or(|index| (index as usize) < self.rules.len()));
        best
    }

    /// The last rule that matches the entry, or `None`. `path` is the entry's path relative to
    /// the directory that holds the source, and it is required when [`has_path_rules`].
    ///
    /// [`has_path_rules`]: Self::has_path_rules
    pub fn find(&self, name: &[u8], path: Option<&[u8]>, is_dir: bool) -> Option<Hit> {
        if self.rules.is_empty() {
            return None;
        }
        assert!(
            path.is_some() || self.paths.is_empty(),
            "path rules need a path"
        );
        assert!(!name.is_empty(), "a name is never empty");
        if !self.ends.admits_end_of(name) {
            return None;
        }
        let mut best = self.find_by_name(name, is_dir);
        if best > self.max_after[TIER_GLOB] {
            return self.hit(best);
        }
        if let Some(path) = path {
            best = best.max(self.seq_hit(&self.paths, path, is_dir));
        }
        assert!(self.max_after[TIER_PATH].is_none());
        self.hit(best)
    }

    /// The endings an entry name can have when some rule matches it. A name that ends any other
    /// way matches no rule of this set.
    pub(crate) fn ends(&self) -> EndFilter {
        self.ends
    }

    /// The best rule of the tiers that look at the name, stopping as soon as no later tier can
    /// beat it. The caller checks `max_after[TIER_GLOB]` for the result.
    fn find_by_name(&self, name: &[u8], is_dir: bool) -> Option<u32> {
        let mut best = self.exact_hit(name, is_dir);
        if best > self.max_after[TIER_EXACT] {
            return best;
        }
        best = best.max(self.extension_hit(name, is_dir));
        if best > self.max_after[TIER_EXTENSION] {
            return best;
        }
        best = best.max(self.prefix_hit(name, is_dir));
        if best > self.max_after[TIER_PREFIX] {
            return best;
        }
        best.max(self.seq_hit(&self.globs, name, is_dir))
    }

    fn hit(&self, index: Option<u32>) -> Option<Hit> {
        let index = index?;
        Some(Hit {
            rule_index: index,
            is_negated: self.rules[index as usize].negated,
        })
    }
}

fn number_of_lines(contents: &[u8]) -> usize {
    memchr::memchr_iter(b'\n', contents).count() + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(text: &str) -> RuleSet {
        let (set, warnings) = RuleSet::from_ignore_file(text.as_bytes(), false);
        assert!(warnings.is_empty(), "{warnings:?}");
        set
    }

    fn verdict(set: &RuleSet, path: &str, is_dir: bool) -> Option<bool> {
        let name = path.rsplit('/').next().unwrap();
        set.find(name.as_bytes(), Some(path.as_bytes()), is_dir)
            .map(|hit| !hit.is_negated)
    }

    #[test]
    fn comments_blank_lines_and_escapes() {
        let rules = set("# comment\n\n\\#hash\n\\!bang\nspace\\ \ntrail   \n");
        assert_eq!(verdict(&rules, "#hash", false), Some(true));
        assert_eq!(verdict(&rules, "!bang", false), Some(true));
        assert_eq!(verdict(&rules, "space ", false), Some(true));
        assert_eq!(verdict(&rules, "trail", false), Some(true));
        assert_eq!(verdict(&rules, "comment", false), None);
        assert_eq!(rules.len(), 4);
    }

    #[test]
    fn negation_and_last_rule_wins() {
        let rules = set("*.log\n!keep.log\nkeep.log\n");
        assert_eq!(verdict(&rules, "a.log", false), Some(true));
        assert_eq!(verdict(&rules, "keep.log", false), Some(true));
        let rules = set("*.log\n!keep.log\n");
        assert_eq!(verdict(&rules, "keep.log", false), Some(false));
    }

    #[test]
    fn directory_only_rules_skip_files() {
        let rules = set("build/\n");
        assert_eq!(verdict(&rules, "build", true), Some(true));
        assert_eq!(verdict(&rules, "build", false), None);
        assert_eq!(verdict(&rules, "src/build", true), Some(true));
    }

    #[test]
    fn slash_anchors_the_rule_to_its_directory() {
        let rules = set("/top\nmid/leaf\n");
        assert_eq!(verdict(&rules, "top", false), Some(true));
        assert_eq!(verdict(&rules, "deep/top", false), None);
        assert_eq!(verdict(&rules, "mid/leaf", false), Some(true));
        assert_eq!(verdict(&rules, "x/mid/leaf", false), None);
        assert!(rules.has_path_rules());
    }

    #[test]
    fn unanchored_rules_match_names_at_any_depth() {
        let rules = set("*.pyc\nnode_modules\nfoo*\n**/gen\n");
        assert!(!rules.has_path_rules());
        assert_eq!(verdict(&rules, "a/b/c.pyc", false), Some(true));
        assert_eq!(verdict(&rules, "a/node_modules", true), Some(true));
        assert_eq!(verdict(&rules, "x/foobar", false), Some(true));
        assert_eq!(verdict(&rules, "x/gen", true), Some(true));
        assert_eq!(verdict(&rules, "x/other", false), None);
    }

    #[test]
    fn double_star_forms() {
        let rules = set("a/**\nb/**/c\n**/d/e\n");
        assert_eq!(verdict(&rules, "a/x", false), Some(true));
        assert_eq!(verdict(&rules, "a/x/y", false), Some(true));
        assert_eq!(verdict(&rules, "a", true), None);
        assert_eq!(verdict(&rules, "b/c", false), Some(true));
        assert_eq!(verdict(&rules, "b/m/n/c", false), Some(true));
        assert_eq!(verdict(&rules, "d/e", false), Some(true));
        assert_eq!(verdict(&rules, "q/d/e", false), Some(true));
    }

    #[test]
    fn tier_short_circuit_keeps_file_order() {
        let rules = set("!a.rs\n*.rs\n");
        assert_eq!(verdict(&rules, "a.rs", false), Some(true));
        let rules = set("*.rs\n!a.rs\n");
        assert_eq!(verdict(&rules, "a.rs", false), Some(false));
        let rules = set("a*\n!ab*c\n");
        assert_eq!(verdict(&rules, "abxc", false), Some(false));
        let rules = set("/p/q\n!z\nq\n");
        assert_eq!(verdict(&rules, "p/q", false), Some(true));
        let rules = set("q\n/p/q\n!p/q\n");
        assert_eq!(verdict(&rules, "p/q", false), Some(false));
    }

    #[test]
    fn invalid_utf8_lines_and_bom_and_crlf() {
        let contents = b"\xEF\xBB\xBFone\r\n\xFF.txt\ntwo\n\xFF*\nthree\n";
        let (rules, warnings) = RuleSet::from_ignore_file(contents, false);
        assert!(warnings.is_empty());
        assert_eq!(rules.len(), 3);
        for name in ["one", "two", "three"] {
            assert!(rules.find(name.as_bytes(), None, false).is_some(), "{name}");
        }
        assert!(rules.find(b"\xFF.txt", None, false).is_none());
    }

    #[test]
    fn bad_glob_lines_warn_and_do_not_stop_loading() {
        let (rules, warnings) = RuleSet::from_ignore_file(b"[\nok\n", false);
        assert_eq!(rules.len(), 1);
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].starts_with("line 1: error parsing glob '['"),
            "{warnings:?}"
        );
    }

    #[test]
    fn case_insensitive_sets_fold_ascii() {
        let (rules, _) = RuleSet::from_ignore_file(b"README\n*.MD\n", true);
        assert!(rules.find(b"readme", None, false).is_some());
        assert!(rules.find(b"x.md", None, false).is_some());
        let (strict, _) = RuleSet::from_ignore_file(b"README\n", false);
        assert!(strict.find(b"readme", None, false).is_none());
    }

    #[test]
    fn the_ending_filter_never_rejects_a_name_a_rule_matches() {
        let rules =
            set("inner/x\n/top_*.txt\ndocs/gen-*.md\n**/.cache/state.json\nbuild/\n*.o\nz\n");
        for (path, expected) in [
            ("inner/x", true),
            ("top_1.txt", true),
            ("docs/gen-a.md", true),
            ("a/b/.cache/state.json", true),
            ("build", true),
            ("lib.o", true),
            ("a/z", true),
            ("inner/y", false),
            ("sub/inner/x", false),
            ("top_1.rs", false),
            ("plain.md", false),
            ("a/b/.cache/state.yaml", false),
        ] {
            let verdict = verdict(&rules, path, true);
            assert_eq!(verdict.is_some(), expected, "{path}");
        }
    }

    #[test]
    fn the_ending_filter_folds_case_for_case_insensitive_sets() {
        let (rules, _) = RuleSet::from_ignore_file(b"docs/Read.ME\n*.Log\n", true);
        assert!(
            rules
                .find(b"read.me", Some(b"docs/read.me"), false)
                .is_some()
        );
        assert!(rules.find(b"A.LOG", Some(b"x/A.LOG"), false).is_some());
        assert!(rules.find(b"A.LOT", Some(b"x/A.LOT"), false).is_none());
    }

    #[test]
    fn a_wildcard_tail_leaves_the_ending_filter_open() {
        let rules = set("prefix*\nsrc/**\n");
        assert!(
            rules
                .find(b"prefix-anything", Some(b"prefix-anything"), false)
                .is_some()
        );
        assert!(rules.find(b"deep", Some(b"src/a/deep"), false).is_some());
        assert!(rules.find(b"other", Some(b"lib/other"), false).is_none());
    }

    #[test]
    fn line_parser_matches_gitignore_rules() {
        assert_eq!(parse_line("#x"), None);
        assert_eq!(parse_line("   "), None);
        assert_eq!(parse_line("/"), None);
        let spec = parse_line("!/a/b/").unwrap();
        assert!(spec.negated && spec.dir_only && spec.anchored);
        assert_eq!(spec.pattern, "a/b");
        assert_eq!(parse_line("a/**").unwrap().pattern, "a/**/*");
        assert!(!parse_line("name").unwrap().anchored);
    }
}
