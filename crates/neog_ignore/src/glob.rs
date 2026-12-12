//! Glob compiler and matcher.
//!
//! The dialect is `globset` with literal separators: `*` and `?` never cross a `/`, `**` is a
//! whole path component (`**/x`, `x/**`, `x/**/y`), `[a-z]` and `[!a-z]` are one-byte classes,
//! `{a,b}` is alternation, and `\` escapes. Matching works on bytes, so a path that is not UTF-8
//! still matches. Case folding is ASCII only.

use crate::class::{ByteClass, parse_class};
use crate::error::{GlobError, GlobErrorKind};

/// Most alternatives that brace groups may multiply out to.
const MAX_ALTERNATIVES: usize = 1_024;

/// One element of a compiled glob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Token {
    /// A run of literal bytes. Never empty.
    Lit(Vec<u8>),
    /// `?`: one byte that is not `/`.
    Any,
    /// `*`: any run of bytes that holds no `/`.
    Star,
    /// A leading `**/`: any number of leading components.
    RecPrefix,
    /// A trailing `/**`: a `/` and everything after it.
    RecSuffix,
    /// An inner `/**/`: one `/`, or any components between two.
    RecMiddle,
    /// A bracket expression.
    Class(ByteClass),
}

/// A compiled glob. Brace groups are expanded, so it holds one token list per alternative.
#[derive(Debug, Clone)]
pub struct Glob {
    alternatives: Vec<Vec<Token>>,
    case_insensitive: bool,
}

impl Glob {
    /// Compiles `pattern`.
    pub fn new(pattern: &str, case_insensitive: bool) -> Result<Self, GlobError> {
        let wrap = |kind| GlobError {
            glob: pattern.to_owned(),
            kind,
        };
        let expanded = expand_alternates(pattern).map_err(wrap)?;
        assert!(
            !expanded.is_empty(),
            "expansion yields at least one pattern"
        );
        let mut alternatives = Vec::with_capacity(expanded.len());
        for text in &expanded {
            alternatives.push(tokenize(text, case_insensitive).map_err(wrap)?);
        }
        assert_eq!(
            alternatives.len(),
            expanded.len(),
            "one token list per expansion"
        );
        assert!(alternatives.len() <= MAX_ALTERNATIVES);
        Ok(Self {
            alternatives,
            case_insensitive,
        })
    }

    /// True when `text` matches as a whole.
    pub fn is_match(&self, text: &[u8]) -> bool {
        let case_insensitive = self.case_insensitive;
        self.alternatives
            .iter()
            .any(|tokens| tokens_match(tokens, text, case_insensitive))
    }

    pub(crate) fn into_alternatives(self) -> Vec<Vec<Token>> {
        self.alternatives
    }
}

fn product(left: &[String], right: &[String]) -> Result<Vec<String>, GlobErrorKind> {
    assert!(left.len() <= MAX_ALTERNATIVES && right.len() <= MAX_ALTERNATIVES);
    if left.len().saturating_mul(right.len()) > MAX_ALTERNATIVES {
        return Err(GlobErrorKind::TooManyAlternates);
    }
    let mut joined = Vec::with_capacity(left.len() * right.len());
    for head in left {
        for tail in right {
            joined.push(format!("{head}{tail}"));
        }
    }
    assert_eq!(joined.len(), left.len() * right.len());
    Ok(joined)
}

fn push_all(patterns: &mut [String], character: char) {
    for pattern in patterns {
        pattern.push(character);
    }
}

struct Expander {
    chars: Vec<char>,
    pos: usize,
}

impl Expander {
    /// The raw text of the class at `pos`, which is kept whole so `{` and `,` inside it stay
    /// literal. A class that does not parse takes the rest of the pattern.
    fn class_text(&mut self) -> String {
        assert_eq!(
            self.chars.get(self.pos),
            Some(&'['),
            "a class starts at its bracket"
        );
        let rest = &self.chars[self.pos..];
        let used = parse_class(rest, false).map_or(rest.len(), |(_, used)| used);
        let text: String = rest[..used].iter().collect();
        self.pos += used;
        assert!(!text.is_empty());
        text
    }

    fn sequence(&mut self, in_group: bool) -> Result<Vec<String>, GlobErrorKind> {
        assert!(self.pos <= self.chars.len());
        let mut acc = vec![String::new()];
        while let Some(&character) = self.chars.get(self.pos) {
            match character {
                ',' | '}' if in_group => return Ok(acc),
                '}' => return Err(GlobErrorKind::UnopenedAlternates),
                '{' => {
                    self.pos += 1;
                    let group = self.group()?;
                    assert!(!group.is_empty(), "a group has at least one alternative");
                    acc = product(&acc, &group)?;
                }
                '\\' => {
                    push_all(&mut acc, '\\');
                    self.pos += 1;
                    if let Some(&escaped) = self.chars.get(self.pos) {
                        push_all(&mut acc, escaped);
                        self.pos += 1;
                    }
                }
                '[' => {
                    let text = self.class_text();
                    for pattern in &mut acc {
                        pattern.push_str(&text);
                    }
                }
                _ => {
                    push_all(&mut acc, character);
                    self.pos += 1;
                }
            }
        }
        assert!(!acc.is_empty(), "a sequence yields at least one pattern");
        if in_group {
            Err(GlobErrorKind::UnclosedAlternates)
        } else {
            Ok(acc)
        }
    }

    fn group(&mut self) -> Result<Vec<String>, GlobErrorKind> {
        assert!(self.pos > 0, "a group follows its opening brace");
        let mut alternatives: Vec<String> = Vec::new();
        loop {
            alternatives.extend(self.sequence(true)?);
            if alternatives.len() > MAX_ALTERNATIVES {
                return Err(GlobErrorKind::TooManyAlternates);
            }
            let separator = self.chars.get(self.pos).copied();
            assert!(
                matches!(separator, Some(',' | '}')),
                "a group ends at , or }}"
            );
            self.pos += 1;
            if separator == Some('}') {
                assert!(!alternatives.is_empty());
                return Ok(alternatives);
            }
        }
    }
}

/// Expands every `{a,b}` group into separate patterns, left to right.
fn expand_alternates(pattern: &str) -> Result<Vec<String>, GlobErrorKind> {
    let mut parser = Expander {
        chars: pattern.chars().collect(),
        pos: 0,
    };
    let expanded = parser.sequence(false)?;
    assert_eq!(parser.pos, parser.chars.len());
    assert!(!expanded.is_empty() && expanded.len() <= MAX_ALTERNATIVES);
    Ok(expanded)
}

struct Tokenizer<'a> {
    chars: &'a [char],
    pos: usize,
    tokens: Vec<Token>,
    case_insensitive: bool,
}

impl Tokenizer<'_> {
    fn push_char(&mut self, character: char) {
        assert!(self.pos <= self.chars.len());
        let mut buffer = [0_u8; 4];
        let encoded = character.encode_utf8(&mut buffer).as_bytes();
        assert!(!encoded.is_empty() && encoded.len() <= 4);
        if let Some(Token::Lit(bytes)) = self.tokens.last_mut() {
            bytes.extend_from_slice(encoded);
        } else {
            self.tokens.push(Token::Lit(encoded.to_vec()));
        }
    }

    fn prev_is_separator(&self) -> bool {
        matches!(self.tokens.last(), Some(Token::Lit(bytes)) if bytes.last() == Some(&b'/'))
    }

    fn pop_separator(&mut self) {
        assert!(self.prev_is_separator());
        let before = self.tokens.len();
        if let Some(Token::Lit(bytes)) = self.tokens.last_mut() {
            bytes.pop();
            if bytes.is_empty() {
                self.tokens.pop();
            }
        }
        assert!(self.tokens.len() == before || self.tokens.len() + 1 == before);
    }

    /// `*` or `**`, with `globset`'s rule that `**` is special only as a whole component.
    fn star(&mut self) {
        let before = self.tokens.len();
        self.star_tokens();
        assert!(
            self.pos <= self.chars.len(),
            "the scan stays inside the pattern"
        );
        assert!(
            self.tokens.len() >= before.saturating_sub(1),
            "at most the slash is replaced"
        );
    }

    fn star_tokens(&mut self) {
        assert!(self.pos < self.chars.len());
        assert_eq!(self.chars.get(self.pos), Some(&'*'));
        self.pos += 1;
        if self.chars.get(self.pos) != Some(&'*') {
            self.tokens.push(Token::Star);
            return;
        }
        self.pos += 1;
        let next = self.chars.get(self.pos).copied();
        if self.tokens.is_empty() {
            if matches!(next, None | Some('/')) {
                self.tokens.push(Token::RecPrefix);
                self.pos += usize::from(next.is_some());
            } else {
                self.tokens.extend([Token::Star, Token::Star]);
            }
            return;
        }
        match next {
            None if self.prev_is_separator() => {
                self.pop_separator();
                self.tokens.push(Token::RecSuffix);
            }
            Some('/') if self.prev_is_separator() => {
                self.pos += 1;
                self.pop_separator();
                self.tokens.push(Token::RecMiddle);
            }
            _ => self.tokens.extend([Token::Star, Token::Star]),
        }
    }

    fn class(&mut self) -> Result<(), GlobErrorKind> {
        assert_eq!(self.chars.get(self.pos), Some(&'['));
        let (class, used) = parse_class(&self.chars[self.pos..], self.case_insensitive)?;
        self.tokens.push(Token::Class(class));
        self.pos += used;
        assert!(self.pos <= self.chars.len());
        Ok(())
    }
}

fn tokenize(pattern: &str, case_insensitive: bool) -> Result<Vec<Token>, GlobErrorKind> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut tokenizer = Tokenizer {
        chars: &chars,
        pos: 0,
        tokens: Vec::new(),
        case_insensitive,
    };
    while let Some(&character) = chars.get(tokenizer.pos) {
        match character {
            '?' => {
                tokenizer.tokens.push(Token::Any);
                tokenizer.pos += 1;
            }
            '*' => tokenizer.star(),
            '[' => tokenizer.class()?,
            '\\' => {
                let escaped = chars.get(tokenizer.pos + 1);
                tokenizer.push_char(*escaped.ok_or(GlobErrorKind::DanglingEscape)?);
                tokenizer.pos += 2;
            }
            other => {
                tokenizer.push_char(other);
                tokenizer.pos += 1;
            }
        }
    }
    assert_eq!(tokenizer.pos, chars.len());
    assert_eq!(tokenizer.tokens.is_empty(), pattern.is_empty());
    Ok(tokenizer.tokens)
}

/// True when `tokens` match all of `text`.
pub(crate) fn tokens_match(mut tokens: &[Token], mut text: &[u8], ci: bool) -> bool {
    while let Some((token, rest)) = tokens.split_first() {
        match token {
            Token::Lit(bytes) => {
                assert!(!bytes.is_empty(), "a literal run is never empty");
                let Some(head) = text.get(..bytes.len()) else {
                    return false;
                };
                let equal = if ci {
                    head.eq_ignore_ascii_case(bytes)
                } else {
                    head == bytes.as_slice()
                };
                if !equal {
                    return false;
                }
                text = &text[bytes.len()..];
            }
            Token::Any => match text.split_first() {
                Some((&byte, tail)) if byte != b'/' => text = tail,
                _ => return false,
            },
            Token::Class(class) => match text.split_first() {
                Some((&byte, tail)) if byte != b'/' && class.contains(byte) => text = tail,
                _ => return false,
            },
            Token::Star => return star_match(rest, text, ci),
            Token::RecPrefix => return rest.is_empty() || rec_prefix_match(rest, text, ci),
            Token::RecSuffix => return rest.is_empty() && text.first() == Some(&b'/'),
            Token::RecMiddle => return rec_middle_match(rest, text, ci),
        }
        tokens = rest;
    }
    assert!(
        tokens.is_empty(),
        "the loop ends only when every token is used"
    );
    text.is_empty()
}

fn star_match(rest: &[Token], text: &[u8], ci: bool) -> bool {
    let limit = text
        .iter()
        .position(|&byte| byte == b'/')
        .unwrap_or(text.len());
    assert!(limit <= text.len());
    if rest.is_empty() {
        return limit == text.len();
    }
    assert!(!rest.is_empty());
    let needed = match rest.first() {
        Some(Token::Lit(bytes)) if !ci => Some(bytes[0]),
        _ => None,
    };
    (0..=limit).rev().any(|skip| {
        let viable = needed.is_none_or(|byte| text.get(skip) == Some(&byte));
        viable && tokens_match(rest, &text[skip..], ci)
    })
}

fn rec_prefix_match(rest: &[Token], text: &[u8], ci: bool) -> bool {
    assert!(!rest.is_empty(), "a bare ** is handled by the caller");
    if tokens_match(rest, text, ci) {
        return true;
    }
    let mut slashes = text.iter().enumerate().filter(|&(_, &byte)| byte == b'/');
    slashes.any(|(index, _)| tokens_match(rest, &text[index + 1..], ci))
}

fn rec_middle_match(rest: &[Token], text: &[u8], ci: bool) -> bool {
    if text.first() != Some(&b'/') {
        return false;
    }
    assert!(!text.is_empty());
    assert_eq!(text[0], b'/');
    if tokens_match(rest, &text[1..], ci) {
        return true;
    }
    let mut slashes = text
        .iter()
        .enumerate()
        .skip(1)
        .filter(|&(_, &byte)| byte == b'/');
    slashes.any(|(index, _)| tokens_match(rest, &text[index + 1..], ci))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glob(pattern: &str) -> Glob {
        Glob::new(pattern, false).unwrap()
    }

    fn matches(pattern: &str, text: &str) -> bool {
        glob(pattern).is_match(text.as_bytes())
    }

    #[test]
    fn star_and_question_stop_at_separators() {
        assert!(matches("*.rs", "main.rs"));
        assert!(matches("*.rs", ".rs"));
        assert!(!matches("*.rs", "src/main.rs"));
        assert!(matches("a?c", "abc"));
        assert!(!matches("a?c", "a/c"));
        assert!(!matches("a?c", "ac"));
        assert!(matches("a*b*c", "aXXbYYc"));
        assert!(!matches("a*b*c", "aXXbYY"));
    }

    #[test]
    fn question_matches_one_byte_not_one_character() {
        assert!(matches("?.txt", "e.txt"));
        assert!(!matches("?.txt", "é.txt"));
        assert!(matches("??.txt", "é.txt"));
    }

    #[test]
    fn recursive_prefix_suffix_and_middle() {
        assert!(matches("**/foo", "foo"));
        assert!(matches("**/foo", "a/b/foo"));
        assert!(!matches("**/foo", "a/b/foobar"));
        assert!(matches("a/**", "a/b"));
        assert!(matches("a/**", "a/b/c"));
        assert!(!matches("a/**", "a"));
        assert!(matches("a/**/b", "a/b"));
        assert!(matches("a/**/b", "a/x/y/b"));
        assert!(!matches("a/**/b", "ab"));
        assert!(matches("**", "anything/at/all"));
        assert!(matches("a**", "abc"));
        assert!(!matches("a**", "a/c"));
        assert!(matches("a**b", "axxb"));
    }

    #[test]
    fn classes() {
        assert!(matches("[a-c]x", "bx"));
        assert!(!matches("[a-c]x", "dx"));
        assert!(matches("[!a-c]x", "dx"));
        assert!(matches("[^a-c]x", "dx"));
        assert!(!matches("[!a-c]x", "/x"));
        assert!(matches("[[:digit:]]*", "1abc"));
        assert!(!matches("[[:digit:]]*", "abc"));
        assert!(matches("[[:alpha:][:digit:]]1", "a1"));
        assert!(matches("[[]x]", "[x]"));
    }

    #[test]
    fn braces_expand_and_nest() {
        assert!(matches("*.{rs,toml}", "Cargo.toml"));
        assert!(matches("*.{rs,toml}", "lib.rs"));
        assert!(!matches("*.{rs,toml}", "lib.c"));
        assert!(matches("*{1,2}", "a1"));
        assert!(matches("*.{txt,}", "a."));
        assert!(matches("{a,{b,c}}x", "cx"));
        assert!(matches("x[{]y", "x{y"));
        assert!(matches("x[,]y", "x,y"));
        assert!(matches("{a,b}{c,d}", "bc"));
    }

    #[test]
    fn escapes_make_specials_literal() {
        assert!(matches("a\\*b", "a*b"));
        assert!(!matches("a\\*b", "axb"));
        assert!(matches("\\{a\\}", "{a}"));
        assert!(matches("\\[x", "[x"));
    }

    #[test]
    fn case_insensitive_is_ascii_only() {
        let folded = Glob::new("É.TXT", true).unwrap();
        assert!(!folded.is_match("é.txt".as_bytes()));
        let ascii = Glob::new("*.RS", true).unwrap();
        assert!(ascii.is_match(b"main.rs"));
        let class = Glob::new("[A-C]x", true).unwrap();
        assert!(class.is_match(b"bX"));
    }

    #[test]
    fn invalid_patterns_report_globset_messages() {
        let cases = [
            ("[", "unclosed character class; missing ']'"),
            ("[]", "unclosed character class; missing ']'"),
            ("[!]", "unclosed character class; missing ']'"),
            ("[z-a]", "invalid range; 'z' > 'a'"),
            (
                "a}",
                "unopened alternate group; missing '{' (maybe escape '}' with '[}]'?)",
            ),
            (
                "{a,b",
                "unclosed alternate group; missing '}' (maybe escape '{' with '[{]'?)",
            ),
            ("a\\", "dangling '\\'"),
        ];
        for (pattern, message) in cases {
            let error = Glob::new(pattern, false).unwrap_err();
            assert_eq!(error.kind.to_string(), message, "{pattern}");
            assert_eq!(error.glob, pattern);
        }
    }

    #[test]
    fn brace_blowup_is_an_error_not_a_hang() {
        let pattern = "{a,b}".repeat(11);
        let error = Glob::new(&pattern, false).unwrap_err();
        assert_eq!(error.kind, GlobErrorKind::TooManyAlternates);
    }

    #[test]
    fn matching_is_bytewise_for_invalid_utf8() {
        assert!(glob("*.txt").is_match(b"\xff.txt"));
        assert!(glob("?.txt").is_match(b"\xff.txt"));
    }
}
