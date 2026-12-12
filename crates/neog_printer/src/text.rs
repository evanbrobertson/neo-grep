//! Writing the text of one output line: trimming, match colouring, and `--max-columns`.
//!
//! The functions follow the control flow of `rg`'s standard printer so that every byte of
//! colour, highlight, and truncation output agrees with it.

use neog_common::MatchSpan;

use crate::settings::Settings;
use crate::style::RESET;

/// The spans of one line: the first one separate from the rest, as in `MatchLineView`.
#[derive(Debug, Clone, Copy)]
pub struct SpanList<'a> {
    first: Option<MatchSpan>,
    rest: &'a [MatchSpan],
}

impl<'a> SpanList<'a> {
    /// No spans.
    pub const EMPTY: SpanList<'static> = SpanList {
        first: None,
        rest: &[],
    };

    /// A list with `first` and then `rest`.
    pub fn new(first: Option<MatchSpan>, rest: &'a [MatchSpan]) -> Self {
        assert!(
            first.is_some() || rest.is_empty(),
            "extra spans need a first span"
        );
        assert!(
            rest.len() < usize::from(u16::MAX),
            "a call carries a bounded span count"
        );
        Self { first, rest }
    }

    /// A list over a plain slice.
    pub fn from_slice(spans: &'a [MatchSpan]) -> Self {
        let list = match spans.split_first() {
            Some((first, rest)) => Self {
                first: Some(*first),
                rest,
            },
            None => Self::EMPTY,
        };
        assert_eq!(list.len(), spans.len());
        assert_eq!(list.is_empty(), spans.is_empty());
        list
    }

    /// Number of spans.
    pub fn len(self) -> usize {
        usize::from(self.first.is_some()) + self.rest.len()
    }

    /// True when there are no spans.
    pub fn is_empty(self) -> bool {
        self.first.is_none()
    }

    /// The span at `index`, which must be below `len()`.
    pub fn get(self, index: usize) -> MatchSpan {
        assert!(index < self.len());
        assert!(self.first.is_some(), "a list with spans has a first span");
        match (self.first, index) {
            (Some(first), 0) => first,
            _ => self.rest[index - 1],
        }
    }

    /// The span at `index` as a byte range, which must be below `len()`.
    pub fn bounds(self, index: usize) -> (usize, usize) {
        assert!(index < self.len(), "index inside the list");
        let span = self.get(index);
        assert!(
            span.start_bytes <= span.end_bytes,
            "a span never ends before it starts"
        );
        (span.start_bytes.to_usize(), span.end_bytes.to_usize())
    }
}

/// One line as it will print: the bytes, where its matches are, and what it is.
#[derive(Debug, Clone, Copy)]
pub struct LineView<'a> {
    /// The text to print: the line itself, or the line after `-r` replaced its matches.
    pub bytes: &'a [u8],
    /// Matches inside `bytes`.
    pub spans: SpanList<'a>,
    /// How many matches the line had before replacement.
    pub original: usize,
    /// A context line, which the highlight colour does not cover.
    pub context: bool,
}

/// The widest `usize` in `u64`, saturating.
pub fn widen(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

/// Text output over one `Settings`.
#[derive(Debug, Clone, Copy)]
pub struct Text<'a> {
    cfg: &'a Settings,
}

impl<'a> Text<'a> {
    /// Writes with the rules of `cfg`.
    pub fn new(cfg: &'a Settings) -> Self {
        Self { cfg }
    }

    /// Appends the line terminator.
    pub fn write_term(self, out: &mut Vec<u8>) {
        assert!(!self.cfg.term.bytes.is_empty());
        out.extend_from_slice(self.cfg.term.bytes);
    }

    /// True when `len` bytes are more than `--max-columns` allows.
    pub fn exceeds(self, len: usize) -> bool {
        assert!(len < usize::MAX, "a length is a real length");
        self.cfg.max_columns.is_some_and(|limit| widen(len) > limit)
    }

    /// The start of `bytes[start..end]` after `--trim` removed leading ASCII whitespace. The
    /// terminator bytes stay.
    pub fn trimmed_start(self, bytes: &[u8], start: usize, end: usize) -> usize {
        assert!(start <= end && end <= bytes.len());
        assert!(!self.cfg.trim || !self.cfg.term.bytes.is_empty());
        if !self.cfg.trim {
            return start;
        }
        let spaces = bytes[start..end]
            .iter()
            .take_while(|&&byte| {
                matches!(byte, b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | b' ')
                    && !self.cfg.term.bytes.contains(&byte)
            })
            .count();
        assert!(start + spaces <= end, "trimming never passes the end");
        start + spaces
    }

    /// The plain form of a line: no colour, but still trimmed and column-limited.
    pub fn write_line(self, out: &mut Vec<u8>, line: &LineView<'_>) {
        let before = out.len();
        assert!(
            line.original >= line.spans.len(),
            "replacement never adds matches"
        );
        let len = line.bytes.len();
        let start = self.trimmed_start(line.bytes, 0, len);
        if self.exceeds(len - start) {
            self.write_exceeded(out, line, (start, len));
            assert!(out.len() > before, "a replacement line is never empty");
            return;
        }
        out.extend_from_slice(&line.bytes[start..]);
        if !self.cfg.term.is_suffix(&line.bytes[start..]) {
            self.write_term(out);
        }
        assert!(
            out.len() > before,
            "a line always writes at least its terminator"
        );
        assert!(start <= len);
    }

    /// The coloured form of a line, falling back to `write_line` when matches are not coloured.
    pub fn write_colored_line(self, out: &mut Vec<u8>, line: &LineView<'_>) {
        let before = out.len();
        assert!(
            line.original >= line.spans.len(),
            "replacement never adds matches"
        );
        if !self.cfg.color || self.cfg.palette.matched.is_none() {
            self.write_line(out, line);
            return;
        }
        let len = line.bytes.len();
        let start = self.trimmed_start(line.bytes, 0, len);
        if self.exceeds(len) {
            self.write_exceeded(out, line, (start, len));
        } else {
            self.write_matches(out, line, (start, len), &mut 0);
            self.write_term(out);
        }
        assert!(
            out.len() > before,
            "a line always writes at least its terminator"
        );
        assert!(
            out.ends_with(self.cfg.term.bytes),
            "a line ends with its terminator"
        );
    }

    /// Writes `line.bytes[range]` without its terminator, colouring the spans that fall inside.
    /// `from` is the first span that may still reach this range.
    pub fn write_matches(
        self,
        out: &mut Vec<u8>,
        line: &LineView<'_>,
        range: (usize, usize),
        from: &mut usize,
    ) {
        let start = range.0;
        let end = start + self.cfg.term.content_len(&line.bytes[range.0..range.1]);
        if line.spans.is_empty() || !self.cfg.color {
            out.extend_from_slice(&line.bytes[start..end]);
            return;
        }
        let highlight = !self.cfg.palette.highlight.is_none() && !line.context;
        if highlight {
            out.extend_from_slice(self.cfg.palette.highlight.open());
        }
        while *from < line.spans.len() && line.spans.bounds(*from).1 <= start {
            *from += 1;
        }
        assert!(
            *from <= line.spans.len(),
            "the span cursor stays inside the list"
        );
        let tail = self.write_spans(out, line, (start, end), *from);
        assert!(
            start <= tail && tail <= end,
            "the spans stay inside the range"
        );
        out.extend_from_slice(&line.bytes[tail..end]);
        if highlight {
            out.extend_from_slice(RESET);
        }
    }

    /// Writes the part of `range` up to the end of its last span and returns where it stopped.
    fn write_spans(
        self,
        out: &mut Vec<u8>,
        line: &LineView<'_>,
        range: (usize, usize),
        from: usize,
    ) -> usize {
        let (start, end) = range;
        assert!(
            from <= line.spans.len(),
            "the span cursor stays inside the list"
        );
        assert!(
            start <= end && end <= line.bytes.len(),
            "the range is inside the line"
        );
        let highlight = !self.cfg.palette.highlight.is_none() && !line.context;
        let mut position = start;
        let mut in_match = false;
        for index in from..line.spans.len() {
            let (span_start, span_end) = line.spans.bounds(index);
            if span_start >= end {
                break;
            }
            let (from_byte, to_byte) = (span_start.max(start), span_end.min(end));
            if to_byte <= from_byte {
                continue;
            }
            if position < from_byte {
                if in_match {
                    self.end_match(out, highlight);
                    in_match = false;
                }
                out.extend_from_slice(&line.bytes[position..from_byte]);
            }
            if !in_match {
                out.extend_from_slice(self.cfg.palette.matched.open());
                in_match = true;
            }
            out.extend_from_slice(&line.bytes[from_byte..to_byte]);
            position = to_byte;
        }
        if in_match {
            self.end_match(out, highlight);
        }
        position
    }

    /// Closes a coloured match: back to the highlight colour, or a plain reset.
    fn end_match(self, out: &mut Vec<u8>, highlight: bool) {
        assert!(self.cfg.color, "only a coloured printer closes a match");
        assert!(!highlight || !self.cfg.palette.highlight.is_none());
        if highlight {
            out.extend_from_slice(self.cfg.palette.highlight.open());
        } else {
            out.extend_from_slice(RESET);
        }
    }

    /// Writes the replacement for a line that is over `--max-columns`.
    #[cold]
    #[inline(never)]
    pub fn write_exceeded(self, out: &mut Vec<u8>, line: &LineView<'_>, range: (usize, usize)) {
        let (start, end) = range;
        assert!(
            start <= end && end <= line.bytes.len(),
            "the range is inside the line"
        );
        assert!(
            self.cfg.max_columns.is_some(),
            "only a column limit truncates a line"
        );
        if self.cfg.preview {
            let cut = start + self.preview_len(&line.bytes[start..end]);
            self.write_matches(out, line, (start, cut), &mut 0);
            if line.spans.is_empty() {
                out.extend_from_slice(b" [... omitted end of long line]");
            } else {
                let remaining = (0..line.spans.len())
                    .map(|index| line.spans.bounds(index).0)
                    .filter(|&span_start| span_start >= cut && span_start < end)
                    .count();
                let tense = if remaining == 1 { "match" } else { "matches" };
                assert!(write_text(
                    out,
                    format_args!(" [... {remaining} more {tense}]")
                ));
            }
        } else if line.original == 0 || self.cfg.only_matching {
            let kind = if line.context { "context" } else { "matching" };
            assert!(write_text(out, format_args!("[Omitted long {kind} line]")));
        } else {
            let count = line.original;
            assert!(write_text(
                out,
                format_args!("[Omitted long line with {count} matches]")
            ));
        }
        self.write_term(out);
    }

    /// Length of the first `--max-columns` graphemes of `bytes`.
    fn preview_len(self, bytes: &[u8]) -> usize {
        let limit = self.cfg.max_columns.unwrap_or(0);
        let mut end = 0;
        let mut count = 0_u64;
        while end < bytes.len() && count < limit {
            end += grapheme_len(&bytes[end..]);
            count += 1;
        }
        assert!(end <= bytes.len(), "a grapheme never runs past the slice");
        assert!(count <= limit);
        end
    }
}

/// Appends formatted text. Writing to a `Vec` cannot fail, so this always returns true.
fn write_text(out: &mut Vec<u8>, args: std::fmt::Arguments<'_>) -> bool {
    use std::io::Write;
    let written = out.write_fmt(args);
    assert!(written.is_ok(), "writing to a Vec cannot fail");
    written.is_ok()
}

/// Length in bytes of the first grapheme of `bytes`, approximated as a scalar value plus the
/// combining marks and joiners that follow it. An invalid byte is a grapheme of its own.
fn grapheme_len(bytes: &[u8]) -> usize {
    assert!(!bytes.is_empty());
    if bytes.starts_with(b"\r\n") {
        return 2;
    }
    let (first, mut len) = decode_scalar(bytes);
    if first.is_none() {
        return len;
    }
    while let (Some(next), next_len) = decode_scalar(&bytes[len..]) {
        if !extends_grapheme(next) {
            break;
        }
        len += next_len;
    }
    assert!(
        len >= 1 && len <= bytes.len(),
        "a grapheme is at least one byte and fits"
    );
    len
}

/// Decodes the scalar value at the start of `bytes`, with its length. An invalid or truncated
/// sequence is `(None, 1)`.
fn decode_scalar(bytes: &[u8]) -> (Option<char>, usize) {
    assert!(bytes.len() < usize::MAX, "a slice has a real length");
    let width = match bytes.first() {
        Some(0x00..=0x7F) => 1,
        Some(0xC2..=0xDF) => 2,
        Some(0xE0..=0xEF) => 3,
        Some(0xF0..=0xF4) => 4,
        _ => return (None, 1),
    };
    assert!((1..=4).contains(&width));
    match bytes.get(..width).map(std::str::from_utf8) {
        Some(Ok(text)) => (text.chars().next(), width),
        _ => (None, 1),
    }
}

/// True for a scalar that joins the grapheme before it.
fn extends_grapheme(scalar: char) -> bool {
    matches!(u32::from(scalar),
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A
        | 0x064B..=0x065F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x200C..=0x200D
        | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0x1F3FB..=0x1F3FF
        | 0xE0100..=0xE01EF)
}

#[cfg(test)]
mod tests {
    use super::*;
    use neog_common::PrinterConfig;

    fn spans(list: &[(u32, u32)]) -> Vec<MatchSpan> {
        list.iter()
            .map(|&(start, end)| MatchSpan::from_range(start as usize, end as usize).unwrap())
            .collect()
    }

    #[test]
    fn span_list_chains_first_and_rest() {
        let all = spans(&[(0, 1), (2, 3), (4, 5)]);
        let list = SpanList::from_slice(&all);
        assert_eq!(list.len(), 3);
        assert_eq!(list.bounds(2), (4, 5));
        assert!(SpanList::from_slice(&[]).is_empty());
        let split = SpanList::new(Some(all[0]), &all[1..]);
        assert_eq!(split.get(1), all[1]);
    }

    #[test]
    fn graphemes_keep_marks_and_split_invalid_bytes() {
        assert_eq!(grapheme_len(b"ab"), 1);
        assert_eq!(grapheme_len("e\u{301}x".as_bytes()), 3);
        assert_eq!(grapheme_len("\u{e9}x".as_bytes()), 2);
        assert_eq!(grapheme_len(b"\xffa"), 1);
        assert_eq!(grapheme_len(b"\r\nx"), 2);
        assert_eq!(grapheme_len("\u{1f44d}\u{1f3fd}".as_bytes()), 8);
    }

    #[test]
    fn trimming_skips_spaces_but_not_terminators() {
        let cfg = Settings::new(
            &PrinterConfig {
                trim_ascii: true,
                ..PrinterConfig::default()
            },
            &neog_common::ContextConfig::default(),
        );
        let text = Text::new(&cfg);
        assert_eq!(text.trimmed_start(b" \t x\n", 0, 5), 3);
        assert_eq!(text.trimmed_start(b"  \n", 0, 3), 2);
        assert_eq!(text.trimmed_start(b"x", 0, 1), 0);
    }
}
