//! The decision for one directory entry: command-line globs, ignore files, types, hidden.
//!
//! The order follows `rg`. A command-line glob that matches decides at once. Otherwise the
//! ignore sources are consulted from `.rgignore` down to `--ignore-file`, and the first source
//! with any match decides. A `!` match there keeps the entry unless a file type then rejects
//! it. Hidden entries go last, and only when nothing matched.

use memchr::memchr;

use crate::node::{
    Anchor, IgnoreNode, LEVEL_CLI, LEVEL_EXCLUDE, LEVEL_EXPLICIT, LEVEL_GITIGNORE, LEVEL_GLOBAL,
    LEVEL_HIDDEN, LEVEL_IGNORE, LEVEL_RGIGNORE,
};
use crate::ruleset::{Hit, RuleSet, Verdict};

/// What the rules say about an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgnoreDecision {
    /// No rule excludes the entry. Visit it.
    Matched,
    /// A rule excludes the entry. Skip it, and do not enter it if it is a directory.
    Ignored,
    /// A `!` rule keeps the entry although an ignore source or the hidden rule would not.
    Whitelisted,
}

/// A decision and the rule behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchOutcome {
    /// What to do with the entry.
    pub decision: IgnoreDecision,
    /// The precedence level of the deciding source, or 0 when no rule matched.
    pub level: u8,
    /// Position of the deciding rule in its source, or 0 when no rule matched.
    pub rule_index: u32,
}

impl MatchOutcome {
    const NONE: Self = Self {
        decision: IgnoreDecision::Matched,
        level: 0,
        rule_index: 0,
    };

    fn new(decision: IgnoreDecision, level: u8, rule_index: u32) -> Self {
        Self {
            decision,
            level,
            rule_index,
        }
    }

    /// True when the entry must be skipped.
    pub fn is_ignored(&self) -> bool {
        self.decision == IgnoreDecision::Ignored
    }
}

/// One entry to decide on.
#[derive(Debug, Clone, Copy)]
pub struct EntryRef<'a> {
    /// The file name.
    pub name: &'a [u8],
    /// The path from the walk root, without the root: `a/b/name`.
    pub rel: &'a [u8],
    /// The path as the walk prints it, root included.
    pub display: &'a [u8],
    /// The entry is a directory, or a symlink to one that is being followed.
    pub is_dir: bool,
}

/// The ignore-file sources, in precedence order.
const SOURCE_LEVELS: [u8; 4] = [LEVEL_RGIGNORE, LEVEL_IGNORE, LEVEL_GITIGNORE, LEVEL_EXCLUDE];

/// The path of `rel` after its first `count` components.
fn skip_components(rel: &[u8], count: u32) -> &[u8] {
    assert!(
        !rel.starts_with(b"/"),
        "a relative path has no leading slash"
    );
    let mut rest = rel;
    for _ in 0..count {
        match memchr(b'/', rest) {
            Some(index) => rest = &rest[index + 1..],
            None => return &[],
        }
    }
    assert!(rest.len() <= rel.len());
    rest
}

struct SourceHit {
    level: u8,
    hit: Hit,
}

impl IgnoreNode {
    /// Decides on an entry by name alone. Only valid when [`has_path_rules`] is false: no
    /// relative path is built and no scratch is touched.
    ///
    /// [`has_path_rules`]: Self::has_path_rules
    pub fn match_basename(&self, name: &[u8], is_dir: bool) -> MatchOutcome {
        assert!(!name.is_empty(), "a name is never empty");
        assert!(
            !self.has_path_rules,
            "the fast path needs a chain without path rules"
        );
        let entry = EntryRef {
            name,
            rel: &[],
            display: &[],
            is_dir,
        };
        self.match_entry(&entry, &mut Vec::new())
    }

    /// The decision for an entry that no rule can match, or `None` when a rule might. It looks
    /// at the name alone and costs two bit tests, so a caller can skip building a path.
    ///
    /// Only the hidden-file rule is left to apply: no command-line glob or file type is active,
    /// and no ignore source on the chain has a rule that can end the way `name` ends.
    pub fn match_unruled(&self, name: &[u8]) -> Option<MatchOutcome> {
        assert!(!name.is_empty(), "a name is never empty");
        let shared = &*self.shared;
        if !shared.cli_rules_free || self.ends.admits_end_of(name) {
            return None;
        }
        let hidden = name.first() == Some(&b'.');
        if shared.hide_hidden && hidden {
            return Some(MatchOutcome::new(IgnoreDecision::Ignored, LEVEL_HIDDEN, 0));
        }
        Some(MatchOutcome::NONE)
    }

    /// Decides on an entry. `scratch` holds paths assembled for rules above the walk root, and
    /// it keeps its capacity between calls.
    pub fn match_entry(&self, entry: &EntryRef<'_>, scratch: &mut Vec<u8>) -> MatchOutcome {
        assert!(!entry.name.contains(&b'/'), "a name is one path component");
        assert!(entry.rel.is_empty() || entry.rel.ends_with(entry.name));
        assert!(entry.display.is_empty() || entry.display.ends_with(entry.name));
        if let Some(outcome) = self.match_unruled(entry.name) {
            return outcome;
        }
        let shared = &*self.shared;
        let overrides = shared
            .overrides
            .matched(entry.name, entry.display, entry.is_dir);
        if let Some(verdict) = overrides {
            return cli_outcome(verdict);
        }
        let mut kept = MatchOutcome::NONE;
        if let Some(found) = self.find_source_hit(entry, scratch) {
            match found.hit.verdict() {
                Verdict::Ignore => {
                    let index = found.hit.rule_index;
                    return MatchOutcome::new(IgnoreDecision::Ignored, found.level, index);
                }
                Verdict::Whitelist => {
                    let index = found.hit.rule_index;
                    kept = MatchOutcome::new(IgnoreDecision::Whitelisted, found.level, index);
                }
            }
        }
        match shared.types.matched(entry.name, entry.is_dir) {
            Some(Verdict::Ignore) => return cli_ignored(),
            Some(Verdict::Whitelist) => kept = cli_outcome(Verdict::Whitelist),
            None => {}
        }
        let hidden = entry.name.first() == Some(&b'.');
        if kept == MatchOutcome::NONE && shared.hide_hidden && hidden {
            return MatchOutcome::new(IgnoreDecision::Ignored, LEVEL_HIDDEN, 0);
        }
        kept
    }

    fn find_in(&self, set: &RuleSet, entry: &EntryRef<'_>, scratch: &mut Vec<u8>) -> Option<Hit> {
        if !set.has_path_rules() {
            return set.find(entry.name, None, entry.is_dir);
        }
        assert!(self.has_path_rules, "a node with path rules says so");
        match &self.anchor {
            Anchor::Below(depth) => {
                let rel = skip_components(entry.rel, *depth);
                assert!(
                    rel.is_empty() || rel.ends_with(entry.name),
                    "rel is a suffix of the path"
                );
                set.find(entry.name, Some(rel), entry.is_dir)
            }
            Anchor::Above(tail) => {
                assert!(
                    !tail.is_empty(),
                    "an ancestor is at least one component above"
                );
                scratch.clear();
                scratch.extend_from_slice(tail);
                scratch.push(b'/');
                scratch.extend_from_slice(entry.rel);
                set.find(entry.name, Some(scratch), entry.is_dir)
            }
        }
    }

    /// Fills the sources this node adds. A source that already hit, or any source of higher
    /// precedence that did, is not consulted again. `.gitignore` and the exclude file are
    /// consulted only while `use_git` holds.
    fn probe_local(
        &self,
        entry: &EntryRef<'_>,
        scratch: &mut Vec<u8>,
        slots: &mut [Option<Hit>; 4],
        use_git: bool,
    ) {
        assert!(
            !use_git || self.any_git,
            "git sources apply only inside a repository"
        );
        assert_eq!(self.local.len(), slots.len());
        for (slot, source) in self.local.iter().enumerate() {
            let Some(set) = source else { continue };
            if (slot >= 2 && !use_git) || slots[..=slot].iter().any(Option::is_some) {
                continue;
            }
            slots[slot] = self.find_in(set, entry, scratch);
        }
    }

    fn find_source_hit(&self, entry: &EntryRef<'_>, scratch: &mut Vec<u8>) -> Option<SourceHit> {
        assert!(!entry.name.is_empty());
        let mut slots: [Option<Hit>; 4] = [None; 4];
        let mut saw_git = false;
        let mut cursor = Some(self);
        while let Some(node) = cursor {
            node.probe_local(entry, scratch, &mut slots, self.any_git && !saw_git);
            if slots[0].is_some() {
                break;
            }
            saw_git |= node.has_git;
            cursor = node.parent.as_deref();
        }
        assert!(self.any_git || (slots[2].is_none() && slots[3].is_none()));
        for (slot, level) in slots.iter().zip(SOURCE_LEVELS) {
            if let Some(hit) = slot {
                return Some(SourceHit { level, hit: *hit });
            }
        }
        self.find_global(entry)
    }

    /// The global gitignore, then `--ignore-file` sources. Both match the path as walked.
    fn find_global(&self, entry: &EntryRef<'_>) -> Option<SourceHit> {
        let shared = &*self.shared;
        let display = entry.display.strip_prefix(b"./").unwrap_or(entry.display);
        assert!(display.is_empty() || display.ends_with(entry.name));
        assert!(!display.starts_with(b"./") || entry.display.starts_with(b"././"));
        let lookup = |set: &RuleSet| set.find(entry.name, Some(display), entry.is_dir);
        if self.any_git {
            if let Some(hit) = shared.global.as_ref().and_then(lookup) {
                return Some(SourceHit {
                    level: LEVEL_GLOBAL,
                    hit,
                });
            }
        }
        let hit = shared.explicit.iter().rev().find_map(lookup)?;
        Some(SourceHit {
            level: LEVEL_EXPLICIT,
            hit,
        })
    }
}

fn cli_outcome(verdict: Verdict) -> MatchOutcome {
    match verdict {
        Verdict::Ignore => cli_ignored(),
        Verdict::Whitelist => MatchOutcome::new(IgnoreDecision::Whitelisted, LEVEL_CLI, 0),
    }
}

fn cli_ignored() -> MatchOutcome {
    MatchOutcome::new(IgnoreDecision::Ignored, LEVEL_CLI, 0)
}
