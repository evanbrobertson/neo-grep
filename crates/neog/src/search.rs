//! Search mode: compile the pattern, build the workers, walk, and report.

use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use neog_common::{
    CachePadded, Diagnostic, ErrorSink, OutputMode, OutputSink, PrinterSink, SearchStats,
    SearchTarget, Severity, SummaryKind, TypeConfig, WalkConfig,
};
use neog_flags::ParsedArgs;
use neog_ignore::TypeMatcher;
use neog_printer::Printer;
use neog_regex::compile_engine;
use neog_search::SearchRunner;

use crate::exit::{EXIT_ERROR, Outcome, exit_code};
use crate::external::External;
use crate::sink::{Output, StdoutSink, lock, open_stdout};
use crate::worker::{Shared, Worker};

/// Reports a fatal problem and returns the exit status for it.
fn fatal(errors: &ErrorSink, message: impl Into<String>) -> u8 {
    errors.report(&Diagnostic::new(Severity::Fatal, message));
    assert!(errors.has_fatal_error());
    EXIT_ERROR
}

/// `rg` treats a lone path that does not exist as a file to open, and its message names the
/// path twice. Reports it and returns true when that is the case, so the walk is skipped.
pub fn report_missing_single_root(walk: &WalkConfig, errors: &ErrorSink) -> bool {
    let [path] = walk.paths.as_slice() else {
        return false;
    };
    if !walk.in_files.is_empty() || walk.search_stdin || path.as_os_str() == "-" {
        return false;
    }
    let Err(error) = std::fs::metadata(path) else {
        return false;
    };
    if error.kind() != std::io::ErrorKind::NotFound {
        return false;
    }
    let message = format!("IO error for operation on {}: {error}", path.display());
    errors.report(&Diagnostic::with_path(Severity::NonFatal, path, message));
    true
}

/// Rejects an unknown type name or a bad `--type-add` before anything is searched, as `rg`
/// does. Building the type table costs thousands of allocations, so a command line that names
/// no type leaves that to the walk, which builds it once.
fn check_types(types: &TypeConfig) -> Result<(), String> {
    let names_types = !types.select.is_empty() || !types.negate.is_empty();
    if !names_types && types.edits.is_empty() {
        return Ok(());
    }
    TypeMatcher::new(types)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// Runs a search and returns the exit status.
pub fn run(mut parsed: ParsedArgs, errors: &ErrorSink, started: Instant) -> u8 {
    if let Err(message) = check_types(&parsed.walk.types) {
        return fatal(errors, message);
    }
    let engine = match compile_engine(&parsed.search) {
        Ok(engine) => engine,
        Err(error) => return fatal(errors, error.to_string()),
    };
    if let Some(template) = parsed.printer.replacement.as_mut() {
        template.resolve_capture_names(|name| engine.capture_name_index(name));
    }
    let parsed = parsed;
    let runner = match SearchRunner::new(&parsed.search, &engine) {
        Ok(runner) => runner,
        Err(error) => return fatal(errors, error.to_string()),
    };
    let external = match External::new(&parsed.search) {
        Ok(external) => external,
        Err(error) => return fatal(errors, error.to_string()),
    };
    let mut printer = Printer::new(&parsed.printer, &parsed.search);
    let separator = printer.take_file_separator();
    let shared = Shared {
        runner,
        search: &parsed.search,
        printer_config: &parsed.printer,
        errors,
        external,
        output: Output::new(open_stdout(), separator),
        totals: Mutex::new(SearchStats::default()),
        stop: CachePadded::new(AtomicBool::new(false)),
        broken_pipe: CachePadded::new(AtomicBool::new(false)),
        matched: CachePadded::new(AtomicBool::new(false)),
        quiet: parsed.printer.output_mode == OutputMode::Summary(SummaryKind::Quiet),
        files_without_match: parsed.files_without_match,
    };
    drive(&shared, &parsed.walk, || StdoutSink::new(&shared.output));
    report_nothing_searched(&shared, &parsed.walk);
    write_footer(&shared, started);
    let outcome = Outcome {
        matched: shared.matched.load(std::sync::atomic::Ordering::Relaxed),
        quiet: shared.quiet,
        broken_pipe: shared.is_broken_pipe(),
    };
    exit_code(outcome, errors)
}

/// Searches stdin when asked, then walks the paths.
fn drive<O: OutputSink>(shared: &Shared<'_>, walk: &WalkConfig, make_sink: impl Fn() -> O + Sync) {
    if walk.search_stdin {
        let mut worker = Worker::new(shared, make_sink());
        worker.visit(SearchTarget::stdin());
    }
    let walks = !walk.paths.is_empty() || !walk.in_files.is_empty() || !walk.search_stdin;
    if !walks || shared.is_stopped() || report_missing_single_root(walk, shared.errors) {
        return;
    }
    neog_walk::walk_parallel(
        walk,
        shared.errors,
        |_| Worker::new(shared, make_sink()),
        Worker::visit,
    );
}

/// `rg` treats a walk of the working directory that searched nothing as a mistake, since a
/// filter the user did not expect has probably removed every file.
fn report_nothing_searched(shared: &Shared<'_>, walk: &WalkConfig) {
    if !walk.strip_cwd_prefix || shared.is_broken_pipe() || lock(&shared.totals).searches > 0 {
        return;
    }
    let message = "No files were searched, which means ripgrep probably applied a filter you \
        didn't expect.\nRunning with --debug will show why files are being skipped.";
    shared
        .errors
        .report(&Diagnostic::new(Severity::NonFatal, message));
}

/// Writes what comes after the last file: the `--stats` block or the JSON summary.
fn write_footer(shared: &Shared<'_>, started: Instant) {
    if shared.is_broken_pipe() {
        return;
    }
    let total = *lock(&shared.totals);
    let mut printer = Printer::new(shared.printer_config, shared.search);
    printer.set_run_start(started);
    let mut out = Vec::new();
    printer.finish(&total, &mut out);
    if shared.output.write_footer(&mut out).is_err() {
        shared
            .broken_pipe
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
