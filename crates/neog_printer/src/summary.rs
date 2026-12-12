//! The summary printer: `-c`, `--count-matches`, `-l`, `--files-without-match`, and `-q`.
//!
//! It never sees a line. It reads the counters the searcher keeps and writes one entry per
//! file in `end_file`.

use std::sync::Arc;
use std::time::Instant;

use neog_common::{
    BinaryMode, CaptureSlots, ContextConfig, FileOffset, FileStats, MatchBatchView, MatchLineView,
    OutputMode, PrinterConfig, PrinterSink, SearchStats, SearchTarget, SummaryKind,
};

use crate::path::{PathState, write_link_close};
use crate::report::{push_u64, write_stats_text};
use crate::settings::Settings;

/// The summary printer.
#[derive(Debug)]
pub struct SummaryPrinter {
    cfg: Arc<Settings>,
    kind: SummaryKind,
    path: PathState,
    mode: BinaryMode,
    link_ok: Option<bool>,
    started: Instant,
}

impl SummaryPrinter {
    /// A printer for `kind`.
    pub fn new(config: &PrinterConfig, kind: SummaryKind) -> Self {
        assert!(
            config.output_mode != OutputMode::Json,
            "JSON output is not a summary"
        );
        assert!(!matches!(kind, SummaryKind::Quiet) || config.output_mode != OutputMode::Json);
        Self::with_settings(
            Arc::new(Settings::new(config, &ContextConfig::default())),
            kind,
        )
    }

    /// A printer for another worker. It shares the settings of this one.
    #[must_use]
    pub fn fork(&self) -> Self {
        let mut forked = Self::with_settings(Arc::clone(&self.cfg), self.kind);
        forked.started = self.started;
        forked
    }

    fn with_settings(cfg: Arc<Settings>, kind: SummaryKind) -> Self {
        Self {
            mode: cfg.binary_mode,
            cfg,
            kind,
            path: PathState::new(),
            link_ok: None,
            started: Instant::now(),
        }
    }

    /// Sets the instant that `--stats` measures "seconds total" from.
    pub fn set_run_start(&mut self, started: Instant) {
        self.started = started;
    }

    /// True for the kinds that print a path whether or not `-H` is set.
    fn requires_path(&self) -> bool {
        matches!(
            self.kind,
            SummaryKind::FilesWithMatches | SummaryKind::FilesWithoutMatch
        )
    }

    /// Formats the path and decides whether it can be a hyperlink.
    fn ensure_path_ready(&mut self) {
        assert!(
            self.cfg.link.is_none() || self.cfg.color,
            "hyperlinks need colour"
        );
        assert!(!self.path.is_present() || self.cfg.with_filename || self.requires_path());
        if !self.path.is_present() {
            return;
        }
        let style = self.cfg.color.then_some(&self.cfg.palette.path);
        self.path.format_display(style);
        if self.cfg.link.is_some() && self.link_ok.is_none() {
            self.link_ok = Some(self.path.ensure_link_path());
        }
    }

    /// Appends the path, inside a hyperlink when it can be one.
    fn write_path(&self, out: &mut Vec<u8>) {
        assert!(self.path.is_present(), "only a file with a path prints one");
        let before = out.len();
        let linked = self.link_ok == Some(true);
        if linked {
            if let Some(config) = &self.cfg.link {
                self.path.write_link_open(config, (None, None), out);
            }
        }
        out.extend_from_slice(self.path.formatted());
        if linked {
            write_link_close(out);
        }
        assert!(out.len() > before, "a path is at least one byte");
    }

    /// `path`, then its terminator or the field separator, when the file has a path.
    fn write_path_field(&self, out: &mut Vec<u8>) {
        assert!(self.cfg.path_terminator.is_some() || !self.cfg.term.bytes.is_empty());
        if !self.path.is_present() {
            return;
        }
        let before = out.len();
        self.write_path(out);
        match self.cfg.path_terminator {
            Some(byte) => out.push(byte),
            None => out.extend_from_slice(&self.cfg.field_match),
        }
        assert!(out.len() > before, "a path field writes the path");
    }

    /// `path`, then its terminator or the line terminator.
    fn write_path_line(&self, out: &mut Vec<u8>) {
        assert!(
            self.requires_path(),
            "only -l and -L print a bare path line"
        );
        assert!(self.path.is_present(), "-l and -L always have a path");
        let before = out.len();
        self.write_path(out);
        match self.cfg.path_terminator {
            Some(byte) => out.push(byte),
            None => out.extend_from_slice(self.cfg.term.bytes),
        }
        assert!(out.len() > before, "a path line is not empty");
    }

    /// `count`, after the path field.
    fn write_count(&self, out: &mut Vec<u8>, count: u64) {
        assert!(matches!(
            self.kind,
            SummaryKind::Count | SummaryKind::CountMatches
        ));
        if count == 0 && !self.cfg.include_zero {
            return;
        }
        let before = out.len();
        self.write_path_field(out);
        push_u64(out, count);
        out.extend_from_slice(self.cfg.term.bytes);
        assert!(
            out.len() > before + 1,
            "a count line has digits and a terminator"
        );
    }
}

impl PrinterSink for SummaryPrinter {
    fn begin_file(&mut self, target: &SearchTarget<'_>, _out: &mut Vec<u8>) {
        self.mode = target.binary_mode(self.cfg.binary_mode);
        self.link_ok = None;
        let wanted = self.cfg.with_filename || self.requires_path();
        self.path.begin(target, self.cfg.path_separator, wanted);
        assert_eq!(self.path.is_present(), wanted);
        assert!(self.link_ok.is_none(), "a new file has not been linked");
    }

    fn write_match_line(
        &mut self,
        _view: &MatchLineView<'_>,
        _captures: &CaptureSlots,
        _out: &mut Vec<u8>,
    ) {
    }

    fn write_batch(&mut self, _batch: &MatchBatchView<'_>, _out: &mut Vec<u8>) {}

    fn on_binary_detected(&mut self, _offset: FileOffset) {}

    fn quit_after_first_match(&self) -> bool {
        // `--stats` makes `rg` read on, to count what it searched.
        let existence = matches!(
            self.kind,
            SummaryKind::Quiet | SummaryKind::FilesWithMatches | SummaryKind::FilesWithoutMatch
        );
        existence && !self.cfg.stats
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
        assert!(
            stats.matches == 0 || stats.searches > 0,
            "a match needs a search"
        );
        // A file that quit at a NUL prints nothing, even with a match before the NUL.
        if binary_offset.is_some() && self.mode == BinaryMode::Quit {
            return;
        }
        let matched = stats.matched_lines > 0 || stats.searches_with_match > 0;
        self.ensure_path_ready();
        match self.kind {
            SummaryKind::Count => self.write_count(out, stats.counted_lines()),
            SummaryKind::CountMatches => self.write_count(out, stats.matches),
            SummaryKind::FilesWithMatches if matched => self.write_path_line(out),
            SummaryKind::FilesWithoutMatch if !matched => self.write_path_line(out),
            SummaryKind::FilesWithMatches | SummaryKind::FilesWithoutMatch | SummaryKind::Quiet => {
            }
        }
    }

    fn finish(&mut self, total: &SearchStats, out: &mut Vec<u8>) {
        if self.cfg.stats {
            // `rg` counts the bytes printed before it writes the count, so the figure is 0.
            write_stats_text(out, total, 0, self.started.elapsed());
            assert!(!out.is_empty(), "the stats block is never empty");
        }
    }
}
