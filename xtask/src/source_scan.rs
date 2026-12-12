//! Rust source checks that clippy does not cover: no `unsafe`, no lint `allow`, no line over
//! 100 columns.
//!
//! The scanner blanks out comments, string literals, and character literals first, so a
//! word inside text never counts and a real keyword always does.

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

/// True when the text after an `allow` names only `unsafe_code`.
fn allows_only_unsafe_code(rest: &str) -> bool {
    let compact: String = rest.chars().filter(|c| !c.is_whitespace()).collect();
    compact.starts_with("(unsafe_code)")
}

fn check_code_line(path: &str, number: usize, code: &str, audited: bool, out: &mut Vec<Violation>) {
    for (identifier, end) in identifiers(code) {
        if identifier == "unsafe" && !audited {
            let message = "`unsafe` is forbidden in every workspace crate".to_owned();
            out.push(Violation {
                path: path.to_owned(),
                line: number,
                message,
            });
        }
        let rest = code[end..].trim_start();
        let exempt = audited && allows_only_unsafe_code(rest);
        if identifier == "allow" && rest.starts_with('(') && !exempt {
            let message = "`allow(...)` hides a lint; fix the code instead".to_owned();
            out.push(Violation {
                path: path.to_owned(),
                line: number,
                message,
            });
        }
    }
}

/// Checks one Rust source file. `path` is only used in messages.
pub fn check_source(path: &str, source: &str) -> Vec<Violation> {
    check_source_as(path, source, false)
}

/// Checks the one audited file that may hold `unsafe` and `allow(unsafe_code)`. Every other
/// rule applies to it, and it must deny `unsafe_op_in_unsafe_fn`.
pub fn check_audited_source(path: &str, source: &str) -> Vec<Violation> {
    let mut violations = check_source_as(path, source, true);
    let denies = source
        .lines()
        .any(|line| line.trim() == "#![deny(unsafe_op_in_unsafe_fn)]");
    if !denies {
        violations.push(Violation {
            path: path.to_owned(),
            line: 0,
            message: "the audited file must contain `#![deny(unsafe_op_in_unsafe_fn)]`".to_owned(),
        });
    }
    violations
}

fn check_source_as(path: &str, source: &str, audited: bool) -> Vec<Violation> {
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
        check_code_line(path, number, code, audited, &mut violations);
    }
    assert!(violations.iter().all(|violation| violation.line >= 1));
    violations
}

#[cfg(test)]
mod tests {
    use super::*;

    fn messages(source: &str) -> Vec<String> {
        check_source("t.rs", source)
            .into_iter()
            .map(|violation| violation.to_string())
            .collect()
    }

    #[test]
    fn clean_code_passes() {
        assert!(messages("fn main() {}\n#![deny(unsafe_code)]\n").is_empty());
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
        assert!(messages("#![deny(unsafe_code)]\n").is_empty());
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
