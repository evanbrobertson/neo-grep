//! Rust source checks that clippy does not cover: `unsafe` only in `neog_sys` and only with a
//! `// SAFETY:` comment, no lint `allow`, no line over 100 columns.
//!
//! The scanner blanks out comments, string literals, and character literals first, so a
//! word inside text never counts and a real keyword always does.

/// Files under this path (relative to the workspace root) may hold `unsafe`.
pub const SYS_PATH_PREFIX: &str = "crates/neog_sys/";

/// The comment that must sit directly above every `unsafe` in `neog_sys`.
const SAFETY_COMMENT: &str = "// SAFETY:";

/// Longest line in columns, counted in Unicode scalar values.
pub const MAX_LINE_COLUMNS: usize = 100;

/// One broken rule at one place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// File the violation is in, as shown to the user.
    pub path: String,
    /// One-based line number, or 0 for a whole-file finding.
    pub line: usize,
    /// What is wrong.
    pub message: String,
}

impl std::fmt::Display for Violation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 {
            write!(formatter, "{}: {}", self.path, self.message)
        } else {
            write!(formatter, "{}:{}: {}", self.path, self.line, self.message)
        }
    }
}

struct Scanner {
    chars: Vec<char>,
    position: usize,
    output: String,
}

fn is_identifier_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

impl Scanner {
    fn new(source: &str) -> Self {
        Self {
            chars: source.chars().collect(),
            position: 0,
            output: String::new(),
        }
    }

    fn peek(&self, offset: usize) -> Option<char> {
        self.chars.get(self.position + offset).copied()
    }

    /// Copies the current character as code.
    fn keep(&mut self) {
        if let Some(character) = self.peek(0) {
            self.output.push(character);
        }
        self.position += 1;
    }

    /// Replaces the current character with a space, keeping newlines so line numbers hold.
    fn blank(&mut self) {
        if let Some(character) = self.peek(0) {
            self.output.push(if character == '\n' { '\n' } else { ' ' });
        }
        self.position += 1;
    }

    fn skip_line_comment(&mut self) {
        while self.peek(0).is_some_and(|character| character != '\n') {
            self.blank();
        }
    }

    fn skip_block_comment(&mut self) {
        let mut depth = 0_usize;
        while self.peek(0).is_some() {
            if self.peek(0) == Some('/') && self.peek(1) == Some('*') {
                depth += 1;
                self.blank();
                self.blank();
            } else if self.peek(0) == Some('*') && self.peek(1) == Some('/') {
                depth -= 1;
                self.blank();
                self.blank();
                if depth == 0 {
                    return;
                }
            } else {
                self.blank();
            }
        }
    }

    fn skip_string(&mut self) {
        assert_eq!(self.peek(0), Some('"'));
        self.blank();
        while let Some(character) = self.peek(0) {
            self.blank();
            if character == '\\' {
                self.blank();
            } else if character == '"' {
                return;
            }
        }
    }

    /// Returns the number of `#` marks when a raw string starts here, else `None`.
    fn raw_string_hashes(&self) -> Option<usize> {
        if self.peek(0) != Some('r') {
            return None;
        }
        let previous = self
            .position
            .checked_sub(1)
            .and_then(|index| self.chars.get(index));
        let is_prefix = matches!(previous, Some('b' | 'c'));
        if previous.is_some_and(|character| is_identifier_char(*character)) && !is_prefix {
            return None;
        }
        let mut hashes = 0;
        while self.peek(1 + hashes) == Some('#') {
            hashes += 1;
        }
        (self.peek(1 + hashes) == Some('"')).then_some(hashes)
    }

    fn skip_raw_string(&mut self, hashes: usize) {
        for _ in 0..hashes + 2 {
            self.blank();
        }
        while self.peek(0).is_some() {
            let closes = self.peek(0) == Some('"')
                && (1..=hashes).all(|offset| self.peek(offset) == Some('#'));
            self.blank();
            if closes {
                for _ in 0..hashes {
                    self.blank();
                }
                return;
            }
        }
    }

    /// Blanks a character literal and leaves a lifetime alone.
    fn skip_char_or_lifetime(&mut self) {
        assert_eq!(self.peek(0), Some('\''));
        let is_escape = self.peek(1) == Some('\\');
        let is_plain = self.peek(2) == Some('\'') && self.peek(1) != Some('\'');
        if !is_escape && !is_plain {
            self.keep();
            return;
        }
        self.blank();
        while let Some(character) = self.peek(0) {
            self.blank();
            if character == '\\' {
                self.blank();
            } else if character == '\'' {
                return;
            }
        }
    }
}

/// Returns `source` with comments, strings, and character literals replaced by spaces.
pub fn blank_non_code(source: &str) -> String {
    let mut scanner = Scanner::new(source);
    while let Some(character) = scanner.peek(0) {
        if character == '/' && scanner.peek(1) == Some('/') {
            scanner.skip_line_comment();
        } else if character == '/' && scanner.peek(1) == Some('*') {
            scanner.skip_block_comment();
        } else if let Some(hashes) = scanner.raw_string_hashes() {
            scanner.skip_raw_string(hashes);
        } else if character == '"' {
            scanner.skip_string();
        } else if character == '\'' {
            scanner.skip_char_or_lifetime();
        } else {
            scanner.keep();
        }
    }
    assert_eq!(scanner.output.chars().count(), source.chars().count());
    scanner.output
}

/// Yields `(identifier, byte_offset_after_it)` for every identifier in `line`.
fn identifiers(line: &str) -> Vec<(&str, usize)> {
    let mut found = Vec::new();
    let mut start: Option<usize> = None;
    for (index, character) in line.char_indices() {
        match (start, is_identifier_char(character)) {
            (None, true) => start = Some(index),
            (Some(begin), false) => {
                found.push((&line[begin..index], index));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(begin) = start {
        found.push((&line[begin..], line.len()));
    }
    found
}

fn check_allow(path: &str, number: usize, code: &str, out: &mut Vec<Violation>) {
    for (identifier, end) in identifiers(code) {
        if identifier == "allow" && code[end..].trim_start().starts_with('(') {
            let message = "`allow(...)` hides a lint; fix the code instead".to_owned();
            out.push(Violation {
                path: path.to_owned(),
                line: number,
                message,
            });
        }
    }
}

/// What follows an `unsafe` keyword.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Block,
    Function,
    Impl,
    Trait,
    Other,
}

/// How many `unsafe` keywords a set of files holds, by what they introduce.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UnsafeCounts {
    pub blocks: usize,
    pub functions: usize,
    pub impls: usize,
    /// `unsafe trait`, `unsafe extern`, and `#[unsafe(...)]`.
    pub other: usize,
}

impl UnsafeCounts {
    pub fn add(&mut self, other: Self) {
        self.blocks += other.blocks;
        self.functions += other.functions;
        self.impls += other.impls;
        self.other += other.other;
    }

    fn record(&mut self, kind: Kind) {
        match kind {
            Kind::Block => self.blocks += 1,
            Kind::Function => self.functions += 1,
            Kind::Impl => self.impls += 1,
            Kind::Trait | Kind::Other => self.other += 1,
        }
    }
}

/// One `unsafe` keyword in blanked code.
struct Site {
    line: usize,
    kind: Kind,
    /// `pub unsafe fn` or `pub unsafe trait`: an unsafe API for other crates.
    is_public_api: bool,
}

fn starts_with_word(text: &str, word: &str) -> bool {
    text.strip_prefix(word)
        .is_some_and(|rest| !rest.starts_with(is_identifier_char))
}

fn ends_with_word(text: &str, word: &str) -> bool {
    text.strip_suffix(word)
        .is_some_and(|rest| !rest.ends_with(is_identifier_char))
}

fn kind_after(rest: &str) -> Kind {
    let rest = rest.trim_start();
    if rest.starts_with('{') {
        return Kind::Block;
    }
    if starts_with_word(rest, "fn") {
        return Kind::Function;
    }
    if starts_with_word(rest, "impl") {
        return Kind::Impl;
    }
    if starts_with_word(rest, "trait") {
        return Kind::Trait;
    }
    // `unsafe extern "C" fn` (the string is blanked): a function, not a foreign block.
    let after_extern = rest.strip_prefix("extern").map(str::trim_start);
    if after_extern.is_some_and(|after| starts_with_word(after, "fn")) {
        return Kind::Function;
    }
    Kind::Other
}

/// True when only bare `pub` (not `pub(crate)`) precedes the `unsafe` at the end of `before`.
fn is_bare_pub_before(before: &str) -> bool {
    let mut text = before.trim_end();
    loop {
        if let Some(rest) = text
            .strip_suffix("const")
            .or_else(|| text.strip_suffix("async"))
        {
            text = rest.trim_end();
        } else {
            return ends_with_word(text, "pub");
        }
    }
}

/// Every `unsafe` keyword in `blanked`, in order.
fn unsafe_sites(blanked: &str) -> Vec<Site> {
    let mut sites = Vec::new();
    let mut line = 1_usize;
    let mut counted_to = 0_usize;
    for (identifier, end) in identifiers(blanked) {
        if identifier != "unsafe" {
            continue;
        }
        let start = end - identifier.len();
        line += blanked[counted_to..start].matches('\n').count();
        counted_to = start;
        let kind = kind_after(&blanked[end..]);
        let is_api_kind = matches!(kind, Kind::Function | Kind::Trait);
        let is_public_api = is_api_kind && is_bare_pub_before(&blanked[..start]);
        sites.push(Site {
            line,
            kind,
            is_public_api,
        });
    }
    sites
}

/// True when the comment lines directly above line `number` (one-based) include a
/// `// SAFETY:` line. Attribute lines between the comment and the item do not break the
/// "directly above" rule; a blank line or code does.
fn has_safety_comment(lines: &[&str], number: usize) -> bool {
    assert!(number >= 1 && number <= lines.len());
    for line in lines[..number - 1].iter().rev().map(|line| line.trim()) {
        if line.starts_with("#[") {
            continue;
        }
        let is_plain_comment =
            line.starts_with("//") && !line.starts_with("///") && !line.starts_with("//!");
        if !is_plain_comment {
            return false;
        }
        if line.starts_with(SAFETY_COMMENT) {
            return true;
        }
    }
    false
}

fn check_unsafe_everywhere(path: &str, sites: &[Site], out: &mut Vec<Violation>) {
    for site in sites {
        let message = "`unsafe` is forbidden in every workspace crate".to_owned();
        out.push(Violation {
            path: path.to_owned(),
            line: site.line,
            message,
        });
    }
}

fn check_unsafe_in_sys(path: &str, source: &str, sites: &[Site], out: &mut Vec<Violation>) {
    let lines: Vec<&str> = source.lines().collect();
    for site in sites {
        if !has_safety_comment(&lines, site.line) {
            let message = format!("`unsafe` needs a `{SAFETY_COMMENT}` comment directly above it");
            out.push(Violation {
                path: path.to_owned(),
                line: site.line,
                message,
            });
        }
        if site.is_public_api {
            let message = "`pub unsafe` item: the `neog_sys` API must be safe".to_owned();
            out.push(Violation {
                path: path.to_owned(),
                line: site.line,
                message,
            });
        }
    }
}

/// The result of scanning one source file.
pub struct SourceScan {
    pub violations: Vec<Violation>,
    pub unsafe_counts: UnsafeCounts,
}

/// Scans one Rust source file. `path` is relative to the workspace root; it decides whether
/// `unsafe` is allowed and is shown in messages.
pub fn scan_source(path: &str, source: &str) -> SourceScan {
    let mut violations = Vec::new();
    let blanked = blank_non_code(source);
    for (index, (raw, code)) in source.lines().zip(blanked.lines()).enumerate() {
        let number = index + 1;
        let columns = raw.chars().count();
        if columns > MAX_LINE_COLUMNS {
            let message = format!("line is {columns} columns; the limit is {MAX_LINE_COLUMNS}");
            violations.push(Violation {
                path: path.to_owned(),
                line: number,
                message,
            });
        }
        check_allow(path, number, code, &mut violations);
    }
    let sites = unsafe_sites(&blanked);
    let mut unsafe_counts = UnsafeCounts::default();
    if path.starts_with(SYS_PATH_PREFIX) {
        check_unsafe_in_sys(path, source, &sites, &mut violations);
        for site in &sites {
            unsafe_counts.record(site.kind);
        }
    } else {
        check_unsafe_everywhere(path, &sites, &mut violations);
    }
    violations.sort_by_key(|violation| violation.line);
    assert!(violations.iter().all(|violation| violation.line >= 1));
    SourceScan {
        violations,
        unsafe_counts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_source(path: &str, source: &str) -> Vec<Violation> {
        scan_source(path, source).violations
    }

    fn messages(source: &str) -> Vec<String> {
        check_source("t.rs", source)
            .into_iter()
            .map(|violation| violation.to_string())
            .collect()
    }

    #[test]
    fn clean_code_passes() {
        assert!(messages("fn main() {}\n#![forbid(unsafe_code)]\n").is_empty());
    }

    #[test]
    fn unsafe_block_function_and_impl_fail() {
        for source in [
            "fn f() { unsafe { g() } }\n",
            "unsafe fn f() {}\n",
            "unsafe impl Send for T {}\n",
            "extern \"C\" { }\nunsafe extern \"C\" { }\n",
        ] {
            assert!(!messages(source).is_empty(), "{source}");
        }
        assert_eq!(
            messages("\n\nfn f() { unsafe {} }\n"),
            ["t.rs:3: `unsafe` is forbidden in every workspace crate"]
        );
    }

    #[test]
    fn allow_attributes_fail() {
        for source in [
            "#[allow(dead_code)]\nfn f() {}\n",
            "#![allow(clippy::all)]\n",
            "#[cfg_attr(test, allow(unused))]\nfn f() {}\n",
            "#[allow (dead_code)]\nfn f() {}\n",
        ] {
            assert_eq!(messages(source).len(), 1, "{source}");
        }
    }

    #[test]
    fn long_lines_fail_by_columns_not_bytes() {
        let exactly = format!("// {}\n", "x".repeat(MAX_LINE_COLUMNS - 3));
        assert!(messages(&exactly).is_empty());
        let over = format!("// {}\n", "x".repeat(MAX_LINE_COLUMNS - 2));
        assert_eq!(messages(&over).len(), 1);
        let multibyte = format!("// {}\n", "é".repeat(MAX_LINE_COLUMNS - 3));
        assert!(multibyte.len() > MAX_LINE_COLUMNS);
        assert!(messages(&multibyte).is_empty());
    }

    #[test]
    fn words_inside_text_do_not_count() {
        let source = concat!(
            "// unsafe and allow(x) in a comment\n",
            "/* unsafe /* nested allow(y) */ still comment unsafe */\n",
            "const A: &str = \"unsafe allow(z) \\\" unsafe\";\n",
            "const B: &str = r#\"unsafe \" allow(q)\"#;\n",
            "const C: &[u8] = br\"unsafe\";\n",
            "const D: char = '\\'';\n",
            "fn f<'a>(x: &'a str) -> &'a str { x }\n",
            "/// docs mention unsafe\n",
        );
        assert!(messages(source).is_empty(), "{:?}", messages(source));
    }

    #[test]
    fn code_after_text_on_the_same_line_still_counts() {
        assert_eq!(messages("let s = \"x\"; unsafe { f() }\n").len(), 1);
        assert_eq!(messages("let c = 'a'; unsafe { f() }\n").len(), 1);
        assert_eq!(messages("/* c */ unsafe { f() }\n").len(), 1);
    }

    #[test]
    fn identifiers_that_contain_the_word_pass() {
        assert!(messages("fn unsafe_code_ok() { let allowed = 1; let _ = allowed; }\n").is_empty());
        assert!(messages("#![forbid(unsafe_code)]\n").is_empty());
    }

    const SYS_FILE: &str = "crates/neog_sys/src/x.rs";

    fn sys_messages(source: &str) -> Vec<String> {
        check_source(SYS_FILE, source)
            .into_iter()
            .map(|violation| violation.to_string())
            .collect()
    }

    #[test]
    fn unsafe_is_allowed_only_under_the_sys_crate() {
        let documented = "// SAFETY: ok\nunsafe { g() }\n";
        assert!(sys_messages(documented).is_empty());
        for path in [
            "crates/neog_search/src/x.rs",
            "crates/neog_sys_extra/src/x.rs",
            "crates/neog_sys.rs",
            "xtask/src/x.rs",
            "x.rs",
        ] {
            let found: Vec<String> = check_source(path, documented)
                .iter()
                .map(ToString::to_string)
                .collect();
            let expected = format!("{path}:2: `unsafe` is forbidden in every workspace crate");
            assert_eq!(found, [expected], "{path}");
        }
    }

    #[test]
    fn every_unsafe_in_sys_needs_a_safety_comment_directly_above() {
        for source in [
            "// SAFETY: why\nunsafe { f() }\n",
            "// SAFETY: why\n// more\nunsafe { f() }\n",
            "// note\n// SAFETY: why\n// more\nlet x = unsafe { f() };\n",
            "// SAFETY: why\n#[inline]\nunsafe fn f() {}\n",
            "// SAFETY: why\nunsafe impl Send for T {}\n",
            "    // SAFETY: why\n    unsafe { f() }\n",
        ] {
            assert!(
                sys_messages(source).is_empty(),
                "{source}: {:?}",
                sys_messages(source)
            );
        }
        for source in [
            "unsafe { f() }\n",
            "unsafe fn f() {}\n",
            "unsafe impl Send for T {}\n",
            "fn f() {}\n\nunsafe { f() }\n",
            "// SAFETY: why\n\nunsafe { f() }\n",
            "// SAFETY: why\nlet y = 1;\nunsafe { f() }\n",
            "// safety: why\nunsafe { f() }\n",
            "// no reason here\nunsafe { f() }\n",
            "/// SAFETY: a doc comment is not a justification\nunsafe { f() }\n",
            "/* SAFETY: why */\nunsafe { f() }\n",
            "unsafe { f() } // SAFETY: why\n",
        ] {
            assert_eq!(sys_messages(source).len(), 1, "{source}");
        }
        assert_eq!(
            sys_messages("fn f() {}\n\nunsafe { f() }\n"),
            ["crates/neog_sys/src/x.rs:3: `unsafe` needs a `// SAFETY:` comment directly above it"]
        );
    }

    #[test]
    fn each_unsafe_in_sys_is_judged_on_its_own() {
        let source = "// SAFETY: a\nunsafe { f() }\nunsafe { g() }\n// SAFETY: b\nunsafe { h() }\n";
        assert_eq!(sys_messages(source).len(), 1);
        assert!(sys_messages(source)[0].contains(":3:"));
    }

    #[test]
    fn public_unsafe_items_fail_in_sys() {
        for source in [
            "pub unsafe fn f() {}\n",
            "pub const unsafe fn f() {}\n",
            "pub async unsafe fn f() {}\n",
            "pub unsafe extern \"C\" fn f() {}\n",
            "pub unsafe trait T {}\n",
            "impl S {\n    // SAFETY: why\n    pub unsafe fn f(&self) {}\n}\n",
        ] {
            let documented = format!("// SAFETY: why\n{source}");
            let found = sys_messages(&documented);
            assert_eq!(found.len(), 1, "{source}: {found:?}");
            assert!(found[0].contains("`pub unsafe` item"), "{found:?}");
        }
        let split = sys_messages("// SAFETY: why\npub\n// SAFETY: why\nunsafe fn f() {}\n");
        assert_eq!(split.len(), 1, "{split:?}");
        assert!(split[0].contains("`pub unsafe` item"), "{split:?}");
        for source in [
            "unsafe fn f() {}\n",
            "pub(crate) unsafe fn f() {}\n",
            "pub(super) unsafe fn f() {}\n",
            "pub fn f() { unsafe { g() } }\n",
            "pub unsafe_name fn f() {}\n",
            "pub struct S; unsafe impl Send for S {}\n",
        ] {
            let documented = format!("// SAFETY: why\n{source}");
            assert!(sys_messages(&documented).is_empty(), "{source}");
        }
    }

    #[test]
    fn allow_and_long_lines_still_fail_in_sys() {
        let source = "#[allow(dead_code)]\n// SAFETY: why\nunsafe { f() }\n";
        let found = sys_messages(source);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("allow(...)"));
        let long = format!("// {}\n", "x".repeat(120));
        assert_eq!(sys_messages(&long).len(), 1);
    }

    #[test]
    fn unsafe_words_in_text_do_not_need_comments_in_sys() {
        let source = "// unsafe here\nconst A: &str = \"unsafe\";\nfn unsafe_code() {}\n";
        assert!(sys_messages(source).is_empty());
    }

    #[test]
    fn unsafe_keywords_are_counted_by_kind_in_sys_only() {
        let source = concat!(
            "// SAFETY: a\nunsafe { f() }\n",
            "// SAFETY: b\nunsafe { g() }\n",
            "// SAFETY: c\nunsafe fn h() {}\n",
            "// SAFETY: d\nunsafe impl Send for T {}\n",
            "// SAFETY: e\nunsafe trait U {}\n",
            "// SAFETY: f\nunsafe extern \"C\" fn i() {}\n",
            "// SAFETY: g\nunsafe extern \"C\" { }\n",
        );
        let counts = scan_source(SYS_FILE, source).unsafe_counts;
        let expected = UnsafeCounts {
            blocks: 2,
            functions: 2,
            impls: 1,
            other: 2,
        };
        assert_eq!(counts, expected);
        let elsewhere = scan_source("crates/neog_search/src/x.rs", source);
        assert_eq!(elsewhere.unsafe_counts, UnsafeCounts::default());
        assert_eq!(elsewhere.violations.len(), 7);
    }

    #[test]
    fn blanking_keeps_length_and_line_numbers() {
        let source = "a /* x\ny */ b \"s\ns\" c\n";
        let blanked = blank_non_code(source);
        assert_eq!(blanked.lines().count(), source.lines().count());
        assert_eq!(blanked.chars().count(), source.chars().count());
        assert!(blanked.starts_with("a "));
    }
}
