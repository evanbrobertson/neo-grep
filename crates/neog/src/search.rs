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
use crate::sink::{Output, StdoutSink, StdoutWriter, lock, open_stdout};
use crate::sorted_par;
use crate::sorted_par::WorkerSink;
use crate::worker::{Shared, Worker};

/// Reports a fatal problem and returns the exit status for it.
fn fatal(errors: &ErrorSink, message: impl Into<String>) -> u8 {
    errors.report(&Diagnostic::new(Severity::Fatal, message));
    assert!(errors.has_fatal_error());
    EXIT_ERROR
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
pub fn run(parsed: ParsedArgs, errors: &ErrorSink, started: Instant) -> u8 {
    run_with(parsed, errors, started, open_stdout())
}

/// At most this many threads search one file, where the benchmarks stop gaining.
const FILE_THREADS_MAX: usize = 6;

/// Threads that may search the one file a run names: the count asked for, which `-j 1` or
/// `RIPGREP_THREADS=1` keeps at one. A walk of several files keeps its threads for the files.
fn file_threads(walk: &WalkConfig) -> usize {
    if sorted_par::names_one_file(walk) {
        walk.requested_threads.clamp(1, FILE_THREADS_MAX)
    } else {
        1
    }
}

/// [`run`] with the stdout to write.
pub fn run_with(
    mut parsed: ParsedArgs,
    errors: &ErrorSink,
    started: Instant,
    stdout: StdoutWriter,
) -> u8 {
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
    let mut runner = match SearchRunner::new(&parsed.search, &engine) {
        Ok(runner) => runner,
        Err(error) => return fatal(errors, error.to_string()),
    };
    runner.set_file_threads(file_threads(&parsed.walk));
    let external = match External::new(&parsed.search) {
        Ok(external) => external,
        Err(error) => return fatal(errors, error.to_string()),
    };
    let mut printer = Printer::new(&parsed.printer, &parsed.search);
    // The output writes the separator between files, since it sees every worker's files.
    let separator = printer.take_file_separator();
    let shared = Shared {
        runner,
        search: &parsed.search,
        printer_config: &parsed.printer,
        printer,
        errors,
        external,
        output: Output::new(stdout, separator),
        totals: Mutex::new(SearchStats::default()),
        stop: CachePadded::new(AtomicBool::new(false)),
        broken_pipe: CachePadded::new(AtomicBool::new(false)),
        matched: CachePadded::new(AtomicBool::new(false)),
        quiet: parsed.printer.output_mode == OutputMode::Summary(SummaryKind::Quiet),
        files_without_match: parsed.files_without_match,
        parallel: parsed.walk.threads > 1,
    };
    drive(&shared, &parsed.walk, || {
        WorkerSink::Stdout(StdoutSink::new(&shared.output))
    });
    report_nothing_searched(&shared, &parsed.walk);
    write_footer(&shared, started);
    let outcome = Outcome {
        matched: shared.matched.load(std::sync::atomic::Ordering::Relaxed),
        quiet: shared.quiet,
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
    if !walks || shared.is_stopped() {
        return;
    }
    let workers = sorted_par::workers_for(shared, walk);
    if workers > 1 {
        sorted_par::run(shared, walk, workers);
        return;
    }
    #[cfg(all(target_os = "linux", feature = "io-uring"))]
    if let Some(readahead) = ring_readahead().filter(|_| !shared.external.is_active()) {
        neog_walk::walk_parallel_prefetch(
            walk,
            shared.errors,
            readahead,
            |_| Worker::new(shared, make_sink()),
            Worker::visit_prefetched,
        );
        return;
    }
    neog_walk::walk_parallel(
        walk,
        shared.errors,
        |_| Worker::new(shared, make_sink()),
        Worker::visit,
    );
}

/// How a build with `io-uring` reads files. `NEOG_IO_URING` is `always` to use the ring wherever
/// it can, `never` to use ordinary reads, and unset to let the walk time the two and pick.
#[cfg(all(target_os = "linux", feature = "io-uring"))]
fn ring_readahead() -> Option<neog_walk::Readahead> {
    match std::env::var("NEOG_IO_URING").as_deref() {
        Ok("never") => None,
        Ok("always") => Some(neog_walk::Readahead::Always),
        _ => Some(neog_walk::Readahead::Auto),
    }
}

/// `rg` treats a walk of the working directory that searched nothing as a mistake, since a
/// filter the user did not expect has probably removed every file.
fn report_nothing_searched(shared: &Shared<'_>, walk: &WalkConfig) {
    if !walk.strip_cwd_prefix
        || shared.errors.has_fatal_error()
        || shared.is_broken_pipe()
        || lock(&shared.totals).searches > 0
    {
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn walk(paths: &[&str], requested_threads: usize) -> WalkConfig {
        WalkConfig {
            paths: paths.iter().map(PathBuf::from).collect(),
            requested_threads,
            ..WalkConfig::default()
        }
    }

    #[test]
    fn one_file_gets_the_threads_that_were_asked_for() {
        assert_eq!(file_threads(&walk(&["Cargo.toml"], 12)), FILE_THREADS_MAX);
        assert_eq!(file_threads(&walk(&["Cargo.toml"], 4)), 4);
        assert_eq!(
            file_threads(&walk(&["Cargo.toml"], 1)),
            1,
            "-j 1 stays single"
        );
    }

    #[test]
    fn a_walk_keeps_its_threads_for_the_files() {
        assert_eq!(file_threads(&walk(&["src"], 12)), 1);
        assert_eq!(file_threads(&walk(&["Cargo.toml", "Cargo.toml"], 12)), 1);
        assert_eq!(file_threads(&walk(&[], 12)), 1);
    }
}
