//! Constructor helpers: one `Printer` for every output mode, and the `--files` entry printer.
//!
//! The search loop should be generic over a concrete printer and pick one once per run, so the
//! compiler builds one copy of the hot loop per printer. `Printer` is for code that does not
//! sit on a hot path and only needs "the printer this configuration asks for".

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use neog_common::{
    CaptureSlots, FileOffset, FileStats, MatchBatchView, MatchLineView, OutputMode, PrinterConfig,
    PrinterSink, SearchConfig, SearchStats, SearchTarget,
};

use crate::json::JsonPrinter;
use crate::path::{PathState, write_link_close};
use crate::settings::Settings;
use crate::standard::StandardPrinter;
use crate::summary::SummaryPrinter;

/// The printer that `PrinterConfig::output_mode` selects.
#[derive(Debug)]
pub enum Printer {
    /// `path:line:text` output.
    Standard(Box<StandardPrinter>),
    /// `-c`, `-l`, and friends.
    Summary(Box<SummaryPrinter>),
    /// `--json`.
    Json(Box<JsonPrinter>),
}

impl Printer {
    /// Builds the printer for `printer`, with the context settings of `search`.
    pub fn new(printer: &PrinterConfig, search: &SearchConfig) -> Self {
        let built = match printer.output_mode {
            OutputMode::Standard => {
                Self::Standard(Box::new(StandardPrinter::new(printer, &search.context)))
            }
            OutputMode::Summary(kind) => {
                Self::Summary(Box::new(SummaryPrinter::new(printer, kind)))
            }
            OutputMode::Json => Self::Json(Box::new(JsonPrinter::new(printer))),
        };
        assert!(
            matches!(
                (&built, printer.output_mode),
                (Self::Standard(_), OutputMode::Standard)
                    | (Self::Summary(_), OutputMode::Summary(_))
                    | (Self::Json(_), OutputMode::Json)
            ),
            "the variant follows the output mode"
        );
        built
    }

    /// A printer for another worker. It shares the settings of this one and starts with no
    /// file state, and it inherits a separator taken and a block output set.
    #[must_use]
    pub fn fork(&self) -> Self {
        match self {
            Self::Standard(printer) => Self::Standard(Box::new(printer.fork())),
            Self::Summary(printer) => Self::Summary(Box::new(printer.fork())),
            Self::Json(printer) => Self::Json(Box::new(printer.fork())),
        }
    }

    /// Hands the separator between files to the caller, so that several printers can share one
    /// output. Only the standard printer has one; the others return `None`.
    pub fn take_file_separator(&mut self) -> Option<Vec<u8>> {
        match self {
            Self::Standard(printer) => printer.take_file_separator(),
            Self::Summary(_) | Self::Json(_) => None,
        }
    }

    /// Bytes written over all files so far, without colour and hyperlink escapes. The summary
    /// printer reports none, as `rg` does.
    pub fn bytes_printed(&self) -> u64 {
        match self {
            Self::Standard(printer) => printer.bytes_printed(),
            Self::Summary(_) => 0,
            Self::Json(printer) => printer.bytes_printed(),
        }
    }

    /// Prints every matching block line by line, which `rg` does under `-U` when the pattern
    /// can match a line terminator or holds an anchor. Only the standard printer cares.
    pub fn set_block_output(&mut self, on: bool) {
        if let Self::Standard(printer) = self {
            printer.set_block_output(on);
        }
    }

    /// Sets the instant that "seconds total" and `elapsed_total` count from.
    pub fn set_run_start(&mut self, started: Instant) {
        match self {
            Self::Standard(printer) => printer.set_run_start(started),
            Self::Summary(printer) => printer.set_run_start(started),
            Self::Json(printer) => printer.set_run_start(started),
        }
    }
}

impl PrinterSink for Printer {
    fn begin_file(&mut self, target: &SearchTarget<'_>, out: &mut Vec<u8>) {
        match self {
            Self::Standard(printer) => printer.begin_file(target, out),
            Self::Summary(printer) => printer.begin_file(target, out),
            Self::Json(printer) => printer.begin_file(target, out),
        }
    }

    fn write_match_line(
        &mut self,
        view: &MatchLineView<'_>,
        captures: &CaptureSlots,
        out: &mut Vec<u8>,
    ) {
        match self {
            Self::Standard(printer) => printer.write_match_line(view, captures, out),
            Self::Summary(printer) => printer.write_match_line(view, captures, out),
            Self::Json(printer) => printer.write_match_line(view, captures, out),
        }
    }

    fn write_batch(&mut self, batch: &MatchBatchView<'_>, out: &mut Vec<u8>) {
        match self {
            Self::Standard(printer) => printer.write_batch(batch, out),
            Self::Summary(printer) => printer.write_batch(batch, out),
            Self::Json(printer) => printer.write_batch(batch, out),
        }
    }

    fn on_binary_detected(&mut self, offset: FileOffset) {
        match self {
            Self::Standard(printer) => printer.on_binary_detected(offset),
            Self::Summary(printer) => printer.on_binary_detected(offset),
            Self::Json(printer) => printer.on_binary_detected(offset),
        }
    }

    fn plain_chunk_prefix(&mut self) -> Option<&[u8]> {
        match self {
            Self::Standard(printer) => printer.plain_chunk_prefix(),
            Self::Summary(_) | Self::Json(_) => None,
        }
    }

    fn account_direct_bytes(&mut self, bytes: u64) {
        if let Self::Standard(printer) = self {
            printer.account_direct_bytes(bytes);
        }
    }

    fn needs_match_spans(&self) -> bool {
        match self {
            Self::Standard(printer) => printer.needs_match_spans(),
            Self::Summary(_) | Self::Json(_) => true,
        }
    }

    fn joins_adjacent_blocks(&self) -> bool {
        match self {
            Self::Standard(printer) => printer.joins_adjacent_blocks(),
            Self::Summary(_) | Self::Json(_) => false,
        }
    }

    fn counts_empty_match_at_end(&self) -> bool {
        matches!(self, Self::Summary(_))
    }

    fn quit_after_first_match(&self) -> bool {
        match self {
            Self::Summary(printer) => printer.quit_after_first_match(),
            Self::Standard(_) | Self::Json(_) => false,
        }
    }

    fn stop_after_binary_match(&self) -> bool {
        match self {
            Self::Standard(printer) => printer.stop_after_binary_match(),
            Self::Summary(printer) => printer.stop_after_binary_match(),
            Self::Json(printer) => printer.stop_after_binary_match(),
        }
    }

    fn end_file(
        &mut self,
        binary_offset: Option<FileOffset>,
        stats: &FileStats,
        out: &mut Vec<u8>,
    ) {
        match self {
            Self::Standard(printer) => printer.end_file(binary_offset, stats, out),
            Self::Summary(printer) => printer.end_file(binary_offset, stats, out),
            Self::Json(printer) => printer.end_file(binary_offset, stats, out),
        }
    }

    fn finish(&mut self, total: &SearchStats, out: &mut Vec<u8>) {
        match self {
            Self::Standard(printer) => printer.finish(total, out),
            Self::Summary(printer) => printer.finish(total, out),
            Self::Json(printer) => printer.finish(total, out),
        }
    }
}

/// Prints one path per line for `--files`, with the path colour and hyperlink.
#[derive(Debug)]
pub struct FilesPrinter {
    cfg: Arc<Settings>,
    path: PathState,
}

impl FilesPrinter {
    /// A printer for `config`. Only colour, hyperlinks, `--path-separator`, and `-0` matter.
    pub fn new(config: &PrinterConfig) -> Self {
        Self {
            cfg: Arc::new(Settings::new(
                config,
                &neog_common::ContextConfig::default(),
            )),
            path: PathState::new(),
        }
    }

    /// Appends `path` and its terminator, which is NUL under `-0` and a newline otherwise.
    pub fn write_entry(&mut self, path: &Path, out: &mut Vec<u8>) {
        assert!(!path.as_os_str().is_empty(), "a listed path is never empty");
        let before = out.len();
        let target = SearchTarget::walked(path, None);
        self.path.begin(&target, self.cfg.path_separator, true);
        let style = self.cfg.color.then_some(&self.cfg.palette.path);
        self.path.format_display(style);
        let linked = self.cfg.link.is_some() && self.path.ensure_link_path();
        if let (true, Some(config)) = (linked, &self.cfg.link) {
            self.path.write_link_open(config, (None, None), out);
        }
        out.extend_from_slice(self.path.formatted());
        if linked {
            write_link_close(out);
        }
        out.push(self.cfg.path_terminator.unwrap_or(b'\n'));
        assert!(
            out.len() > before + 1,
            "an entry has a path and a terminator"
        );
        assert!(out.ends_with(b"\n") || self.cfg.path_terminator.is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neog_common::{ColorChoice, SummaryKind};

    #[test]
    fn the_output_mode_picks_the_printer() {
        let search = SearchConfig::default();
        let mut config = PrinterConfig::default();
        assert!(matches!(
            Printer::new(&config, &search),
            Printer::Standard(_)
        ));
        config.output_mode = OutputMode::Json;
        assert!(matches!(Printer::new(&config, &search), Printer::Json(_)));
        config.output_mode = OutputMode::Summary(SummaryKind::Count);
        let printer = Printer::new(&config, &search);
        assert!(matches!(printer, Printer::Summary(_)));
        assert!(!printer.stop_after_binary_match());
    }

    #[test]
    fn a_fork_inherits_the_taken_separator_and_prints_like_its_source() {
        let search = SearchConfig {
            context: neog_common::ContextConfig {
                before: 0,
                after: 1,
            },
            ..SearchConfig::default()
        };
        let source = Printer::new(&PrinterConfig::default(), &search);
        let mut before = source.fork();
        assert_eq!(before.take_file_separator(), Some(b"--\n".to_vec()));
        let mut taken = Printer::new(&PrinterConfig::default(), &search);
        taken.take_file_separator();
        assert_eq!(taken.fork().take_file_separator(), None);
        assert_eq!(source.fork().take_file_separator(), Some(b"--\n".to_vec()));
    }

    #[test]
    fn the_file_separator_moves_to_the_caller() {
        let search = SearchConfig {
            context: neog_common::ContextConfig {
                before: 1,
                after: 1,
            },
            ..SearchConfig::default()
        };
        let mut printer = Printer::new(&PrinterConfig::default(), &search);
        assert_eq!(printer.take_file_separator(), Some(b"--\n".to_vec()));
        assert_eq!(
            printer.take_file_separator(),
            None,
            "it is handed over once"
        );
        let heading = PrinterConfig {
            heading: true,
            ..PrinterConfig::default()
        };
        let mut headed = Printer::new(&heading, &SearchConfig::default());
        assert_eq!(headed.take_file_separator(), Some(b"\n".to_vec()));
        let json = PrinterConfig {
            output_mode: OutputMode::Json,
            ..PrinterConfig::default()
        };
        assert_eq!(Printer::new(&json, &search).take_file_separator(), None);
    }

    #[test]
    fn the_enum_delegates_to_the_printer() {
        let search = SearchConfig::default();
        let config = PrinterConfig::default();
        let mut printer = Printer::new(&config, &search);
        assert!(printer.stop_after_binary_match());
        let mut out = Vec::new();
        printer.begin_file(&SearchTarget::stdin(), &mut out);
        printer.end_file(None, &FileStats::started(), &mut out);
        printer.finish(&SearchStats::default(), &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn files_entries_end_with_newline_or_nul() {
        let mut out = Vec::new();
        let mut printer = FilesPrinter::new(&PrinterConfig::default());
        printer.write_entry(Path::new("dir/a.txt"), &mut out);
        assert_eq!(out, b"dir/a.txt\n");
        let config = PrinterConfig {
            null_path_separator: true,
            path_separator: Some(b'@'),
            ..PrinterConfig::default()
        };
        out.clear();
        FilesPrinter::new(&config).write_entry(Path::new("dir/a.txt"), &mut out);
        assert_eq!(out, b"dir@a.txt\0");
    }

    #[test]
    fn files_entries_are_coloured() {
        let config = PrinterConfig {
            color_choice: ColorChoice::Always,
            ..PrinterConfig::default()
        };
        let mut out = Vec::new();
        FilesPrinter::new(&config).write_entry(Path::new("a.txt"), &mut out);
        assert_eq!(out, b"\x1b[0m\x1b[35ma.txt\x1b[0m\n");
    }
}
