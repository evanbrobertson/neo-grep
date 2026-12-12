//! The standard printer: `path:line:column:text` lines, headings, context, and colour.
//!
//! It keeps the output of `rg 16.0.0` byte for byte. The file path is copied by `begin_file`
//! and formatted on the first line that prints, so a file with no match costs nothing.

use std::io::Write;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::Instant;

use neog_common::limits::MATCH_SPAN_SLAB_CAPACITY;
use neog_common::{
    BinaryMode, CaptureSlots, ContextConfig, FileOffset, FileStats, LINE_FLAG_CONTINUATION,
    LINE_FLAG_FINAL, LineKind, MatchBatchView, MatchLineView, PrinterConfig, PrinterSink,
    SearchStats, SearchTarget,
};

use crate::item::{Item, Pending, Prelude, ReplScratch};
use crate::lineno::LineNumberFormatter;
use crate::path::{PathState, write_link_close};
use crate::report::{escape_len, push_u64, write_stats_text};
use crate::settings::Settings;
use crate::text::{SpanList, widen};

/// What one file has printed so far.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FileState {
    /// The binary mode that applies to this file.
    pub mode: BinaryMode,
    /// The heading or first line of the file is out.
    pub written: bool,
    /// Offset of the first NUL, once the searcher reports it under `BinaryMode::Convert`.
    pub binary: Option<u64>,
    /// A match was found after the NUL and left unprinted.
    pub suppressed: bool,
    /// Bytes this printer appended to the output for this file.
    pub bytes: u64,
    /// Whether the path can be a hyperlink, once known.
    pub link_ok: Option<bool>,
}

impl FileState {
    fn new(mode: BinaryMode) -> Self {
        Self {
            mode,
            written: false,
            binary: None,
            suppressed: false,
            bytes: 0,
            link_ok: None,
        }
    }
}

/// The standard printer.
#[derive(Debug)]
pub struct StandardPrinter {
    /// Shared by every worker's printer; nothing here changes after construction.
    pub(crate) cfg: Arc<Settings>,
    /// Every matching block prints line by line, as `rg` does under `-U` for a pattern that
    /// can span lines or holds an anchor. Set by `set_block_output`.
    pub(crate) block_output: bool,
    /// This printer writes the separator between files, until `take_file_separator`.
    writes_separator: bool,
    pub(crate) path: PathState,
    pub(crate) lineno: LineNumberFormatter,
    pub(crate) repl: ReplScratch,
    pub(crate) pending: Pending,
    pub(crate) file: FileState,
    /// Which lines `write_plain` may print for the current file.
    plain: PlainShape,
    ever_written: bool,
    bytes_printed: u64,
    started: Instant,
}

/// What a plain line of the current file looks like in front of its text, which decides whether
/// `write_plain` may print it. Set once per file by `begin_file`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlainShape {
    /// Lines go through the general path.
    Off,
    /// `[number:]text`: no path in front, because there is none or `--heading` printed it.
    NoPath,
    /// `path:[number:]text`, the recursive `rg pat .` shape.
    WithPath,
}

impl PlainShape {
    fn of(cfg: &Settings, path_present: bool) -> Self {
        if !cfg.plain_body {
            Self::Off
        } else if !path_present || cfg.heading {
            Self::NoPath
        } else if cfg.path_terminator.is_none() {
            Self::WithPath
        } else {
            Self::Off
        }
    }
}

/// True when `view` is the last chunk of its line. A call that sets neither flag is a whole
/// line unless it is full, in which case the searcher must still send a continuation.
pub fn chunk_is_last(flags: u8, span_count: usize) -> bool {
    let last = flags & LINE_FLAG_FINAL != 0
        || (flags & LINE_FLAG_CONTINUATION == 0 && span_count < MATCH_SPAN_SLAB_CAPACITY);
    assert!(!last || flags & LINE_FLAG_FINAL != 0 || span_count < MATCH_SPAN_SLAB_CAPACITY);
    last
}

impl StandardPrinter {
    /// Builds a printer. `context` says whether `-A`, `-B`, or `-C` is active, which adds the
    /// separator between files.
    pub fn new(config: &PrinterConfig, context: &ContextConfig) -> Self {
        Self::with_settings(Arc::new(Settings::new(config, context)))
    }

    /// A printer for another worker. It shares the settings of this one and starts with no
    /// file state, so it prints what a printer from `new` prints, but for a separator already
    /// taken and a block output already set.
    #[must_use]
    pub fn fork(&self) -> Self {
        let mut forked = Self::with_settings(Arc::clone(&self.cfg));
        forked.block_output = self.block_output;
        forked.writes_separator = self.writes_separator;
        forked.started = self.started;
        forked
    }

    fn with_settings(cfg: Arc<Settings>) -> Self {
        assert!(!cfg.term.bytes.is_empty(), "a line has a terminator");
        assert!(cfg.link.is_none() || cfg.color, "hyperlinks need colour");
        assert!(cfg.field_match.len() < 1 << 16 && cfg.field_context.len() < 1 << 16);
        let replace = cfg.replacement.is_some();
        let chunked = !(cfg.only_matching || cfg.per_match);
        let repl = if replace {
            ReplScratch::with_capacity()
        } else {
            ReplScratch::default()
        };
        Self {
            pending: Pending::new(replace, chunked),
            repl,
            path: PathState::new(),
            lineno: LineNumberFormatter::new(),
            file: FileState::new(cfg.binary_mode),
            writes_separator: cfg.file_separator.is_some(),
            block_output: false,
            cfg,
            plain: PlainShape::Off,
            ever_written: false,
            bytes_printed: 0,
            started: Instant::now(),
        }
    }

    /// Turns block output on or off. With `-U`, `rg` prints every matching block line by line
    /// when the pattern can match a line terminator or holds an anchor, even a block of one line:
    /// a replacement is split into lines, and `-o` skips empty matches.
    pub fn set_block_output(&mut self, on: bool) {
        self.block_output = on;
    }

    /// Sets the instant that `--stats` measures "seconds total" from.
    pub fn set_run_start(&mut self, started: Instant) {
        self.started = started;
    }

    /// Stops this printer from writing the separator between files and returns the separator
    /// with its line terminator. A caller that merges the output of several printers writes it
    /// once, between the outputs of two files, in the order the files reach the output.
    pub fn take_file_separator(&mut self) -> Option<Vec<u8>> {
        if !self.writes_separator {
            return None;
        }
        self.writes_separator = false;
        let mut separator = self.cfg.file_separator.clone()?;
        separator.extend_from_slice(self.cfg.term.bytes);
        assert!(!separator.is_empty(), "a separator ends with a terminator");
        Some(separator)
    }

    /// Bytes this printer has written over all files.
    pub fn bytes_printed(&self) -> u64 {
        self.bytes_printed
    }

    /// Adds what was appended to `out` since `before` to the bytes of this file. Colour and
    /// hyperlink escapes do not count, so `--stats` agrees with `rg`.
    fn account(&mut self, out: &[u8], before: usize) {
        assert!(before <= out.len(), "a printer only appends");
        let mut written = out.len() - before;
        if self.cfg.color && self.cfg.stats {
            written -= escape_len(&out[before..]);
        }
        self.file.bytes += widen(written);
        assert!(
            self.file.bytes >= widen(written),
            "the byte count does not wrap"
        );
    }

    /// Formats the path and decides whether it can be a hyperlink. Idempotent per file.
    pub(crate) fn ensure_path_ready(&mut self) {
        assert!(
            self.cfg.link.is_none() || self.cfg.color,
            "hyperlinks need colour"
        );
        if !self.path.is_present() {
            return;
        }
        let style = self.cfg.color.then_some(&self.cfg.palette.path);
        self.path.format_display(style);
        if self.cfg.link.is_some() && self.file.link_ok.is_none() {
            self.file.link_ok = Some(self.path.ensure_link_path());
        }
    }

    /// Writes what must come before the first line of a file: the separator between files and
    /// the heading.
    pub(crate) fn begin_output(&mut self, out: &mut Vec<u8>) {
        assert!(
            self.file.binary.is_none(),
            "nothing prints after a NUL under convert"
        );
        if self.file.written {
            return;
        }
        self.file.written = true;
        self.ensure_path_ready();
        if self.plain == PlainShape::WithPath {
            self.path.join_field(&self.cfg.field_match);
        }
        if let Some(separator) = self
            .cfg
            .file_separator
            .as_ref()
            .filter(|_| self.writes_separator)
        {
            if self.ever_written {
                out.extend_from_slice(separator);
                out.extend_from_slice(self.cfg.term.bytes);
            }
        }
        if self.cfg.heading && self.path.is_present() {
            self.write_path_link(out);
            match self.cfg.path_terminator {
                Some(byte) => out.push(byte),
                None => out.extend_from_slice(self.cfg.term.bytes),
            }
        }
        self.ever_written = true;
        assert!(self.file.written && self.ever_written);
    }

    /// Appends the path, inside a hyperlink when it can be one.
    pub(crate) fn write_path_link(&self, out: &mut Vec<u8>) {
        let before = out.len();
        let linked = self.link_active();
        if linked {
            self.write_link_open(out, (None, None));
        }
        out.extend_from_slice(self.path.formatted());
        if linked {
            write_link_close(out);
        }
        assert!(
            out.len() > before || !self.path.is_present(),
            "a present path writes bytes"
        );
    }

    fn link_active(&self) -> bool {
        self.file.link_ok == Some(true)
    }

    fn write_link_open(&self, out: &mut Vec<u8>, position: (Option<u64>, Option<u64>)) {
        if let Some(config) = &self.cfg.link {
            self.path.write_link_open(config, position, out);
        }
    }

    /// Writes the path, line number, column, and byte offset in front of a line.
    pub(crate) fn write_prelude(&mut self, out: &mut Vec<u8>, at: &Prelude) {
        assert!(at.column != Some(0), "columns are one-based");
        assert!(self.file.written, "the heading is out before any prelude");
        let before = out.len();
        let per_line_link = self.link_active()
            && self
                .cfg
                .link
                .as_ref()
                .is_some_and(|link| link.is_line_dependent() || !self.cfg.heading);
        if per_line_link {
            self.write_link_open(out, (at.number, at.column));
        }
        let mut pending = Separator::None;
        if self.path.is_present() && !self.cfg.heading {
            out.extend_from_slice(self.path.formatted());
            pending = if self.cfg.path_terminator.is_some() {
                Separator::PathEnd
            } else {
                Separator::Field
            };
        }
        let field: &[u8] = if at.context {
            &self.cfg.field_context
        } else {
            &self.cfg.field_match
        };
        let end = self.cfg.path_terminator;
        if let (true, Some(number)) = (self.cfg.line_number, at.number) {
            pending.flush(out, field, end);
            let digits = self.lineno.format(number);
            styled(out, self.cfg.color, &self.cfg.palette.line, digits);
            pending = Separator::Field;
        }
        if let (true, Some(column)) = (self.cfg.column, at.column) {
            pending.flush(out, field, end);
            styled_number(out, self.cfg.color, &self.cfg.palette.column, column);
            pending = Separator::Field;
        }
        if self.cfg.byte_offset {
            pending.flush(out, field, end);
            styled_number(out, self.cfg.color, &self.cfg.palette.column, at.offset);
            pending = Separator::Field;
        }
        if per_line_link {
            write_link_close(out);
        }
        pending.flush(out, field, end);
        assert!(out.len() >= before, "a prelude only appends");
        assert!(per_line_link || !out[before..].starts_with(b"\x1b]8"));
    }

    /// Writes one context separator line.
    fn write_context_separator(&self, out: &mut Vec<u8>) {
        assert!(!self.cfg.term.bytes.is_empty());
        assert!(
            self.file.binary.is_none(),
            "nothing prints after a NUL under convert"
        );
        if let Some(separator) = &self.cfg.context_separator {
            out.extend_from_slice(separator);
            out.extend_from_slice(self.cfg.term.bytes);
        }
    }

    /// Writes `binary file matches` or the `WARNING` for a file that stopped at a NUL.
    #[cold]
    #[inline(never)]
    fn write_binary_message(&mut self, out: &mut Vec<u8>, offset: u64) {
        assert!(
            self.file.mode != BinaryMode::Text,
            "text mode never detects binary data"
        );
        let before = out.len();
        self.ensure_path_ready();
        if self.path.is_present() {
            self.write_path_link(out);
            out.extend_from_slice(b": ");
        }
        let lead = if self.file.mode == BinaryMode::Quit {
            "WARNING: stopped searching binary file after match"
        } else {
            "binary file matches"
        };
        let written = writeln!(out, "{lead} (found \"\\0\" byte around offset {offset})");
        assert!(written.is_ok(), "writing to a Vec cannot fail");
        assert!(out.len() > before && out.ends_with(b")\n"));
    }

    /// The line number the printer works with: none unless `-n` is on, as in `rg`, whose
    /// searcher does not count lines otherwise.
    fn line_number_of(&self, number: Option<u64>) -> Option<u64> {
        number.filter(|_| self.cfg.line_number)
    }

    /// The common case, a whole line that prints as `[path:][number:]line` after the first line
    /// of its file has written the heading. Returns false when the line needs the general path.
    fn write_plain(&mut self, view: &MatchLineView<'_>, out: &mut Vec<u8>) -> bool {
        let number = match (self.cfg.line_number, view.line_number) {
            (false, _) => None,
            (true, Some(number)) => Some(number.get()),
            (true, None) => return false,
        };
        let ready = self.plain != PlainShape::Off
            && self.file.written
            && self.file.binary.is_none()
            && !self.pending.active
            && !view.is_continuation();
        if !ready {
            return false;
        }
        if self.plain == PlainShape::WithPath {
            assert_eq!(
                self.path.joined().len(),
                self.path.formatted().len() + self.cfg.field_match.len(),
                "begin_output joined the path and the field separator"
            );
            out.extend_from_slice(self.path.joined());
        }
        if let Some(number) = number {
            assert!(number >= 1, "line numbers are one-based");
            out.extend_from_slice(self.lineno.format(number));
            out.extend_from_slice(&self.cfg.field_match);
        }
        out.extend_from_slice(view.line);
        if !self.cfg.term.is_suffix(view.line) {
            out.extend_from_slice(self.cfg.term.bytes);
        }
        assert_eq!(
            out.last(),
            Some(&self.cfg.term.byte),
            "a line ends with its terminator byte"
        );
        true
    }

    fn match_line(&mut self, view: &MatchLineView<'_>, caps: &CaptureSlots, out: &mut Vec<u8>) {
        assert!(
            view.span_count() <= view.line.len() + 1,
            "at most one match per position"
        );
        let item = Item {
            context: false,
            line: view.line,
            number: self.line_number_of(view.line_number.map(NonZeroU64::get)),
            offset: view.absolute_offset_bytes.0,
            spans: SpanList::new(view.first_span, view.extra_spans),
            caps_base: 0,
            multi: false,
        };
        let continuation = view.is_continuation();
        let last = chunk_is_last(view.flags, view.span_count());
        if !self.cfg.granular {
            if !continuation {
                self.emit(&item, caps, out);
            }
        } else if (!continuation && last) || self.cfg.only_matching || self.cfg.per_match {
            self.emit(&item, caps, out);
        } else {
            self.accumulate(&item, caps, last, out);
        }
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
                if self.file.binary.is_none() {
                    self.write_context_separator(out);
                }
                continue;
            }
            let (Some(line), Some(spans)) =
                (record.line_of(batch.chunk), record.spans_of(batch.spans))
            else {
                continue;
            };
            let context = record.kind == LineKind::Context;
            let item = Item {
                context,
                line,
                number: self
                    .line_number_of((record.line_number.0 != 0).then_some(record.line_number.0)),
                offset: record.absolute_offset_bytes.0,
                spans: SpanList::from_slice(spans),
                caps_base: usize::try_from(record.submatch_start_index).unwrap_or(0),
                multi: !context && self.block_output,
            };
            self.emit(&item, batch.captures, out);
        }
    }
}

/// The separator owed before the next field of a prelude.
#[derive(Debug, Clone, Copy)]
enum Separator {
    None,
    Field,
    PathEnd,
}

impl Separator {
    fn flush(self, out: &mut Vec<u8>, field: &[u8], path_end: Option<u8>) {
        assert!(
            !matches!(self, Self::PathEnd) || path_end.is_some(),
            "a path end is configured"
        );
        match self {
            Self::None => {}
            Self::Field => out.extend_from_slice(field),
            Self::PathEnd => out.extend(path_end),
        }
    }
}

/// Appends `text`, inside `style` when colour is on.
fn styled(out: &mut Vec<u8>, color: bool, style: &crate::style::Style, text: &[u8]) {
    assert!(!text.is_empty(), "a styled field has text");
    assert!(!color || !style.open().is_empty());
    if color {
        style.write(out, text);
    } else {
        out.extend_from_slice(text);
    }
}

/// Appends a decimal number, inside `style` when colour is on.
fn styled_number(out: &mut Vec<u8>, color: bool, style: &crate::style::Style, value: u64) {
    assert!(
        !color || !style.open().is_empty(),
        "a style opens with a reset"
    );
    let before = out.len();
    if color {
        out.extend_from_slice(style.open());
        push_u64(out, value);
        out.extend_from_slice(crate::style::RESET);
    } else {
        push_u64(out, value);
    }
    assert!(out.len() > before, "a number has at least one digit");
}

impl PrinterSink for StandardPrinter {
    fn needs_match_spans(&self) -> bool {
        self.cfg.granular
    }

    fn joins_adjacent_blocks(&self) -> bool {
        self.cfg.replacement.is_some()
    }

    fn begin_file(&mut self, target: &SearchTarget<'_>, _out: &mut Vec<u8>) {
        assert!(
            !self.pending.active,
            "the previous file closed its last line"
        );
        self.file = FileState::new(target.binary_mode(self.cfg.binary_mode));
        self.path
            .begin(target, self.cfg.path_separator, self.cfg.with_filename);
        self.plain = PlainShape::of(&self.cfg, self.path.is_present());
        self.lineno.reset();
        self.pending.active = false;
        assert_eq!(self.file.bytes, 0, "a new file starts with no output");
    }

    fn write_match_line(
        &mut self,
        view: &MatchLineView<'_>,
        captures: &CaptureSlots,
        out: &mut Vec<u8>,
    ) {
        let before = out.len();
        assert!(
            !self.pending.active || view.is_continuation(),
            "a line is open only mid-chunks"
        );
        if !self.write_plain(view, out) {
            self.match_line(view, captures, out);
        }
        self.account(out, before);
    }

    fn write_batch(&mut self, batch: &MatchBatchView<'_>, out: &mut Vec<u8>) {
        let before = out.len();
        self.batch(batch, out);
        self.account(out, before);
    }

    fn on_binary_detected(&mut self, offset: FileOffset) {
        self.file.binary = Some(offset.0);
    }

    fn stop_after_binary_match(&self) -> bool {
        true
    }

    fn plain_chunk_prefix(&mut self) -> Option<&[u8]> {
        let cfg = &*self.cfg;
        let plain = cfg.plain_body
            && !cfg.line_number
            && !cfg.stats
            && !cfg.heading
            && cfg.path_terminator.is_none()
            && !self.writes_separator
            && !self.block_output;
        if !plain || self.file.binary.is_some() || self.pending.active {
            return None;
        }
        if !self.path.is_present() {
            return Some(&[]);
        }
        self.ensure_path_ready();
        self.path.join_field(&self.cfg.field_match);
        Some(self.path.joined())
    }

    fn account_direct_bytes(&mut self, bytes: u64) {
        self.file.written = true;
        self.ever_written = true;
        self.file.bytes = self.file.bytes.saturating_add(bytes);
    }

    fn end_file(
        &mut self,
        binary_offset: Option<FileOffset>,
        stats: &FileStats,
        out: &mut Vec<u8>,
    ) {
        assert!(
            stats.searches_with_match <= stats.searches,
            "a match needs a search"
        );
        let before = out.len();
        self.pending.active = false;
        let offset = binary_offset.map(|offset| offset.0).or(self.file.binary);
        if let Some(offset) = offset {
            let matched =
                stats.matched_lines > 0 || stats.searches_with_match > 0 || self.file.suppressed;
            if matched && self.file.mode != BinaryMode::Text {
                self.write_binary_message(out, offset);
            }
        }
        self.account(out, before);
        self.bytes_printed = self.bytes_printed.saturating_add(self.file.bytes);
        self.ever_written |= self.file.bytes > 0;
        assert!(
            self.bytes_printed >= self.file.bytes,
            "the total covers the file"
        );
    }

    fn finish(&mut self, total: &SearchStats, out: &mut Vec<u8>) {
        if self.cfg.stats {
            let printed = total.bytes_printed.max(self.bytes_printed);
            write_stats_text(out, total, printed, self.started.elapsed());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neog_common::{ByteOffset, ColorChoice, MatchSpan, ReplacementTemplate};
    use std::path::Path;

    /// The addresses and capacities of every buffer a printer owns.
    fn footprint(printer: &StandardPrinter) -> [(usize, usize); 4] {
        [
            (printer.path.raw_ptr(), printer.path.raw_capacity()),
            (
                printer.repl.buf.as_ptr() as usize,
                printer.repl.buf.capacity(),
            ),
            (
                printer.repl.spans.as_ptr() as usize,
                printer.repl.spans.capacity(),
            ),
            (
                printer.pending.spans.as_ptr() as usize,
                printer.pending.spans.capacity(),
            ),
        ]
    }

    /// Prints the lines of `foo\n` for each of `numbers` under `config`, then reports a NUL.
    fn print_then_binary(config: &PrinterConfig, numbers: &[u64]) -> Vec<u8> {
        let mut printer = StandardPrinter::new(config, &ContextConfig::default());
        let mut out = Vec::new();
        let captures = CaptureSlots::new(1);
        printer.begin_file(&SearchTarget::explicit(Path::new("dir/f.txt")), &mut out);
        for &number in numbers {
            let view = MatchLineView {
                line: b"foo\n",
                line_number: NonZeroU64::new(number),
                absolute_offset_bytes: FileOffset(number * 4),
                first_span: None,
                extra_spans: &[],
                flags: LINE_FLAG_FINAL,
            };
            printer.write_match_line(&view, &captures, &mut out);
        }
        printer.on_binary_detected(FileOffset(99));
        let mut stats = FileStats::started();
        stats.record_matched_line(1);
        printer.end_file(Some(FileOffset(99)), &stats, &mut out);
        out
    }

    #[test]
    fn a_binary_message_after_printed_lines_has_one_colon_after_the_path() {
        let config = PrinterConfig {
            with_filename: true,
            ..PrinterConfig::default()
        };
        let out = print_then_binary(&config, &[1, 2]);
        let text = String::from_utf8_lossy(&out);
        assert!(text.starts_with("dir/f.txt:foo\ndir/f.txt:foo\n"), "{text}");
        assert!(text.contains("dir/f.txt: binary file matches"), "{text}");
        assert!(!text.contains("::"), "{text}");
        let numbered = PrinterConfig {
            line_number: true,
            ..config
        };
        let text = String::from_utf8_lossy(&print_then_binary(&numbered, &[1, 2])).into_owned();
        assert!(
            text.starts_with("dir/f.txt:1:foo\ndir/f.txt:2:foo\n"),
            "{text}"
        );
        assert!(text.contains("dir/f.txt: binary file matches"), "{text}");
    }

    #[test]
    fn printing_never_grows_a_buffer_once_the_printer_exists() {
        let config = PrinterConfig {
            with_filename: true,
            line_number: true,
            column: true,
            color_choice: ColorChoice::Always,
            replacement: Some(ReplacementTemplate::parse(b"<$0>")),
            ..PrinterConfig::default()
        };
        let mut printer = StandardPrinter::new(&config, &ContextConfig::default());
        let mut out = Vec::with_capacity(1 << 20);
        let (out_ptr, out_capacity) = (out.as_ptr(), out.capacity());
        let before = footprint(&printer);
        let span = |start, end| MatchSpan::new(ByteOffset(start), ByteOffset(end));
        let spans = [span(4, 7), span(8, 11)];
        let mut captures = CaptureSlots::new(1);
        for span in spans {
            captures.push_match_slots(&[Some(span)]);
        }
        let target = SearchTarget::explicit(Path::new("dir/file.txt"));
        for _ in 0..3 {
            printer.begin_file(&target, &mut out);
            for number in 1..=500_u64 {
                let view = MatchLineView {
                    line: b"baz foo foo\n",
                    line_number: NonZeroU64::new(number),
                    absolute_offset_bytes: FileOffset(number * 12),
                    first_span: Some(spans[0]),
                    extra_spans: &spans[1..],
                    flags: LINE_FLAG_FINAL,
                };
                printer.write_match_line(&view, &captures, &mut out);
            }
            printer.end_file(None, &FileStats::started(), &mut out);
            out.clear();
        }
        assert_eq!(
            footprint(&printer),
            before,
            "no printer buffer moved or grew"
        );
        assert_eq!((out.as_ptr(), out.capacity()), (out_ptr, out_capacity));
    }

    fn whole_line(line: &'static [u8], number: u64) -> MatchLineView<'static> {
        MatchLineView {
            line,
            line_number: NonZeroU64::new(number),
            absolute_offset_bytes: FileOffset(number * 4),
            first_span: None,
            extra_spans: &[],
            flags: LINE_FLAG_FINAL,
        }
    }

    /// A printer that has taken its file separator away, as the output does, and began a file.
    fn begun(config: &PrinterConfig, path: &str) -> StandardPrinter {
        let mut printer = StandardPrinter::new(config, &ContextConfig::default());
        printer.take_file_separator();
        let target = SearchTarget::explicit(Path::new(path));
        printer.begin_file(&target, &mut Vec::new());
        printer
    }

    #[test]
    fn the_chunk_prefix_is_what_a_plain_line_starts_with() {
        let bare = PrinterConfig::default();
        assert_eq!(
            begun(&bare, "dir/f.txt").plain_chunk_prefix(),
            Some(&b""[..])
        );
        let named = PrinterConfig {
            with_filename: true,
            ..PrinterConfig::default()
        };
        assert_eq!(
            begun(&named, "dir/f.txt").plain_chunk_prefix(),
            Some(&b"dir/f.txt:"[..])
        );
        let separated = PrinterConfig {
            with_filename: true,
            field_match_separator: b"=>".to_vec(),
            path_separator: Some(b'\\'),
            ..PrinterConfig::default()
        };
        assert_eq!(
            begun(&separated, "dir/f.txt").plain_chunk_prefix(),
            Some(&b"dir\\f.txt=>"[..])
        );
    }

    #[test]
    fn a_decorated_line_has_no_chunk_prefix() {
        let base = PrinterConfig {
            with_filename: true,
            ..PrinterConfig::default()
        };
        let variants = [
            PrinterConfig {
                line_number: true,
                ..base.clone()
            },
            PrinterConfig {
                heading: true,
                ..base.clone()
            },
            PrinterConfig {
                column: true,
                ..base.clone()
            },
            PrinterConfig {
                byte_offset: true,
                ..base.clone()
            },
            PrinterConfig {
                only_matching: true,
                ..base.clone()
            },
            PrinterConfig {
                trim_ascii: true,
                ..base.clone()
            },
            PrinterConfig {
                max_columns: Some(10),
                ..base.clone()
            },
            PrinterConfig {
                stats: true,
                ..base.clone()
            },
            PrinterConfig {
                null_path_separator: true,
                ..base.clone()
            },
            PrinterConfig {
                color_choice: ColorChoice::Always,
                ..base.clone()
            },
            PrinterConfig {
                replacement: Some(ReplacementTemplate::parse(b"<$0>")),
                ..base.clone()
            },
            PrinterConfig {
                vimgrep: true,
                ..base
            },
        ];
        for (index, config) in variants.iter().enumerate() {
            assert_eq!(begun(config, "f").plain_chunk_prefix(), None, "{index}");
        }
    }

    #[test]
    fn a_block_output_or_a_separator_has_no_chunk_prefix() {
        let config = PrinterConfig {
            context_separator: Some(b"--".to_vec()),
            ..PrinterConfig::default()
        };
        let context = ContextConfig {
            before: 1,
            ..ContextConfig::default()
        };
        let mut printer = StandardPrinter::new(&config, &context);
        printer.begin_file(&SearchTarget::explicit(Path::new("f")), &mut Vec::new());
        assert_eq!(printer.plain_chunk_prefix(), None, "writes the separator");
        let mut printer = begun(&PrinterConfig::default(), "f");
        printer.set_block_output(true);
        assert_eq!(printer.plain_chunk_prefix(), None, "block output");
    }

    /// What a printer writes for these lines of one file, with or without the prefix call.
    fn printed(config: &PrinterConfig, ask_first: bool, direct_bytes: Option<&[u8]>) -> Vec<u8> {
        let mut printer = begun(config, "dir/f.txt");
        let mut out = Vec::new();
        if ask_first {
            assert!(printer.plain_chunk_prefix().is_some());
        }
        if let Some(bytes) = direct_bytes {
            out.extend_from_slice(bytes);
            printer.account_direct_bytes(bytes.len() as u64);
        } else {
            let captures = CaptureSlots::new(1);
            for (index, line) in [&b"foo\n"[..], b"bar", b"baz\r\n"].iter().enumerate() {
                let view = MatchLineView {
                    line,
                    ..whole_line(b"", index as u64 + 1)
                };
                printer.write_match_line(&view, &captures, &mut out);
            }
        }
        printer.end_file(None, &FileStats::started(), &mut out);
        assert_eq!(
            printer.bytes_printed(),
            out.len() as u64,
            "the printer counts what was written for it"
        );
        out
    }

    #[test]
    fn asking_for_the_prefix_leaves_the_printer_as_it_was() {
        let config = PrinterConfig {
            with_filename: true,
            ..PrinterConfig::default()
        };
        assert_eq!(printed(&config, true, None), printed(&config, false, None));
    }

    #[test]
    fn direct_bytes_count_as_the_printers_output() {
        let config = PrinterConfig {
            with_filename: true,
            ..PrinterConfig::default()
        };
        let sequential = printed(&config, false, None);
        assert_eq!(
            sequential,
            b"dir/f.txt:foo\ndir/f.txt:bar\ndir/f.txt:baz\r\n"
        );
        assert_eq!(printed(&config, true, Some(&sequential)), sequential);
    }
}
