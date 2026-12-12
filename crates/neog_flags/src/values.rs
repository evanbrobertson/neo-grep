//! Parsers for the values that flags take: numbers, sizes, escapes, and choices.
//!
//! Every parser returns the detail text of an error. The caller prefixes it with the flag
//! name, so a message reads `error parsing flag --max-count: value is not a valid number`.

use std::borrow::Cow;
use std::ffi::{OsStr, OsString};

use neog_common::{ColorChoice, RegexEngineChoice, SortConfig, SortDirection, SortField};

/// The bytes of an argument. On Unix this is exact; elsewhere it is the UTF-8 form.
#[cfg(unix)]
pub(crate) fn os_bytes(value: &OsStr) -> Cow<'_, [u8]> {
    use std::os::unix::ffi::OsStrExt;
    Cow::Borrowed(value.as_bytes())
}

#[cfg(not(unix))]
pub(crate) fn os_bytes(value: &OsStr) -> Cow<'_, [u8]> {
    Cow::Owned(value.to_string_lossy().into_owned().into_bytes())
}

/// An argument built from bytes. On Unix this is exact; elsewhere invalid UTF-8 is replaced.
#[cfg(unix)]
pub(crate) fn os_from_bytes(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(bytes.to_vec())
}

#[cfg(not(unix))]
pub(crate) fn os_from_bytes(bytes: &[u8]) -> OsString {
    OsString::from(String::from_utf8_lossy(bytes).into_owned())
}

/// The argument as text, or the error for a value that is not valid UTF-8.
pub(crate) fn to_text(value: &OsStr) -> Result<&str, String> {
    let text = value.to_str();
    assert!(text.is_none_or(|text| text.len() == value.len()));
    assert!(text.is_some() || !value.is_empty());
    text.ok_or_else(|| "value is not valid UTF-8".to_owned())
}

/// A non-negative decimal number.
pub(crate) fn parse_u64(value: &OsStr) -> Result<u64, String> {
    let text = to_text(value)?;
    let parsed = text.parse::<u64>();
    assert!(
        !text.is_empty() || parsed.is_err(),
        "the empty string is not a number"
    );
    assert!(parsed.is_err() || text.bytes().any(|byte| byte.is_ascii_digit()));
    parsed.map_err(|error| format!("value is not a valid number: {error}"))
}

/// A non-negative decimal number that fits in `usize`.
pub(crate) fn parse_usize(value: &OsStr) -> Result<usize, String> {
    let number = parse_u64(value)?;
    let converted = usize::try_from(number);
    assert!(converted.is_ok() || usize::BITS < u64::BITS);
    assert!(
        converted
            .as_ref()
            .map_or(true, |&count| count as u64 == number)
    );
    converted.map_err(|_| "value is not a valid number: too large".to_owned())
}

/// A byte count with an optional `K`, `M`, or `G` suffix, as `--max-filesize` takes.
pub(crate) fn parse_size(value: &OsStr) -> Result<u64, String> {
    let text = to_text(value)?;
    let invalid = || {
        format!(
            "invalid size: invalid format for size '{text}', which should be a non-empty \
             sequence of digits followed by an optional 'K', 'M' or 'G' suffix"
        )
    };
    let (digits, multiplier) = match text.as_bytes().last() {
        Some(b'K') => (&text[..text.len() - 1], 1_u64 << 10),
        Some(b'M') => (&text[..text.len() - 1], 1_u64 << 20),
        Some(b'G') => (&text[..text.len() - 1], 1_u64 << 30),
        _ => (text, 1_u64),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    let number: u64 = digits.parse().map_err(|_| invalid())?;
    let bytes = number.checked_mul(multiplier);
    assert!(multiplier.is_power_of_two());
    bytes.ok_or_else(|| format!("invalid size: size '{text}' is too big"))
}

/// A size as `usize`, for the regex and DFA limits.
pub(crate) fn parse_size_usize(value: &OsStr) -> Result<usize, String> {
    let bytes = parse_size(value)?;
    let converted = usize::try_from(bytes);
    assert!(converted.is_ok() || usize::BITS < u64::BITS);
    assert!(
        converted
            .as_ref()
            .map_or(true, |&count| u64::try_from(count) == Ok(bytes))
    );
    converted.map_err(|_| "invalid size: size is too big".to_owned())
}

fn hex_pair(digits: Option<&[u8]>) -> Option<u8> {
    let [high, low] = digits? else {
        return None;
    };
    let byte = (hex_digit(*high)? << 4) | hex_digit(*low)?;
    assert_eq!(hex_digit(*low), Some(byte & 0x0F));
    assert_eq!(hex_digit(*high), Some(byte >> 4));
    Some(byte)
}

fn hex_digit(byte: u8) -> Option<u8> {
    let digit = match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    assert_eq!(digit.is_some(), byte.is_ascii_hexdigit());
    assert!(digit.is_none_or(|value| value < 16));
    digit
}

/// Replaces `\\`, `\n`, `\r`, `\t`, `\0`, and `\xNN` with the bytes they name. Any other
/// backslash stays as it is, which is what `rg` does for separators.
pub(crate) fn unescape(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut index = 0;
    while index < raw.len() {
        assert!(out.len() <= index, "an escape never grows");
        let escaped = if raw[index] == b'\\' {
            raw.get(index + 1)
        } else {
            None
        };
        let (byte, consumed) = match escaped {
            Some(b'\\') => (b'\\', 2),
            Some(b'n') => (b'\n', 2),
            Some(b'r') => (b'\r', 2),
            Some(b't') => (b'\t', 2),
            Some(b'0') => (0, 2),
            Some(b'x') => match hex_pair(raw.get(index + 2..index + 4)) {
                Some(byte) => (byte, 4),
                None => (raw[index], 1),
            },
            _ => (raw[index], 1),
        };
        out.push(byte);
        index += consumed;
        assert!(consumed >= 1);
    }
    assert!(out.len() <= raw.len());
    assert_eq!(index, raw.len(), "every byte is consumed exactly once");
    out
}

fn unrecognized_choice(text: &str) -> String {
    format!("choice '{text}' is unrecognized")
}

/// `--color`.
pub(crate) fn parse_color_choice(value: &OsStr) -> Result<ColorChoice, String> {
    assert!(value.len() < 1 << 16, "a flag value is short");
    match to_text(value)? {
        "never" => Ok(ColorChoice::Never),
        "auto" => Ok(ColorChoice::Auto),
        "always" => Ok(ColorChoice::Always),
        "ansi" => Ok(ColorChoice::Ansi),
        other => Err(unrecognized_choice(other)),
    }
}

/// `--engine`.
pub(crate) fn parse_engine(value: &OsStr) -> Result<RegexEngineChoice, String> {
    assert!(value.len() < 1 << 16, "a flag value is short");
    match to_text(value)? {
        "default" => Ok(RegexEngineChoice::Default),
        "pcre2" => Ok(RegexEngineChoice::Pcre2),
        "auto" => Ok(RegexEngineChoice::Auto),
        other => Err(format!("unrecognized regex engine '{other}'")),
    }
}

/// The value of `--sort` or `--sortr`.
pub(crate) fn parse_sort(value: &OsStr, direction: SortDirection) -> Result<SortConfig, String> {
    let field = match to_text(value)? {
        "none" => SortField::None,
        "path" => SortField::Path,
        "modified" => SortField::Modified,
        "accessed" => SortField::Accessed,
        "created" => SortField::Created,
        other => return Err(unrecognized_choice(other)),
    };
    assert!(field != SortField::None || value == "none");
    Ok(SortConfig { field, direction })
}

/// The kinds of output `--generate` accepts.
const GENERATE_KINDS: [&str; 6] = [
    "man",
    "complete-bash",
    "complete-zsh",
    "complete-fish",
    "complete-powershell",
    "complete-nushell",
];

/// Checks a `--generate` kind.
pub(crate) fn check_generate_kind(value: &OsStr) -> Result<(), String> {
    let text = to_text(value)?;
    if GENERATE_KINDS.contains(&text) {
        Ok(())
    } else {
        Err(unrecognized_choice(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(text: &str) -> OsString {
        OsString::from(text)
    }

    #[test]
    fn sizes_take_k_m_g_suffixes() {
        assert_eq!(parse_size(&os("0")).unwrap(), 0);
        assert_eq!(parse_size(&os("512")).unwrap(), 512);
        assert_eq!(parse_size(&os("2K")).unwrap(), 2048);
        assert_eq!(parse_size(&os("3M")).unwrap(), 3 << 20);
        assert_eq!(parse_size(&os("1G")).unwrap(), 1 << 30);
        for bad in ["", "K", "5x", "1k", "-1", "1 K", "99999999999999999999"] {
            assert!(parse_size(&os(bad)).is_err(), "{bad:?}");
        }
        assert!(parse_size(&os("18446744073709551615G")).is_err());
    }

    #[test]
    fn plain_numbers_reject_suffixes_and_signs() {
        assert_eq!(parse_u64(&os("42")).unwrap(), 42);
        assert!(
            parse_u64(&os("1K"))
                .unwrap_err()
                .contains("not a valid number")
        );
        assert!(parse_u64(&os("-1")).is_err());
        assert!(parse_u64(&os("")).is_err());
    }

    #[test]
    fn unescape_matches_the_documented_set() {
        assert_eq!(unescape(br"a\tb"), b"a\tb");
        assert_eq!(unescape(br"\x7F\xff"), [0x7F, 0xFF]);
        assert_eq!(unescape(br"\\n"), b"\\n");
        assert_eq!(unescape(br"\0"), [0]);
        assert_eq!(unescape(br"\xZ\x4\q\'a\"), br"\xZ\x4\q\'a\");
        assert_eq!(unescape(br"\u{3b1}"), br"\u{3b1}");
    }

    #[test]
    fn choices_are_exact() {
        assert_eq!(parse_color_choice(&os("ansi")), Ok(ColorChoice::Ansi));
        assert!(parse_color_choice(&os("Always")).is_err());
        assert_eq!(parse_engine(&os("auto")), Ok(RegexEngineChoice::Auto));
        assert!(parse_engine(&os("x")).unwrap_err().contains("'x'"));
        let sort = parse_sort(&os("path"), SortDirection::Descending).unwrap();
        assert_eq!(sort.field, SortField::Path);
        assert_eq!(sort.direction, SortDirection::Descending);
        assert!(check_generate_kind(&os("man")).is_ok());
        assert!(check_generate_kind(&os("zip")).is_err());
    }
}
