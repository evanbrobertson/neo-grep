//! Bracket expressions: `[abc]`, `[a-z]`, `[!a-z]`, and POSIX classes like `[[:alpha:]]`.
//!
//! A class matches one byte, as in `globset`. A non-ASCII character in a class contributes
//! each of its UTF-8 bytes as a separate member, so it never matches a whole character.

use crate::error::GlobErrorKind;

/// A set of bytes, one bit per byte value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ByteClass {
    bits: [u64; 4],
}

const POSIX_NAMES: [&str; 12] = [
    "alnum", "alpha", "blank", "cntrl", "digit", "graph", "lower", "print", "punct", "space",
    "upper", "xdigit",
];

fn posix_contains(name: &str, byte: u8) -> bool {
    assert!(byte.is_ascii(), "POSIX classes cover ASCII only");
    assert!(
        POSIX_NAMES.contains(&name),
        "the class name is one of the twelve"
    );
    match name {
        "alnum" => byte.is_ascii_alphanumeric(),
        "alpha" => byte.is_ascii_alphabetic(),
        "blank" => byte == b' ' || byte == b'\t',
        "cntrl" => byte.is_ascii_control(),
        "digit" => byte.is_ascii_digit(),
        "graph" => byte.is_ascii_graphic(),
        "lower" => byte.is_ascii_lowercase(),
        "print" => byte.is_ascii_graphic() || byte == b' ',
        "punct" => byte.is_ascii_punctuation(),
        "space" => matches!(byte, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r'),
        "upper" => byte.is_ascii_uppercase(),
        "xdigit" => byte.is_ascii_hexdigit(),
        _ => false,
    }
}

impl ByteClass {
    fn empty() -> Self {
        Self { bits: [0; 4] }
    }

    fn insert(&mut self, byte: u8) {
        self.bits[usize::from(byte >> 6)] |= 1_u64 << (byte & 63);
    }

    pub(crate) fn contains(&self, byte: u8) -> bool {
        (self.bits[usize::from(byte >> 6)] >> (byte & 63)) & 1 == 1
    }

    fn insert_char(&mut self, character: char) {
        let mut buffer = [0_u8; 4];
        for byte in character.encode_utf8(&mut buffer).bytes() {
            self.insert(byte);
        }
    }

    fn insert_range(&mut self, start: char, end: char) {
        assert!(start <= end, "the caller rejects reversed ranges");
        match (u8::try_from(start), u8::try_from(end)) {
            (Ok(low), Ok(high)) if start.is_ascii() && end.is_ascii() => {
                assert!(low <= high);
                for byte in low..=high {
                    self.insert(byte);
                }
            }
            _ => {
                self.insert_char(start);
                self.insert_char(end);
            }
        }
    }

    fn insert_posix(&mut self, name: &str) {
        assert!(
            POSIX_NAMES.contains(&name),
            "only known classes are inserted"
        );
        for byte in 0..=127_u8 {
            if posix_contains(name, byte) {
                self.insert(byte);
            }
        }
        assert!(self.bits != [0; 4], "every POSIX class holds some byte");
    }

    fn negate(&mut self) {
        for word in &mut self.bits {
            *word = !*word;
        }
    }

    fn fold_ascii_case(&mut self) {
        for byte in b'a'..=b'z' {
            let upper = byte.to_ascii_uppercase();
            if self.contains(byte) || self.contains(upper) {
                self.insert(byte);
                self.insert(upper);
            }
        }
        let folded = (b'a'..=b'z').all(|byte| self.contains(byte) == self.contains(byte - 32));
        assert!(folded, "both cases of a letter are in or out together");
    }
}

/// The `[:name:]` at the front of `chars`, if it is a known POSIX class.
fn posix_at(chars: &[char]) -> Option<(&'static str, usize)> {
    if chars.len() < 4 || chars[0] != '[' || chars[1] != ':' {
        return None;
    }
    let end = chars
        .iter()
        .skip(2)
        .position(|&character| character == ':')?
        + 2;
    if chars.get(end + 1) != Some(&']') {
        return None;
    }
    let name: String = chars[2..end].iter().collect();
    let known = POSIX_NAMES.iter().find(|&&candidate| candidate == name)?;
    assert!(
        end + 2 <= chars.len(),
        "the closing bracket is inside the slice"
    );
    assert_eq!(chars[end + 1], ']');
    Some((known, end + 2))
}

/// Parses a class whose `[` is at `chars[0]`. Returns the class and the characters used.
pub(crate) fn parse_class(
    chars: &[char],
    case_insensitive: bool,
) -> Result<(ByteClass, usize), GlobErrorKind> {
    assert!(chars.first() == Some(&'['), "a class starts at its bracket");
    let mut class = ByteClass::empty();
    let mut index = 1;
    let negated = matches!(chars.get(index), Some('!' | '^'));
    index += usize::from(negated);
    let first = index;
    loop {
        let Some(&character) = chars.get(index) else {
            return Err(GlobErrorKind::UnclosedClass);
        };
        if character == ']' && index > first {
            break;
        }
        if let Some((name, used)) = posix_at(&chars[index..]) {
            class.insert_posix(name);
            index += used;
        } else if chars.get(index + 1) == Some(&'-') && is_range_end(chars, index + 2) {
            let end = chars[index + 2];
            if character > end {
                return Err(GlobErrorKind::InvalidRange(character, end));
            }
            class.insert_range(character, end);
            index += 3;
        } else {
            class.insert_char(character);
            index += 1;
        }
    }
    if case_insensitive {
        class.fold_ascii_case();
    }
    if negated {
        class.negate();
    }
    assert!(index < chars.len());
    Ok((class, index + 1))
}

fn is_range_end(chars: &[char], index: usize) -> bool {
    matches!(chars.get(index), Some(&character) if character != ']')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class(text: &str) -> ByteClass {
        let chars: Vec<char> = text.chars().collect();
        let (class, used) = parse_class(&chars, false).unwrap();
        assert_eq!(used, chars.len());
        class
    }

    #[test]
    fn ranges_and_negation() {
        let lower = class("[a-c]");
        assert!(lower.contains(b'a') && lower.contains(b'c') && !lower.contains(b'd'));
        let negated = class("[!a-c]");
        assert!(!negated.contains(b'b') && negated.contains(b'z'));
        assert!(class("[^x]").contains(b'y'));
    }

    #[test]
    fn leading_bracket_and_dash_are_literal() {
        assert!(class("[]]").contains(b']'));
        assert!(class("[]a]").contains(b'a'));
        let dash = class("[a-]");
        assert!(dash.contains(b'-') && dash.contains(b'a') && !dash.contains(b'b'));
        assert!(class("[-a]").contains(b'-'));
    }

    #[test]
    fn posix_classes() {
        let alpha = class("[[:alpha:]]");
        assert!(alpha.contains(b'q') && alpha.contains(b'Q') && !alpha.contains(b'1'));
        let mixed = class("[[:digit:]x]");
        assert!(mixed.contains(b'7') && mixed.contains(b'x') && !mixed.contains(b'y'));
        for (name, yes, no) in [
            ("alnum", b'9', b'-'),
            ("blank", b'\t', b'\n'),
            ("cntrl", 0x01, b'a'),
            ("graph", b'!', b' '),
            ("lower", b'a', b'A'),
            ("print", b' ', 0x01),
            ("punct", b'!', b'a'),
            ("space", b'\n', b'a'),
            ("upper", b'A', b'a'),
            ("xdigit", b'f', b'g'),
        ] {
            let set = class(&format!("[[:{name}:]]"));
            assert!(set.contains(yes) && !set.contains(no), "{name}");
        }
    }

    #[test]
    fn unknown_posix_name_is_plain_members() {
        let chars: Vec<char> = "[[:foo:]]".chars().collect();
        let (unknown, used) = parse_class(&chars, false).unwrap();
        assert_eq!(used, 8, "the first bracket closes the class");
        assert!(unknown.contains(b'[') && unknown.contains(b'f') && unknown.contains(b':'));
    }

    #[test]
    fn case_folding_covers_both_cases() {
        let chars: Vec<char> = "[A-C]".chars().collect();
        let (folded, _) = parse_class(&chars, true).unwrap();
        assert!(folded.contains(b'b') && folded.contains(b'B') && !folded.contains(b'd'));
    }

    #[test]
    fn errors() {
        let open: Vec<char> = "[abc".chars().collect();
        assert_eq!(parse_class(&open, false), Err(GlobErrorKind::UnclosedClass));
        let bang: Vec<char> = "[!]".chars().collect();
        assert_eq!(parse_class(&bang, false), Err(GlobErrorKind::UnclosedClass));
        let range: Vec<char> = "[z-a]".chars().collect();
        assert_eq!(
            parse_class(&range, false),
            Err(GlobErrorKind::InvalidRange('z', 'a'))
        );
    }

    #[test]
    fn non_ascii_members_are_bytes() {
        let accent = class("[é]");
        assert!(accent.contains(0xC3) && accent.contains(0xA9) && !accent.contains(b'e'));
    }
}
