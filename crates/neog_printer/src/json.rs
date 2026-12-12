//! The JSON Lines printer, `rg --json`.
//!
//! Each file writes a `begin` message on its first match or context line, then `match` and
//! `context` messages, then an `end` message. The run ends with a `summary` message. The keys
//! come in the order `rg` writes them.

use std::num::NonZeroU64;
use std::time::Instant;

use neog_common::{
    CaptureSlots, FileOffset, FileStats, InterpolateContext, LineKind, MatchBatchView,
    MatchLineView, PrinterConfig, PrinterSink, ReplacementTemplate, SearchStats, SearchTarget,
};

use crate::escape::JsonEscaper;
use crate::item::Item;
use crate::lineno::LineNumberFormatter;
use crate::path::PathState;
use crate::report::{push_u64, write_json_file_stats, write_json_summary};
use crate::standard::chunk_is_last;
use crate::text::{SpanList, widen};

/// What one file has written so far.
#[derive(Debug, Clone, Copy, Default)]
struct JsonFile {
    begun: bool,
    open: bool,
    first_submatch: bool,
    binary: Option<u64>,
    bytes: u64,
}

/// The lines of a `-U` block that share one message, and the spans that fall in them.
struct Group {
    range: (usize, usize),
    first: usize,
    count: usize,
    number: Option<u64>,
}

/// The inputs that every submatch of one message shares.
struct SubCtx<'a> {
    line: &'a [u8],
    spans: SpanList<'a>,
    caps: &'a CaptureSlots,
    caps_base: usize,
}

/// The JSON Lines printer.
#[derive(Debug)]
pub struct JsonPrinter {
    template: Option<std::sync::Arc<ReplacementTemplate>>,
    escaper: JsonEscaper,
    path: PathState,
    lineno: LineNumberFormatter,
    replacement: Vec<u8>,
    term: u8,
    file: JsonFile,
    bytes_printed: u64,
    started: Instant,
}

impl JsonPrinter {
    /// A printer for `config`. Only the replacement template matters; JSON ignores colour,
    /// headings, and every other presentation flag.
    pub fn new(config: &PrinterConfig) -> Self {
        let template = config.replacement.clone().map(std::sync::Arc::new);
        Self::with_template(template, if config.null_data { 0 } else { b'\n' })
    }

    fn with_template(template: Option<std::sync::Arc<ReplacementTemplate>>, term: u8) -> Self {
        let replacing = template.is_some();
        let scratch = Vec::with_capacity(if replacing { 4096 } else { 0 });
        assert!(
            !replacing || scratch.capacity() >= 4096,
            "the replacement scratch is preallocated"
        );
        assert!(
            replacing || scratch.capacity() == 0,
            "no scratch without -r"
        );
        Self {
            template,
            escaper: JsonEscaper::new(),
            path: PathState::new(),
            lineno: LineNumberFormatter::new(),
            replacement: scratch,
            term,
            file: JsonFile::default(),
            bytes_printed: 0,
            started: Instant::now(),
        }
    }

    /// A printer for another worker, with the replacement template of this one.
    #[must_use]
    pub fn fork(&self) -> Self {
        let mut forked = Self::with_template(self.template.clone(), self.term);
        forked.started = self.started;
        forked
    }

    /// Sets the instant that the `summary` message measures `elapsed_total` from.
    pub fn set_run_start(&mut self, started: Instant) {
        self.started = started;
    }

    /// Bytes this printer has written over all files.
    pub fn bytes_printed(&self) -> u64 {
        self.bytes_printed
    }

    /// Writes the `begin` message the first time a file has something to say.
    fn ensure_begun(&mut self, out: &mut Vec<u8>) {
        assert!(self.path.is_present(), "a JSON file always has a path");
        if self.file.begun {
            return;
        }
        let before = out.len();
        self.file.begun = true;
        self.path.format_json(self.escaper);
        out.extend_from_slice(b"{\"type\":\"begin\",\"data\":{");
        out.extend_from_slice(self.path.formatted());
        out.extend_from_slice(b"}}\n");
        assert!(out.len() > before && out.ends_with(b"}}\n"));
    }

    /// Writes everything up to and including `"submatches":[`.
    fn open_message(&mut self, item: &Item<'_>, out: &mut Vec<u8>) {
        assert!(self.file.begun, "a message follows the begin message");
        assert!(item.number != Some(0), "line numbers are one-based");
        let head: &[u8] = if item.context {
            b"{\"type\":\"context\",\"data\":{"
        } else {
            b"{\"type\":\"match\",\"data\":{"
        };
        out.extend_from_slice(head);
        out.extend_from_slice(self.path.formatted());
        out.extend_from_slice(b",\"lines\":");
        self.escaper.write_line_data(out, item.line);
        out.extend_from_slice(b",\"line_number\":");
        match item.number {
            Some(number) => out.extend_from_slice(self.lineno.format(number)),
            None => out.extend_from_slice(b"null"),
        }
        out.extend_from_slice(b",\"absolute_offset\":");
        push_u64(out, item.offset);
        out.extend_from_slice(b",\"submatches\":[");
        self.file.open = true;
        self.file.first_submatch = true;
        assert!(
            out.ends_with(b"\"submatches\":["),
            "a message opens its submatch list"
        );
    }

    /// Writes one submatch object, with its offsets relative to `rebase`.
    fn write_submatch(&mut self, out: &mut Vec<u8>, ctx: &SubCtx<'_>, at: (usize, usize)) {
        let (index, rebase) = at;
        let span = ctx.spans.get(index);
        let (start, end) = (span.start_bytes.to_usize(), span.end_bytes.to_usize());
        assert!(
            rebase <= start && end <= ctx.line.len(),
            "a submatch lies inside its lines"
        );
        assert!(self.file.open, "a submatch follows its message head");
        if !self.file.first_submatch {
            out.push(b',');
        }
        self.file.first_submatch = false;
        out.extend_from_slice(b"{\"match\":");
        self.escaper.write_data(out, &ctx.line[start..end]);
        if let Some(template) = &self.template {
            self.replacement.clear();
            let interpolate = InterpolateContext {
                line: ctx.line,
                match_span: span,
                match_index: ctx.caps_base + index,
                captures: ctx.caps,
            };
            template.interpolate(&interpolate, &mut self.replacement);
            out.extend_from_slice(b",\"replacement\":");
            self.escaper.write_data(out, &self.replacement);
        }
        out.extend_from_slice(b",\"start\":");
        push_u64(out, widen(start - rebase));
        out.extend_from_slice(b",\"end\":");
        push_u64(out, widen(end - rebase));
        out.push(b'}');
        assert!(out.ends_with(b"}") && !self.file.first_submatch);
    }

    /// Writes the spans of `item` and, when `last`, closes the message.
    fn write_spans(&mut self, item: &Item<'_>, caps: &CaptureSlots, out: &mut Vec<u8>, last: bool) {
        assert!(item.spans_fit(), "spans are relative to the line");
        assert!(self.file.open, "spans follow a message head");
        let ctx = SubCtx {
            line: item.line,
            spans: item.spans,
            caps,
            caps_base: item.caps_base,
        };
        for index in 0..item.spans.len() {
            self.write_submatch(out, &ctx, (index, 0));
        }
        if last {
            out.extend_from_slice(b"]}}\n");
            self.file.open = false;
        }
        assert!(out.ends_with(b"}") || out.ends_with(b"}}\n") || out.ends_with(b"["));
    }

    fn match_line(&mut self, view: &MatchLineView<'_>, caps: &CaptureSlots, out: &mut Vec<u8>) {
        assert!(
            view.span_count() <= view.line.len() + 1,
            "at most one match per position"
        );
        self.ensure_begun(out);
        let item = Item {
            context: false,
            line: view.line,
            number: view.line_number.map(NonZeroU64::get),
            offset: view.absolute_offset_bytes.0,
            spans: SpanList::new(view.first_span, view.extra_spans),
            caps_base: 0,
            multi: false,
        };
        if !view.is_continuation() || !self.file.open {
            self.open_message(&item, out);
        }
        self.write_spans(
            &item,
            caps,
            out,
            chunk_is_last(view.flags, view.span_count()),
        );
    }

    fn batch(&mut self, batch: &MatchBatchView<'_>, out: &mut Vec<u8>) {
        assert!(
            batch.records.len() < usize::MAX / 64,
            "a batch has a bounded record count"
        );
        assert!(
            batch.spans.len() < usize::MAX / 64,
            "a batch has a bounded span count"
        );
        for record in batch.records {
            if record.kind == LineKind::Separator {
                continue;
            }
            let (Some(line), Some(spans)) =
                (record.line_of(batch.chunk), record.spans_of(batch.spans))
            else {
                continue;
            };
            self.ensure_begun(out);
            let item = Item {
                context: record.kind == LineKind::Context,
                line,
                number: (record.line_number.0 != 0).then_some(record.line_number.0),
                offset: record.absolute_offset_bytes.0,
                spans: SpanList::from_slice(spans),
                caps_base: usize::try_from(record.submatch_start_index).unwrap_or(0),
                multi: false,
            };
            if item.context || !contains_inner_terminator(line, self.term) {
                self.open_message(&item, out);
                self.write_spans(&item, batch.captures, out, true);
            } else {
                self.write_block(&item, batch.captures, out);
            }
        }
    }

    /// A `-U` block: one message per run of lines that a match connects.
    fn write_block(&mut self, item: &Item<'_>, caps: &CaptureSlots, out: &mut Vec<u8>) {
        assert!(
            contains_inner_terminator(item.line, self.term),
            "a block has several lines"
        );
        assert!(item.spans_fit(), "spans are relative to the block");
        let ctx = SubCtx {
            line: item.line,
            spans: item.spans,
            caps,
            caps_base: item.caps_base,
        };
        let total = item.spans.len();
        let (mut start, mut end, mut line_index) = (0, 0, 0_u64);
        let (mut consumed, mut pending) = (0, 0);
        let mut number = item.number;
        while end < item.line.len() {
            end = item.line[end..]
                .iter()
                .position(|&byte| byte == self.term)
                .map_or(item.line.len(), |index| end + index + 1);
            while consumed + pending < total && item.spans.bounds(consumed + pending).0 < end {
                pending += 1;
            }
            line_index += 1;
            if pending > 0 && item.spans.bounds(consumed + pending - 1).1 > end {
                continue;
            }
            let group = Group {
                range: (start, end),
                first: consumed,
                count: pending,
                number,
            };
            self.write_group(item, &ctx, &group, out);
            consumed += pending;
            pending = 0;
            start = end;
            number = item.number.map(|base| base.saturating_add(line_index));
        }
        assert_eq!(end, item.line.len(), "every line of the block was visited");
        assert!(consumed <= total, "no span is used twice");
    }

    /// Writes the message for the lines of `group` and the spans that fall in them.
    fn write_group(&mut self, item: &Item<'_>, ctx: &SubCtx<'_>, group: &Group, out: &mut Vec<u8>) {
        let (start, end) = group.range;
        assert!(
            start < end && end <= item.line.len(),
            "a group is a non-empty run of lines"
        );
        assert!(
            group.first + group.count <= item.spans.len(),
            "a group uses existing spans"
        );
        let lines = Item {
            line: &item.line[start..end],
            number: group.number,
            offset: item.offset.saturating_add(widen(start)),
            ..*item
        };
        self.open_message(&lines, out);
        for index in group.first..group.first + group.count {
            self.write_submatch(out, ctx, (index, start));
        }
        out.extend_from_slice(b"]}}\n");
        self.file.open = false;
        assert!(out.ends_with(b"]}}\n"), "a group closes its message");
    }
}

/// True when `line` has a terminator before its last byte, which makes it a multi-line block.
fn contains_inner_terminator(line: &[u8], term: u8) -> bool {
    assert!(line.len() < usize::MAX, "a line has a real length");
    assert!(
        term == b'\n' || term == 0,
        "a terminator is a newline or a NUL"
    );
    line.len() > 1 && line[..line.len() - 1].contains(&term)
}

impl PrinterSink for JsonPrinter {
    fn begin_file(&mut self, target: &SearchTarget<'_>, _out: &mut Vec<u8>) {
        assert!(!self.file.open, "the previous file closed its last message");
        self.file = JsonFile::default();
        self.path.begin(target, None, true);
        self.lineno.reset();
        assert!(self.path.is_present());
    }

    fn write_match_line(
        &mut self,
        view: &MatchLineView<'_>,
        captures: &CaptureSlots,
        out: &mut Vec<u8>,
    ) {
        let before = out.len();
        assert!(
            !self.file.open || view.is_continuation(),
            "a message is open only mid-line"
        );
        self.match_line(view, captures, out);
        assert!(out.len() > before, "a match line always writes a message");
        self.file.bytes += widen(out.len() - before);
    }

    fn write_batch(&mut self, batch: &MatchBatchView<'_>, out: &mut Vec<u8>) {
        let before = out.len();
        self.batch(batch, out);
        self.file.bytes += widen(out.len() - before);
    }

    fn on_binary_detected(&mut self, offset: FileOffset) {
        self.file.binary = Some(offset.0);
    }

    fn end_file(
        &mut self,
        binary_offset: Option<FileOffset>,
        stats: &FileStats,
        out: &mut Vec<u8>,
    ) {
        assert!(
            !self.file.open,
            "every message is closed at the end of a file"
        );
        assert!(
            stats.searches_with_match <= stats.searches,
            "a match needs a search"
        );
        self.bytes_printed = self.bytes_printed.saturating_add(self.file.bytes);
        if !self.file.begun {
            return;
        }
        out.extend_from_slice(b"{\"type\":\"end\",\"data\":{");
        out.extend_from_slice(self.path.formatted());
        out.extend_from_slice(b",\"binary_offset\":");
        match binary_offset.map(|offset| offset.0).or(self.file.binary) {
            Some(offset) => push_u64(out, offset),
            None => out.extend_from_slice(b"null"),
        }
        out.extend_from_slice(b",\"stats\":");
        write_json_file_stats(out, stats, self.file.bytes);
        out.extend_from_slice(b"}}\n");
        assert!(
            out.ends_with(b"}}}\n"),
            "the end message closes data and object"
        );
    }

    fn finish(&mut self, total: &SearchStats, out: &mut Vec<u8>) {
        let printed = total.bytes_printed.max(self.bytes_printed);
        assert!(printed >= self.bytes_printed);
        write_json_summary(out, total, printed, self.started.elapsed());
        assert!(out.ends_with(b"\"type\":\"summary\"}\n"));
    }
}
