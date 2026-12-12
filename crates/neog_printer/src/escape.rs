//! JSON string escaping and the `{"text":...}` / `{"bytes":...}` data wrapper.
//!
//! The fast path scans the body of a line (its terminator already split off) with a `pulp`
//! SIMD kernel. A clean scan proves the body needs no escape and is valid UTF-8, because a
//! byte that is 0x80 or above counts as unclean. Everything else takes the cold scalar path.

use neog_common::JSON_ESCAPE_LUT;
use pulp::{Arch, Simd, WithSimd};

/// What `serde_json` writes for each short escape, indexed by the `JSON_ESCAPE_LUT` code.
const HEX: &[u8; 16] = b"0123456789abcdef";

/// The base64 alphabet of RFC 4648 section 4.
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Extra room reserved per line on top of twice its length.
const RESERVE_SLACK_BYTES: usize = 128;

/// A `pulp` kernel that reports whether a slice has no byte that needs escaping.
struct CleanScan<'a>(&'a [u8]);

impl WithSimd for CleanScan<'_> {
    type Output = bool;

    #[inline]
    fn with_simd<S: Simd>(self, simd: S) -> bool {
        let (vectors, tail) = S::as_simd_u8s(self.0);
        assert!(
            tail.len() < self.0.len().max(S::U8_LANES),
            "a tail is shorter than a vector"
        );
        assert_eq!(vectors.len() * S::U8_LANES + tail.len(), self.0.len());
        let printable_base = simd.splat_u8s(0x20);
        let printable_span = simd.splat_u8s(0x60);
        let quote = simd.splat_u8s(b'"');
        let backslash = simd.splat_u8s(b'\\');
        let mut bad = simd.equal_u8s(simd.splat_u8s(0), simd.splat_u8s(1));
        for &vector in vectors {
            // `b - 0x20 >= 0x60` is `b < 0x20 || b >= 0x80` in unsigned arithmetic.
            let shifted = simd.sub_u8s(vector, printable_base);
            let outside = simd.greater_than_or_equal_u8s(shifted, printable_span);
            let hits = simd.or_m8s(
                simd.equal_u8s(vector, quote),
                simd.equal_u8s(vector, backslash),
            );
            bad = simd.or_m8s(bad, simd.or_m8s(outside, hits));
        }
        if vectors.is_empty() {
            return tail_is_clean(tail);
        }
        let vector_clean = simd.first_true_m8s(bad) >= S::M8_LANES;
        vector_clean && tail_is_clean(tail)
    }
}

/// Scalar check for the bytes that do not fill a vector.
fn tail_is_clean(tail: &[u8]) -> bool {
    assert!(tail.len() < 1024, "a tail is shorter than any vector");
    tail.iter()
        .all(|&byte| JSON_ESCAPE_LUT[usize::from(byte)] == 0)
}

/// Splits the terminator off a line. Returns the body length and the JSON escape text of the
/// terminator that was removed. A line with no terminator keeps its whole length.
pub fn split_line_terminator(line: &[u8]) -> (usize, &'static [u8]) {
    let len = line.len();
    let split = match line.last() {
        Some(b'\n') if len >= 2 && line[len - 2] == b'\r' => (len - 2, &b"\\r\\n"[..]),
        Some(b'\n') => (len - 1, &b"\\n"[..]),
        Some(0) => (len - 1, &b"\\u0000"[..]),
        _ => (len, &b""[..]),
    };
    assert!(split.0 <= len, "the body is a prefix of the line");
    assert_eq!(
        split.0 == len,
        split.1.is_empty(),
        "an escape exists exactly when bytes left"
    );
    split
}

/// Writes JSON data wrappers, with the SIMD dispatcher kept for the life of the printer.
#[derive(Debug, Clone, Copy)]
pub struct JsonEscaper {
    arch: Arch,
}

impl Default for JsonEscaper {
    fn default() -> Self {
        Self::new()
    }
}

impl JsonEscaper {
    /// Detects the best instruction set once.
    pub fn new() -> Self {
        Self { arch: Arch::new() }
    }

    /// True when `body` has no byte that JSON would escape and is therefore pure ASCII.
    pub fn is_clean(self, body: &[u8]) -> bool {
        self.arch.dispatch(CleanScan(body))
    }

    /// Appends the data wrapper for a whole line, terminator included.
    pub fn write_line_data(self, out: &mut Vec<u8>, line: &[u8]) {
        let before = out.len();
        let (body_len, tail) = split_line_terminator(line);
        assert!(body_len <= line.len());
        self.write_split(out, line, body_len, tail);
        assert!(
            out[before..].starts_with(b"{\""),
            "a data wrapper is an object"
        );
        assert!(
            out.ends_with(b"\"}"),
            "a data wrapper ends with a quote and brace"
        );
    }

    /// Appends the data wrapper for `bytes`, with no terminator handling.
    pub fn write_data(self, out: &mut Vec<u8>, bytes: &[u8]) {
        let before = out.len();
        self.write_split(out, bytes, bytes.len(), b"");
        assert!(
            out[before..].starts_with(b"{\""),
            "a data wrapper is an object"
        );
        assert!(
            out.ends_with(b"\"}"),
            "a data wrapper ends with a quote and brace"
        );
    }

    fn write_split(self, out: &mut Vec<u8>, bytes: &[u8], body_len: usize, tail: &[u8]) {
        assert!(body_len <= bytes.len());
        assert!(tail.len() <= 6, "a terminator escape is at most six bytes");
        out.reserve(
            bytes
                .len()
                .saturating_mul(2)
                .saturating_add(RESERVE_SLACK_BYTES),
        );
        if self.is_clean(&bytes[..body_len]) {
            out.extend_from_slice(b"{\"text\":\"");
            out.extend_from_slice(&bytes[..body_len]);
            out.extend_from_slice(tail);
            out.extend_from_slice(b"\"}");
        } else {
            write_data_scalar(out, bytes);
        }
    }
}

/// Validates `bytes` as UTF-8 and writes `{"text":"..."}` with escapes, or the base64 form.
#[cold]
#[inline(never)]
pub fn write_data_scalar(out: &mut Vec<u8>, bytes: &[u8]) {
    let before = out.len();
    if std::str::from_utf8(bytes).is_ok() {
        out.extend_from_slice(b"{\"text\":\"");
        escape_scalar(out, bytes);
        out.extend_from_slice(b"\"}");
    } else {
        out.extend_from_slice(b"{\"bytes\":\"");
        write_base64(out, bytes);
        out.extend_from_slice(b"\"}");
    }
    assert!(out.len() > before + 2, "a wrapper has a key and a value");
    assert!(
        !out[before..].contains(&b'\n'),
        "no raw newline in a JSON string"
    );
}

/// Appends `bytes` with every JSON escape applied. `bytes` must be valid UTF-8.
fn escape_scalar(out: &mut Vec<u8>, bytes: &[u8]) {
    assert!(
        std::str::from_utf8(bytes).is_ok(),
        "only valid UTF-8 is escaped as text"
    );
    let before = out.len();
    let mut run_start = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        let code = JSON_ESCAPE_LUT[usize::from(byte)];
        if code <= 1 {
            continue;
        }
        out.extend_from_slice(&bytes[run_start..index]);
        push_escape(out, code, byte);
        run_start = index + 1;
    }
    out.extend_from_slice(&bytes[run_start..]);
    assert!(run_start <= bytes.len());
    assert!(
        out.len() >= before + bytes.len(),
        "escaping never shrinks the text"
    );
}

/// Appends the escape for one byte, given its non-trivial `JSON_ESCAPE_LUT` code.
fn push_escape(out: &mut Vec<u8>, code: u8, byte: u8) {
    assert!(code > 1);
    assert_eq!(
        JSON_ESCAPE_LUT[usize::from(byte)],
        code,
        "the code belongs to the byte"
    );
    out.push(b'\\');
    if code == b'u' {
        out.extend_from_slice(b"u00");
        out.push(HEX[usize::from(byte >> 4)]);
        out.push(HEX[usize::from(byte & 0x0F)]);
    } else {
        out.push(code);
    }
}

/// Appends the padded standard base64 encoding of `bytes`.
pub fn write_base64(out: &mut Vec<u8>, bytes: &[u8]) {
    let before = out.len();
    let mut chunks = bytes.chunks_exact(3);
    for chunk in &mut chunks {
        let group = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        for shift in [18, 12, 6, 0] {
            out.push(base64_digit(group >> shift));
        }
    }
    match *chunks.remainder() {
        [] => {}
        [first] => {
            let group = u32::from(first) << 16;
            out.extend([
                base64_digit(group >> 18),
                base64_digit(group >> 12),
                b'=',
                b'=',
            ]);
        }
        [first, second] => {
            let group = (u32::from(first) << 16) | (u32::from(second) << 8);
            out.extend([
                base64_digit(group >> 18),
                base64_digit(group >> 12),
                base64_digit(group >> 6),
                b'=',
            ]);
        }
        _ => unreachable!("a remainder of chunks_exact(3) has fewer than 3 bytes"),
    }
    assert_eq!(
        (out.len() - before) % 4,
        0,
        "base64 output is padded to groups of four"
    );
    assert_eq!(out.len() - before, bytes.len().div_ceil(3) * 4);
}

/// The base64 character for the low 6 bits of `value`.
fn base64_digit(value: u32) -> u8 {
    BASE64[usize::try_from(value & 0x3F).unwrap_or(0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(bytes: &[u8]) -> String {
        let mut out = Vec::new();
        JsonEscaper::new().write_data(&mut out, bytes);
        String::from_utf8(out).unwrap()
    }

    fn line_data(bytes: &[u8]) -> String {
        let mut out = Vec::new();
        JsonEscaper::new().write_line_data(&mut out, bytes);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn clean_bodies_pass_the_scan_at_every_length() {
        let escaper = JsonEscaper::new();
        for len in 0..=200 {
            let body = vec![b'a'; len];
            assert!(escaper.is_clean(&body), "len {len}");
        }
        assert!(escaper.is_clean(b"all printable ASCII ~!@#$%^&*()_+ and DEL \x7f"));
    }

    #[test]
    fn every_escape_class_trips_the_scan_at_every_position() {
        let escaper = JsonEscaper::new();
        for bad in [
            b'"', b'\\', 0x00, 0x1F, b'\n', b'\r', b'\t', 0x80, 0xC3, 0xFF,
        ] {
            for len in 1..=100 {
                for position in [0, len / 2, len - 1] {
                    let mut body = vec![b'x'; len];
                    body[position] = bad;
                    assert!(
                        !escaper.is_clean(&body),
                        "byte {bad:#x} len {len} at {position}"
                    );
                }
            }
        }
    }

    #[test]
    fn scan_agrees_with_the_lookup_table_for_every_byte() {
        let escaper = JsonEscaper::new();
        for byte in 0..=255_u8 {
            let mut body = vec![b'y'; 70];
            body[40] = byte;
            let clean = JSON_ESCAPE_LUT[usize::from(byte)] == 0;
            assert_eq!(escaper.is_clean(&body), clean, "byte {byte:#x}");
        }
    }

    #[test]
    fn plain_text_is_wrapped_without_copying_through_escapes() {
        assert_eq!(data(b"hello"), r#"{"text":"hello"}"#);
        assert_eq!(data(b""), r#"{"text":""}"#);
        assert_eq!(line_data(b"hello\n"), r#"{"text":"hello\n"}"#);
        assert_eq!(line_data(b"hello\r\n"), r#"{"text":"hello\r\n"}"#);
        assert_eq!(line_data(b"hello\0"), r#"{"text":"hello\u0000"}"#);
        assert_eq!(line_data(b"no terminator"), r#"{"text":"no terminator"}"#);
        assert_eq!(line_data(b"\n"), r#"{"text":"\n"}"#);
    }

    #[test]
    fn escapes_match_serde_json() {
        let expected = "{\"text\":\"a\\\"b\\\\c\\td\\u0001e\x7f\\b\\f\\r\\n\\u001f\"}";
        assert_eq!(data(b"a\"b\\c\td\x01e\x7f\x08\x0c\r\n\x1f"), expected);
        assert_eq!(line_data(b"q\"\n"), r#"{"text":"q\"\n"}"#);
        assert_eq!(line_data(b"a\rb\r\n"), r#"{"text":"a\rb\r\n"}"#);
    }

    #[test]
    fn valid_utf8_stays_text_and_invalid_becomes_base64() {
        assert_eq!(
            data("caf\u{e9} \u{1f600}".as_bytes()),
            "{\"text\":\"caf\u{e9} \u{1f600}\"}"
        );
        assert_eq!(line_data("\u{e9}\n".as_bytes()), "{\"text\":\"\u{e9}\\n\"}");
        assert_eq!(data(b"ab\xffcd foo\n"), r#"{"bytes":"YWL/Y2QgZm9vCg=="}"#);
        assert_eq!(
            line_data(b"ab\xffcd foo\n"),
            r#"{"bytes":"YWL/Y2QgZm9vCg=="}"#
        );
    }

    #[test]
    fn base64_matches_rfc_4648() {
        let encode = |bytes: &[u8]| {
            let mut out = Vec::new();
            write_base64(&mut out, bytes);
            String::from_utf8(out).unwrap()
        };
        assert_eq!(encode(b""), "");
        assert_eq!(encode(b"f"), "Zg==");
        assert_eq!(encode(b"fo"), "Zm8=");
        assert_eq!(encode(b"foo"), "Zm9v");
        assert_eq!(encode(b"foob"), "Zm9vYg==");
        assert_eq!(encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn terminator_split_covers_each_case() {
        assert_eq!(split_line_terminator(b"ab\n"), (2, &b"\\n"[..]));
        assert_eq!(split_line_terminator(b"ab\r\n"), (2, &b"\\r\\n"[..]));
        assert_eq!(split_line_terminator(b"ab\0"), (2, &b"\\u0000"[..]));
        assert_eq!(split_line_terminator(b"ab"), (2, &b""[..]));
        assert_eq!(split_line_terminator(b""), (0, &b""[..]));
        assert_eq!(split_line_terminator(b"\r\n"), (0, &b"\\r\\n"[..]));
    }
}
