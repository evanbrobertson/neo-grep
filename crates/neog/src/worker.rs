//! One search worker: the buffers, printer, and sink of a thread, and the code that turns one
//! walked target into output, statistics, and diagnostics.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use neog_common::{
    CachePadded, Diagnostic, ErrorSink, FileStats, OutputSink, SearchConfig, SearchStats,
    SearchTarget, Severity, WalkControl,
};
use neog_printer::Printer;
use neog_search::{ReaderInput, SearchError, SearchRunner, WorkerContext};
#[cfg(all(target_os = "linux", feature = "io-uring"))]
use neog_walk::Prefetched;

use crate::external::{ChildReader, External, Route, Unpacked};
use crate::observed::Observed;
use crate::sink::{Output, lock};

/// The run-wide state that every worker reads or updates.
pub struct Shared<'a> {
    pub runner: SearchRunner<'a>,
    pub search: &'a SearchConfig,
    pub printer_config: &'a neog_common::PrinterConfig,
    /// The printer every worker forks, so that they share one set of resolved settings.
    pub printer: Printer,
    pub errors: &'a ErrorSink,
    pub external: External,
    pub output: Output,
    pub totals: Mutex<SearchStats>,
    /// Set when the run should end: `-q` found its answer, or stdout closed.
    pub stop: CachePadded<AtomicBool>,
    pub broken_pipe: CachePadded<AtomicBool>,
    pub matched: CachePadded<AtomicBool>,
    pub quiet: bool,
    /// `--files-without-match`: a file without a match is the success.
    pub files_without_match: bool,
    /// More than one worker searches.
    pub parallel: bool,
}

impl Shared<'_> {
    /// True when the file counts toward the exit status.
    fn counts(&self, stats: &FileStats) -> bool {
        stats.has_match() != self.files_without_match
    }

    /// True when `-U` prints blocks line by line: `rg` does so unless the pattern can neither
    /// match a line terminator nor holds an anchor, which lets it take the line path.
    fn blocks(&self) -> bool {
        let props = self.runner.engine().props();
        self.search.multiline
            && (props.can_match_line_term || props.has_line_anchors || props.has_text_anchors)
    }

    /// Notes that a file was searched. `discarded` is the printer's word that a count it
    /// printed does not count.
    fn note_match(&self, stats: &FileStats, discarded: bool) -> WalkControl {
        if !self.counts(stats) || discarded {
            return WalkControl::Continue;
        }
        self.matched.store(true, Ordering::Relaxed);
        if self.quiet && !self.printer_config.stats {
            self.stop.store(true, Ordering::Relaxed);
            return WalkControl::Quit;
        }
        WalkControl::Continue
    }

    /// Reports a failed search and decides whether the run goes on.
    fn fail(&self, error: &SearchError, path: Option<&Path>) -> WalkControl {
        let severity = match error {
            SearchError::BrokenPipe => {
                self.stop_for_broken_pipe();
                return WalkControl::Quit;
            }
            SearchError::Open(_) | SearchError::Read(_) | SearchError::LineTooLong => {
                Severity::NonFatal
            }
            SearchError::Write(_) | SearchError::UnknownEncoding(_) => Severity::Fatal,
        };
        let message = error.to_string();
        let diagnostic = match path {
            Some(path) => Diagnostic::with_path(severity, path, message),
            None => Diagnostic::new(severity, message),
        };
        self.errors.report(&diagnostic);
        if severity == Severity::Fatal {
            self.stop.store(true, Ordering::Relaxed);
            return WalkControl::Quit;
        }
        WalkControl::Continue
    }

    /// Settles a search that a worker ran apart from the run, once every earlier file is settled.
    /// `carry` holds the bytes that files which failed printed, which `rg` counts with the next
    /// file that succeeds.
    pub fn settle_ordered(
        &self,
        searched: Searched,
        path: Option<&Path>,
        carry: &mut u64,
    ) -> WalkControl {
        match searched.result {
            Ok(stats) => {
                let mut file = stats;
                let printed = carry.saturating_add(searched.printed);
                file.bytes_printed = file.bytes_printed.saturating_add(printed);
                *carry = 0;
                lock(&self.totals).add_file(&file);
                self.note_match(&stats, searched.discarded)
            }
            Err(error) => {
                *carry = carry.saturating_add(searched.printed);
                self.fail(&error, path)
            }
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub fn is_broken_pipe(&self) -> bool {
        self.broken_pipe.load(Ordering::Relaxed)
    }

    /// Stops the run because stdout closed. `rg` buffers a whole file when it runs several
    /// workers and prints it after the search, so a file whose output cannot be written still
    /// counts as a match; a single worker prints while it searches, and the file does not.
    fn stop_for_broken_pipe(&self) {
        self.broken_pipe.store(true, Ordering::Relaxed);
        self.stop.store(true, Ordering::Relaxed);
        if self.parallel && !self.files_without_match {
            self.matched.store(true, Ordering::Relaxed);
        }
    }
}

/// One finished search that has not been settled: what the run learns from a file.
pub struct Searched {
    pub result: Result<FileStats, SearchError>,
    /// What the printer wrote for this file.
    pub printed: u64,
    /// The printer wrote a count that does not count, so the file is no match.
    pub discarded: bool,
}

/// A worker's private state. Dropping it adds its statistics to the run totals.
pub struct Worker<'a, 'b, O: OutputSink> {
    shared: &'b Shared<'a>,
    context: CachePadded<WorkerContext>,
    printer: Observed,
    sink: O,
    stats: SearchStats,
    /// What the printer had written when the last file was recorded.
    printed: u64,
}

impl<'a, 'b, O: OutputSink> Worker<'a, 'b, O> {
    pub fn new(shared: &'b Shared<'a>, sink: O) -> Self {
        let context = WorkerContext::new(shared.search, shared.runner.engine());
        let mut printer = shared.printer.fork();
        printer.set_block_output(shared.blocks());
        let printer = Observed::new(printer, shared.printer_config);
        Self {
            shared,
            context,
            printer,
            sink,
            stats: SearchStats::default(),
            printed: 0,
        }
    }

    /// Searches one target. Returns `Quit` when the run is over.
    pub fn visit(&mut self, target: SearchTarget<'_>) -> WalkControl {
        if self.shared.is_stopped() {
            return WalkControl::Quit;
        }
        let path = target.path;
        let result = self.search(target);
        let control = self.settle(result, path);
        assert!(control == WalkControl::Continue || self.shared.is_stopped());
        control
    }

    /// Searches one target that the walk may already have read, whole or in part. The walk reads
    /// ahead only when no `--pre` or `-z` route applies, so the bytes are the file as it is on
    /// disk.
    #[cfg(all(target_os = "linux", feature = "io-uring"))]
    pub fn visit_prefetched(
        &mut self,
        target: SearchTarget<'_>,
        read: Option<Prefetched<'_>>,
    ) -> WalkControl {
        let Some(read) = read else {
            return self.visit(target);
        };
        if self.shared.is_stopped() {
            return WalkControl::Quit;
        }
        assert!(!self.shared.external.is_active() && !target.is_stdin);
        let path = target.path;
        let shared = self.shared;
        let outputs = (&mut self.printer, &mut self.sink);
        let result = match read {
            Prefetched::Whole(mut bytes) => {
                let mut input = ReaderInput {
                    target: &target,
                    reader: &mut bytes,
                };
                self.context
                    .search_reader(&shared.runner, &mut input, outputs.0, outputs.1)
            }
            Prefetched::Head(head, file) => {
                self.context
                    .search_headed(&shared.runner, &target, (head, file), outputs)
            }
        };
        let control = self.settle(result, path);
        assert!(control == WalkControl::Continue || self.shared.is_stopped());
        control
    }

    fn search(&mut self, target: SearchTarget<'_>) -> Result<FileStats, SearchError> {
        let shared = self.shared;
        let route = shared.external.route(&target);
        let (runner, printer, sink) = (&shared.runner, &mut self.printer, &mut self.sink);
        let program = shared.external.pre_command();
        let (path, reader) = match (route, target.path, program) {
            (Route::Pre, Some(path), Some(program)) => (
                path,
                Unpacked::Child(ChildReader::preprocess(program, path).map_err(SearchError::Open)?),
            ),
            (Route::Zip(tool), Some(path), _) => match Unpacked::open(tool, path) {
                Ok(reader) => (path, reader),
                Err(_) => return self.context.search_target(runner, target, printer, sink),
            },
            _ => return self.context.search_target(runner, target, printer, sink),
        };
        assert!(!path.as_os_str().is_empty());
        let mut reader = reader;
        let mut input = ReaderInput {
            target: &target,
            reader: &mut reader,
        };
        self.context
            .search_reader(runner, &mut input, printer, sink)
    }

    fn settle(
        &mut self,
        result: Result<FileStats, SearchError>,
        path: Option<&Path>,
    ) -> WalkControl {
        match result {
            Ok(stats) => self.record(&stats),
            Err(error) => self.fail(&error, path),
        }
    }

    fn record(&mut self, stats: &FileStats) -> WalkControl {
        // The printers count the bytes they write, so `--stats` agrees with `rg` about what
        // colour escapes and the binary-match message add.
        let printed = self.printer.bytes_printed();
        assert!(printed >= self.printed, "a printer's count only grows");
        let mut file = *stats;
        file.bytes_printed = file.bytes_printed.saturating_add(printed - self.printed);
        self.printed = printed;
        self.stats.add_file(&file);
        self.shared
            .note_match(stats, self.printer.count_discarded())
    }

    fn fail(&mut self, error: &SearchError, path: Option<&Path>) -> WalkControl {
        self.shared.fail(error, path)
    }

    /// Searches one target and returns what happened without settling it. The caller settles
    /// results in the order of its choosing, with [`Shared::settle_ordered`].
    pub fn search_apart(&mut self, target: SearchTarget<'_>) -> Searched {
        let result = self.search(target);
        let total = self.printer.bytes_printed();
        assert!(total >= self.printed, "a printer's count only grows");
        let printed = total - self.printed;
        self.printed = total;
        Searched {
            result,
            printed,
            discarded: self.printer.count_discarded(),
        }
    }

    /// The sink, so the caller can collect what a search wrote.
    pub fn sink_mut(&mut self) -> &mut O {
        &mut self.sink
    }
}

impl<O: OutputSink> Drop for Worker<'_, '_, O> {
    fn drop(&mut self) {
        lock(&self.shared.totals).merge(&self.stats);
    }
}
