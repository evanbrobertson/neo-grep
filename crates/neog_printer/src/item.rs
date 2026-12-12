//! Small value types that carry one output line through the standard printer.

use neog_common::limits::MATCH_SPAN_SLAB_CAPACITY;
use neog_common::{ByteOffset, CaptureSlots, InterpolateContext, MatchSpan, ReplacementTemplate};

use crate::text::SpanList;

const _: () = assert!(
    MATCH_SPAN_SLAB_CAPACITY > 1,
    "a chunk holds more than one span"
);

/// One line to print, before replacement and before granularity gating.
#[derive(Debug, Clone, Copy)]
pub struct Item<'a> {
    /// A context line.
    pub context: bool,
    /// The line, terminator included when it has one.
    pub line: &'a [u8],
    /// The line number, when the printer shows one.
    pub number: Option<u64>,
    /// Offset of the line start from the start of the file.
    pub offset: u64,
    /// The matches on the line, relative to `line`.
    pub spans: SpanList<'a>,
    /// Index into the capture slots of the first span.
    pub caps_base: usize,
    /// The line is a multi-line block from `-U`.
    pub multi: bool,
}

impl Item<'_> {
    /// True when every span lies inside the line, which is how spans are defined.
    pub fn spans_fit(&self) -> bool {
        let count = self.spans.len();
        count == 0
            || (self.spans.bounds(0).0 <= self.line.len()
                && self.spans.bounds(count - 1).1 <= self.line.len())
    }
}

/// The fields of the prelude that do not depend on the line text.
#[derive(Debug, Clone, Copy)]
pub struct Meta {
    /// The line number.
    pub number: Option<u64>,
    /// Offset of the line start from the start of the file.
    pub offset: u64,
    /// The line is a multi-line block from `-U`.
    pub multi: bool,
}

/// What goes in front of a line: path, line number, column, byte offset.
#[derive(Debug, Clone, Copy)]
pub struct Prelude {
    /// A context line, which uses the context separator.
    pub context: bool,
    /// The line number.
    pub number: Option<u64>,
    /// The byte offset to print with `-b`.
    pub offset: u64,
    /// The one-based column, when the line has a match.
    pub column: Option<u64>,
}

/// A buffer that builds the text of a line after `-r` replaced its matches.
#[derive(Debug, Default)]
pub struct ReplScratch {
    /// The replaced line.
    pub buf: Vec<u8>,
    /// Where each replacement sits inside `buf`.
    pub spans: Vec<MatchSpan>,
    copied: usize,
}

impl ReplScratch {
    /// Room for a 64 KiB line and one chunk of spans, so that ordinary lines never grow it.
    pub fn with_capacity() -> Self {
        let scratch = Self {
            buf: Vec::with_capacity(64 * 1024),
            spans: Vec::with_capacity(MATCH_SPAN_SLAB_CAPACITY),
            copied: 0,
        };
        assert!(
            scratch.buf.capacity() >= 64 * 1024,
            "room for an ordinary line"
        );
        assert!(
            scratch.spans.capacity() >= MATCH_SPAN_SLAB_CAPACITY,
            "room for one chunk"
        );
        scratch
    }

    /// Forgets the line.
    pub fn clear(&mut self) {
        self.buf.clear();
        self.spans.clear();
        self.copied = 0;
    }

    /// Replaces every span of `item`, in order, after what earlier calls did.
    pub fn append(&mut self, template: &ReplacementTemplate, item: &Item<'_>, caps: &CaptureSlots) {
        assert!(item.spans_fit(), "spans are relative to the line");
        assert!(
            self.copied <= item.line.len(),
            "the copy cursor stays inside the line"
        );
        for index in 0..item.spans.len() {
            let span = item.spans.get(index);
            let start = span.start_bytes.to_usize();
            if self.copied < start {
                self.buf.extend_from_slice(&item.line[self.copied..start]);
            }
            let from = self.buf.len();
            let context = InterpolateContext {
                line: item.line,
                match_span: span,
                match_index: item.caps_base + index,
                captures: caps,
            };
            template.interpolate(&context, &mut self.buf);
            let to = self.buf.len();
            if let Some(replaced) = MatchSpan::from_range(from, to) {
                self.spans.push(replaced);
            }
            self.copied = self.copied.max(span.end_bytes.to_usize());
        }
    }

    /// Adds what follows the last span.
    pub fn finish(&mut self, line: &[u8]) {
        assert!(self.copied <= line.len());
        self.buf.extend_from_slice(&line[self.copied..]);
        self.copied = line.len();
    }

    /// Replaces the matches of one line in one call.
    pub fn rebuild(
        &mut self,
        template: &ReplacementTemplate,
        item: &Item<'_>,
        caps: &CaptureSlots,
    ) {
        self.clear();
        self.append(template, item, caps);
        self.finish(item.line);
    }
}

/// A span `[0, len)`, for printing one match as a line of its own.
pub fn whole_span(len: usize) -> MatchSpan {
    let end = ByteOffset::from_usize(len);
    assert!(end.is_some(), "a line is shorter than u32::MAX bytes");
    MatchSpan::new(ByteOffset(0), end.unwrap_or(ByteOffset(0)))
}

/// Accumulates the chunks of one line that has more matches than a single call can carry.
#[derive(Debug, Default)]
pub struct Pending {
    /// A line is open.
    pub active: bool,
    /// Every span seen so far, relative to the line.
    pub spans: Vec<MatchSpan>,
    /// The replaced line so far, when `-r` is set.
    pub repl: ReplScratch,
}

impl Pending {
    /// Preallocates for `replace` (the `-r` buffers) or not.
    pub fn new(replace: bool, chunked: bool) -> Self {
        assert!(!replace || chunked || MATCH_SPAN_SLAB_CAPACITY > 1);
        Self {
            active: false,
            spans: if chunked {
                Vec::with_capacity(MATCH_SPAN_SLAB_CAPACITY)
            } else {
                Vec::new()
            },
            repl: if replace && chunked {
                ReplScratch::with_capacity()
            } else {
                ReplScratch::default()
            },
        }
    }

    /// Starts a new line.
    pub fn open(&mut self) {
        self.active = true;
        self.spans.clear();
        self.repl.clear();
    }
}
