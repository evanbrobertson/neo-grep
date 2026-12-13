//! The two traits that connect the search loop to the printer and to stdout.
//!
//! Both are used through generics, never `dyn`, so the compiler monomorphizes the hot loop.
//! Every method takes at most 5 arguments, `self` included.

use std::path::{Path, PathBuf};

use crate::arena::CaptureSlots;
use crate::config::SearchTarget;
use crate::stats::{FileStats, SearchStats};
use crate::types::{FileOffset, MatchBatchView, MatchLineView};

/// A printer that the search loop drives for each file.
///
/// All output goes into `out`, which is the worker's `IoArena::output_buffer`. The printer
/// never writes to stdout itself.
pub trait PrinterSink {
    /// A file is about to be searched. Copy the path bytes now and format them lazily.
    fn begin_file(&mut self, target: &SearchTarget<'_>, out: &mut Vec<u8>);

    /// One matching line, or one chunk of a line that holds more than 8,192 matches. Spans
    /// and `captures` are relative to `view.line`.
    fn write_match_line(
        &mut self,
        view: &MatchLineView<'_>,
        captures: &CaptureSlots,
        out: &mut Vec<u8>,
    );

    /// A batch of lines for context (`-B`, `-C`) and multiline (`-U`) searches.
    fn write_batch(&mut self, batch: &MatchBatchView<'_>, out: &mut Vec<u8>);

    /// The binary sniff found its first NUL under `BinaryMode::Convert` at `offset`. The
    /// searcher calls it before it emits any match from that window.
    fn on_binary_detected(&mut self, offset: FileOffset);

    /// False when the printer ignores the spans of a matching line and the match count, so
    /// the searcher need not look for any match after the first. A printer that prints
    /// matches, colours them, replaces them, or counts them must keep the default.
    fn needs_match_spans(&self) -> bool {
        true
    }

    /// True when the printer prints `-U` blocks that touch (one starts on the line after
    /// the other ends) as one, which is what `-r` does when a replacement eats the line
    /// terminators. The searcher then hands such blocks over as one record.
    fn joins_adjacent_blocks(&self) -> bool {
        false
    }

    /// True when a matching line counts at least one match, even when its only match is an
    /// empty one at the end of an unterminated last line. The summary printers do; the
    /// line and JSON printers drop that match.
    fn counts_empty_match_at_end(&self) -> bool {
        false
    }

    /// True when the printer needs only to know whether a file has a match (`-l`, `-q`,
    /// `--files-without-match` without `--stats`), so the searcher quits at the first one.
    fn quit_after_first_match(&self) -> bool {
        false
    }

    /// True when the searcher should stop after it records the first match after the NUL.
    fn stop_after_binary_match(&self) -> bool {
        false
    }

    /// What the printer writes in front of every matching line of the current file, when each
    /// such line is just that prefix, the line, and its terminator: no line number, column,
    /// colour, heading, replacement, or other decoration. The searcher then formats the lines
    /// itself on its worker threads and tells the printer the byte count with
    /// `account_direct_bytes`, instead of calling `write_match_line` for each. `None`, the
    /// default, keeps the calls. Call it after `begin_file`. It may format the path, but it
    /// leaves the file as the printer found it, so a search that falls back to
    /// `write_match_line` afterwards prints the same bytes.
    fn plain_chunk_prefix(&mut self) -> Option<&[u8]> {
        None
    }

    /// The searcher wrote `bytes` of matching lines for the current file itself, in the shape
    /// `plain_chunk_prefix` gave. Count them as the printer's own output.
    fn account_direct_bytes(&mut self, bytes: u64) {
        let _ = bytes;
    }

    /// The file is done. `binary_offset` is the NUL offset when the file was binary.
    fn end_file(&mut self, binary_offset: Option<FileOffset>, stats: &FileStats, out: &mut Vec<u8>);

    /// The whole run is done.
    fn finish(&mut self, total: &SearchStats, out: &mut Vec<u8>);
}

/// Where a worker's output goes once it fills `IoArena::output_buffer`.
///
/// When several threads run, a file's output never interleaves with another file's. An
/// implementation takes the stdout lock on the first `flush_chunk` and releases it in
/// `finish_file`, or keeps the output of the file in memory and writes it under the lock in
/// `finish_file`.
pub trait OutputSink {
    /// Writes `out` and clears it. The searcher calls it when `out` is at least 75% full,
    /// including between continuation chunks of one line. A `BrokenPipe` error means stop
    /// cleanly and exit 0.
    fn flush_chunk(&mut self, out: &mut Vec<u8>) -> std::io::Result<()>;

    /// Writes what remains of `out` for this file and releases any lock taken.
    fn finish_file(&mut self, out: &mut Vec<u8>) -> std::io::Result<()>;

    /// Writes output that an earlier `finish_file` kept back, so the worker's last files are
    /// not lost. The worker calls it once, when it has no more files. A sink that writes
    /// every file at once has nothing pending.
    fn flush_pending(&mut self) -> std::io::Result<()> {
        Ok(())
    }

    /// Names the file whose output follows (`None` for standard input), so a sink that keeps
    /// output back can say which file a failed write belonged to. The worker calls it before
    /// it searches a file.
    fn begin_file(&mut self, _path: Option<&Path>) {}

    /// The first file of a batch whose write failed, once, after the failing call returned its
    /// error. `None` when the failure belongs to the file in progress.
    fn take_failed_file(&mut self) -> Option<PathBuf> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Recorder {
        events: Vec<&'static str>,
        written: Vec<u8>,
    }

    impl PrinterSink for Recorder {
        fn begin_file(&mut self, _target: &SearchTarget<'_>, _out: &mut Vec<u8>) {
            self.events.push("begin");
        }

        fn write_match_line(
            &mut self,
            view: &MatchLineView<'_>,
            _captures: &CaptureSlots,
            out: &mut Vec<u8>,
        ) {
            self.events.push("line");
            out.extend_from_slice(view.line);
        }

        fn write_batch(&mut self, _batch: &MatchBatchView<'_>, _out: &mut Vec<u8>) {
            self.events.push("batch");
        }

        fn on_binary_detected(&mut self, _offset: FileOffset) {
            self.events.push("binary");
        }

        fn end_file(
            &mut self,
            _offset: Option<FileOffset>,
            _stats: &FileStats,
            _out: &mut Vec<u8>,
        ) {
            self.events.push("end");
        }

        fn finish(&mut self, _total: &SearchStats, _out: &mut Vec<u8>) {
            self.events.push("finish");
        }
    }

    impl OutputSink for Recorder {
        fn flush_chunk(&mut self, out: &mut Vec<u8>) -> std::io::Result<()> {
            self.written.append(out);
            Ok(())
        }

        fn finish_file(&mut self, out: &mut Vec<u8>) -> std::io::Result<()> {
            self.flush_chunk(out)
        }
    }

    fn drive<P: PrinterSink, S: OutputSink>(printer: &mut P, sink: &mut S) {
        let mut out = Vec::new();
        let captures = CaptureSlots::default();
        let target = SearchTarget::stdin();
        printer.begin_file(&target, &mut out);
        let view = MatchLineView {
            line: b"hit\n",
            line_number: None,
            absolute_offset_bytes: FileOffset(0),
            first_span: None,
            extra_spans: &[],
            flags: 0,
        };
        printer.write_match_line(&view, &captures, &mut out);
        printer.on_binary_detected(FileOffset(4));
        printer.end_file(Some(FileOffset(4)), &FileStats::started(), &mut out);
        sink.finish_file(&mut out).unwrap();
        printer.finish(&SearchStats::default(), &mut out);
    }

    #[test]
    fn traits_drive_through_static_dispatch() {
        let mut printer = Recorder::default();
        let mut sink = Recorder::default();
        drive(&mut printer, &mut sink);
        assert_eq!(printer.events, ["begin", "line", "binary", "end", "finish"]);
        assert_eq!(sink.written, b"hit\n");
        assert!(!printer.stop_after_binary_match());
    }
}
