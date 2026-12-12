//! Bounded newtypes and the data-oriented record layouts shared across crates.
//!
//! Every type here has a compile-time `size_of`, `align_of`, and `Copy` lock. A layout change
//! is a contract change and must fail the build before it fails a benchmark.

use std::num::NonZeroU64;
use std::ops::{Deref, DerefMut};

use crate::arena::CaptureSlots;

/// Byte offset inside one buffer or line. Bounded by `MAX_LINE_BYTES`, so `u32` is enough.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct ByteOffset(pub u32);

/// Byte offset from the start of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct FileOffset(pub u64);

/// One-based line number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct LineNumber(pub u64);

/// Identifier of a file within one run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct FileId(pub u32);

/// Identifier of one pattern in a multi-pattern search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct PatternId(pub u16);

impl ByteOffset {
    /// Converts a buffer index to an offset, or `None` when it exceeds `u32::MAX`.
    pub fn from_usize(index: usize) -> Option<Self> {
        u32::try_from(index).ok().map(Self)
    }

    /// The offset as a buffer index.
    pub fn to_usize(self) -> usize {
        usize::try_from(self.0).unwrap_or(usize::MAX)
    }
}

impl FileOffset {
    /// This offset moved forward by `delta_bytes`, saturating at `u64::MAX`.
    #[must_use]
    pub fn advance(self, delta_bytes: u64) -> Self {
        Self(self.0.saturating_add(delta_bytes))
    }
}

impl LineNumber {
    /// The first line of a file.
    pub const FIRST: Self = Self(1);

    /// The line after this one, saturating at `u64::MAX`.
    #[must_use]
    pub fn next(self) -> Self {
        assert!(self.0 >= 1, "line numbers are one-based");
        Self(self.0.saturating_add(1))
    }
}

/// 128-byte cache-line padding to eliminate false sharing and L2 spatial prefetcher stalls.
#[derive(Debug, Default, Clone)]
#[repr(align(128))]
pub struct CachePadded<T>(pub T);

impl<T> CachePadded<T> {
    /// Wraps `value` in its own cache-line pair.
    pub const fn new(value: T) -> Self {
        Self(value)
    }

    /// Unwraps the padded value.
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> Deref for CachePadded<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for CachePadded<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

/// What a printed line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum LineKind {
    /// A line with at least one match (or a non-matching line under `-v`).
    Match = 0,
    /// A context line printed by `-A`, `-B`, `-C`, or `--passthru`.
    Context = 1,
    /// A group separator (`--` by default).
    Separator = 2,
}

impl LineKind {
    /// Decodes the `repr(u8)` discriminant.
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Match),
            1 => Some(Self::Context),
            2 => Some(Self::Separator),
            _ => None,
        }
    }
}

/// Bitflags for `LineMatchRecord::flags` and `MatchLineView::flags`.
/// Submatch chunk continues the previous chunk for the same line.
pub const LINE_FLAG_CONTINUATION: u8 = 0b0000_0001;
/// Final submatch chunk for this line.
pub const LINE_FLAG_FINAL: u8 = 0b0000_0010;
/// Line terminated by `\r\n` under `--crlf`.
pub const LINE_FLAG_HAS_CRLF: u8 = 0b0000_0100;

/// Half-open byte span `[start_bytes, end_bytes)`, strictly **line-relative**.
///
/// The base is `view.line` in `write_match_line` and `record.line_start_bytes` in
/// `write_batch`. `CaptureSlots` uses the same line-relative base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct MatchSpan {
    /// First byte of the match.
    pub start_bytes: ByteOffset,
    /// One past the last byte of the match.
    pub end_bytes: ByteOffset,
}

impl MatchSpan {
    /// Builds a span, asserting `start <= end`.
    pub fn new(start_bytes: ByteOffset, end_bytes: ByteOffset) -> Self {
        assert!(start_bytes <= end_bytes);
        Self {
            start_bytes,
            end_bytes,
        }
    }

    /// Builds a span from buffer indexes, or `None` when either exceeds `u32::MAX` or
    /// `start > end`.
    pub fn from_range(start: usize, end: usize) -> Option<Self> {
        if start > end {
            return None;
        }
        let start_bytes = ByteOffset::from_usize(start)?;
        let end_bytes = ByteOffset::from_usize(end)?;
        Some(Self {
            start_bytes,
            end_bytes,
        })
    }

    /// Length of the span in bytes.
    pub fn len_bytes(self) -> usize {
        assert!(self.start_bytes <= self.end_bytes);
        self.end_bytes.to_usize() - self.start_bytes.to_usize()
    }

    /// True for a zero-width match.
    pub fn is_empty(self) -> bool {
        self.start_bytes == self.end_bytes
    }

    /// The bytes of `line` covered by this span, or `None` when the span leaves `line`.
    pub fn slice_of(self, line: &[u8]) -> Option<&[u8]> {
        line.get(self.start_bytes.to_usize()..self.end_bytes.to_usize())
    }
}

/// Zero-copy view passed to `PrinterSink::write_match_line`.
#[derive(Debug, Clone, Copy)]
pub struct MatchLineView<'a> {
    /// The line including its terminator, if it has one.
    pub line: &'a [u8],
    /// One-based line number, or `None` when line numbers are not needed.
    pub line_number: Option<NonZeroU64>,
    /// Offset of `line[0]` from the start of the file.
    pub absolute_offset_bytes: FileOffset,
    /// `None` for lines with no span (`-v`). `Some` avoids any slab write for 1-match lines,
    /// including a valid zero-width `[0, 0)`.
    pub first_span: Option<MatchSpan>,
    /// Matches after `first_span`, in order.
    pub extra_spans: &'a [MatchSpan],
    /// `LINE_FLAG_*` bits.
    pub flags: u8,
}

impl MatchLineView<'_> {
    /// Total number of spans on this line.
    pub fn span_count(&self) -> usize {
        usize::from(self.first_span.is_some()) + self.extra_spans.len()
    }

    /// Every span on this line in order.
    pub fn spans(&self) -> impl Iterator<Item = MatchSpan> + '_ {
        self.first_span
            .into_iter()
            .chain(self.extra_spans.iter().copied())
    }

    /// True when this chunk continues a line that a previous chunk started.
    pub fn is_continuation(&self) -> bool {
        self.flags & LINE_FLAG_CONTINUATION != 0
    }

    /// True when this chunk is the last one for its line.
    pub fn is_final(&self) -> bool {
        self.flags & LINE_FLAG_FINAL != 0
    }
}

/// Zero-copy batch view passed to `PrinterSink::write_batch`.
#[derive(Debug, Clone, Copy)]
pub struct MatchBatchView<'a> {
    /// Buffer that `records` index into.
    pub chunk: &'a [u8],
    /// Lines in output order.
    pub records: &'a [LineMatchRecord],
    /// Spans that `records` index into through `submatch_start_index`.
    pub spans: &'a [MatchSpan],
    /// Capture groups for the spans, line-relative.
    pub captures: &'a CaptureSlots,
}

/// Batch record used for context (`-B`/`-C`) and `-U` multiline paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct LineMatchRecord {
    /// First byte of the line in `MatchBatchView::chunk`.
    pub line_start_bytes: ByteOffset,
    /// One past the last byte of the line (terminator included).
    pub line_end_bytes: ByteOffset,
    /// Index of this line's first span in `MatchBatchView::spans`.
    pub submatch_start_index: u32,
    /// Number of spans on this line.
    pub submatch_count: u16,
    /// What kind of line this is.
    pub kind: LineKind,
    /// `LINE_FLAG_*` bits.
    pub flags: u8,
    /// One-based line number, or 0 when line numbers are not needed.
    pub line_number: LineNumber,
    /// Offset of the line start from the start of the file.
    pub absolute_offset_bytes: FileOffset,
}

impl LineMatchRecord {
    /// The bytes of this line inside `chunk`, or `None` when the record points outside it.
    pub fn line_of<'a>(&self, chunk: &'a [u8]) -> Option<&'a [u8]> {
        chunk.get(self.line_start_bytes.to_usize()..self.line_end_bytes.to_usize())
    }

    /// The spans of this line inside `spans`, or `None` when the record points outside it.
    pub fn spans_of<'a>(&self, spans: &'a [MatchSpan]) -> Option<&'a [MatchSpan]> {
        let start = usize::try_from(self.submatch_start_index).ok()?;
        let end = start.checked_add(usize::from(self.submatch_count))?;
        spans.get(start..end)
    }
}

const _: () = assert!(std::mem::size_of::<ByteOffset>() == 4);
const _: () = assert!(std::mem::align_of::<ByteOffset>() == 4);
const _: () = assert!(std::mem::size_of::<FileOffset>() == 8);
const _: () = assert!(std::mem::align_of::<FileOffset>() == 8);
const _: () = assert!(std::mem::size_of::<LineNumber>() == 8);
const _: () = assert!(std::mem::align_of::<LineNumber>() == 8);
const _: () = assert!(std::mem::size_of::<FileId>() == 4);
const _: () = assert!(std::mem::align_of::<FileId>() == 4);
const _: () = assert!(std::mem::size_of::<PatternId>() == 2);
const _: () = assert!(std::mem::align_of::<PatternId>() == 2);
const _: () = assert!(std::mem::size_of::<LineKind>() == 1);
const _: () = assert!(std::mem::size_of::<Option<NonZeroU64>>() == 8);
const _: () = assert!(std::mem::size_of::<MatchLineView<'_>>() <= 64);
const _: () = assert!(std::mem::size_of::<CachePadded<u8>>() == 128);
const _: () = assert!(std::mem::align_of::<CachePadded<u8>>() == 128);
const _: () = assert!(std::mem::size_of::<CachePadded<[u8; 129]>>() == 256);
const _: () = assert!(std::mem::size_of::<MatchSpan>() == 8);
const _: () = assert!(std::mem::align_of::<MatchSpan>() == 4);
const _: () = assert!(std::mem::size_of::<LineMatchRecord>() == 32);
const _: () = assert!(std::mem::align_of::<LineMatchRecord>() == 8);
const _: () = assert!(LINE_FLAG_CONTINUATION & LINE_FLAG_FINAL == 0);
const _: () = assert!(LINE_FLAG_CONTINUATION & LINE_FLAG_HAS_CRLF == 0);
const _: () = assert!(LINE_FLAG_FINAL & LINE_FLAG_HAS_CRLF == 0);
const _: () = {
    const fn assert_copy<T: Copy>() {}
    assert_copy::<ByteOffset>();
    assert_copy::<FileOffset>();
    assert_copy::<LineNumber>();
    assert_copy::<FileId>();
    assert_copy::<PatternId>();
    assert_copy::<LineKind>();
    assert_copy::<MatchSpan>();
    assert_copy::<LineMatchRecord>();
    assert_copy::<MatchLineView<'static>>();
    assert_copy::<MatchBatchView<'static>>();
};

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: u32, end: u32) -> MatchSpan {
        MatchSpan::new(ByteOffset(start), ByteOffset(end))
    }

    #[test]
    fn byte_offset_round_trips_and_rejects_overflow() {
        assert_eq!(ByteOffset::from_usize(7), Some(ByteOffset(7)));
        assert_eq!(ByteOffset(7).to_usize(), 7);
        assert_eq!(ByteOffset::from_usize(usize::MAX), None);
    }

    #[test]
    fn line_number_counts_from_one() {
        assert_eq!(LineNumber::FIRST.next(), LineNumber(2));
        assert_eq!(LineNumber(u64::MAX).next(), LineNumber(u64::MAX));
    }

    #[test]
    fn line_kind_discriminants_are_stable() {
        assert_eq!(LineKind::Match as u8, 0);
        assert_eq!(LineKind::Context as u8, 1);
        assert_eq!(LineKind::Separator as u8, 2);
        assert_eq!(LineKind::from_u8(1), Some(LineKind::Context));
        assert_eq!(LineKind::from_u8(3), None);
    }

    #[test]
    fn span_slices_stay_inside_the_line() {
        let line = b"hello world\n";
        assert_eq!(span(6, 11).slice_of(line), Some(&b"world"[..]));
        assert_eq!(span(0, 0).slice_of(line), Some(&b""[..]));
        assert_eq!(span(6, 99).slice_of(line), None);
        assert_eq!(span(6, 11).len_bytes(), 5);
        assert!(span(3, 3).is_empty());
        assert_eq!(MatchSpan::from_range(5, 4), None);
    }

    #[test]
    fn view_spans_chain_first_and_extra() {
        let extra = [span(4, 6), span(8, 9)];
        let view = MatchLineView {
            line: b"abc def ghi\n",
            line_number: NonZeroU64::new(3),
            absolute_offset_bytes: FileOffset(0),
            first_span: Some(span(0, 3)),
            extra_spans: &extra,
            flags: LINE_FLAG_FINAL,
        };
        assert_eq!(view.span_count(), 3);
        assert_eq!(view.spans().count(), 3);
        assert!(view.is_final());
        assert!(!view.is_continuation());
    }

    #[test]
    fn record_accessors_reject_out_of_range() {
        let record = LineMatchRecord {
            line_start_bytes: ByteOffset(2),
            line_end_bytes: ByteOffset(5),
            submatch_start_index: 1,
            submatch_count: 2,
            kind: LineKind::Match,
            flags: 0,
            line_number: LineNumber(1),
            absolute_offset_bytes: FileOffset(2),
        };
        let spans = [span(0, 1), span(1, 2), span(2, 3)];
        assert_eq!(record.line_of(b"abcdefg"), Some(&b"cde"[..]));
        assert_eq!(record.line_of(b"abc"), None);
        assert_eq!(record.spans_of(&spans), Some(&spans[1..3]));
        assert_eq!(record.spans_of(&spans[..2]), None);
    }

    #[test]
    fn cache_padded_derefs() {
        let mut padded = CachePadded::new(5_u32);
        *padded += 1;
        assert_eq!(*padded, 6);
        assert_eq!(padded.into_inner(), 6);
    }
}
