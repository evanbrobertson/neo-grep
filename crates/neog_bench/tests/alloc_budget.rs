//! Allocation-budget gate: hot paths must allocate nothing once warmed up.
//!
//! This is a standalone binary (`harness = false`) so its counting allocator never reaches
//! another test, a bench, or the `neog` binary. It prints one line per check and exits 1 when
//! any check is over budget.

use std::alloc::System;
use std::ffi::OsString;
use std::fs;
use std::hint::black_box;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;

use neog_common::limits::{
    CONTEXT_BUFFER_CAPACITY, OUTPUT_BUFFER_CAPACITY, PATH_SCRATCH_CAPACITY,
    SUMMARY_OUTPUT_BUFFER_CAPACITY, flush_bytes,
};
use neog_common::{
    ByteOffset, CachePadded, CaptureSlots, ErrorSink, FileStats, InterpolateContext, IoArena,
    IoArenaConfig, MatchSpan, OutputSink, PathScratch, ReplacementTemplate, SearchTarget,
    WalkControl,
};
use neog_flags::{CliEnv, ParsedArgs, parse_args};
use neog_printer::Printer;
use neog_regex::{CompiledEngine, compile_engine};
use neog_search::{ReaderInput, SearchRunner, WorkerContext};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const ITERATIONS: usize = 1_000;

struct Check {
    name: &'static str,
    max_allocations: usize,
    run: fn() -> usize,
}

/// Counts allocations, reallocations, and frees made while `work` runs.
fn count_allocator_calls(work: impl FnOnce()) -> usize {
    let region = Region::new(GLOBAL);
    work();
    let change = region.change();
    change.allocations + change.reallocations + change.deallocations
}

fn span(start: u32, end: u32) -> MatchSpan {
    MatchSpan::new(ByteOffset(start), ByteOffset(end))
}

fn arena_reset() -> usize {
    let config = IoArenaConfig {
        needs_context: true,
        needs_captures: true,
        needs_multiline: true,
        is_summary: false,
        needs_spans: true,
    };
    let mut arena = IoArena::new(config);
    for _ in 0..2 {
        arena.output_buffer.extend_from_slice(b"warm up");
        arena.reset_for_next_file();
    }
    assert!(arena.output_buffer.capacity() >= OUTPUT_BUFFER_CAPACITY);
    assert_eq!(
        arena.flush_threshold_bytes,
        flush_bytes(OUTPUT_BUFFER_CAPACITY)
    );
    assert!(arena.context_ring.capacity() >= CONTEXT_BUFFER_CAPACITY);
    count_allocator_calls(|| {
        for round in 0..ITERATIONS {
            arena
                .output_buffer
                .extend_from_slice(black_box(b"matched line\n"));
            arena.match_spans.push(span(0, 7));
            arena.context_ring.extend_from_slice(black_box(b"context"));
            arena.capture_slots.group_count = 1;
            arena.capture_slots.push_match_slots(&[Some(span(0, 1))]);
            arena.reset_for_next_file();
            black_box(round);
        }
    })
}

fn path_scratch() -> usize {
    let mut scratch = PathScratch::new();
    scratch.set_root(Path::new("some/root"));
    assert_eq!(scratch.as_bytes(), b"some/root");
    assert!(scratch.capacity_bytes() >= PATH_SCRATCH_CAPACITY);
    count_allocator_calls(|| {
        for _ in 0..ITERATIONS {
            let outer = scratch.push_component(black_box(b"directory"));
            let inner = scratch.push_component(black_box(b"file.rs"));
            black_box(scratch.as_path());
            scratch.pop_to(inner);
            scratch.pop_to(outer);
        }
    })
}

fn interpolate() -> usize {
    let template = ReplacementTemplate::parse(b"[$2] <$1> $0 $$");
    let line = b"key=value rest of the line\n";
    let mut captures = CaptureSlots::new(3);
    captures.push_match_slots(&[Some(span(0, 9)), Some(span(0, 3)), Some(span(4, 9))]);
    let context = InterpolateContext {
        line,
        match_span: span(0, 9),
        match_index: 0,
        captures: &captures,
    };
    let mut out = Vec::with_capacity(256);
    template.interpolate(&context, &mut out);
    assert_eq!(out, b"[value] <key> key=value $");
    assert!(template.uses_captures());
    count_allocator_calls(|| {
        for _ in 0..ITERATIONS {
            out.clear();
            template.interpolate(black_box(&context), &mut out);
            black_box(out.len());
        }
    })
}

/// Unwraps a result, naming what failed. The workspace denies `unwrap` and warns on `expect`.
fn must<T, E: std::fmt::Debug>(result: Result<T, E>, what: &str) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("{what}: {error:?}"),
    }
}

/// An output sink that keeps everything, in a vector reserved up front so that growing it
/// never shows up as a hot-path allocation.
struct VecSink {
    data: Vec<u8>,
    chunks: usize,
}

impl VecSink {
    fn new(capacity_bytes: usize) -> Self {
        Self {
            data: Vec::with_capacity(capacity_bytes),
            chunks: 0,
        }
    }

    fn take(&mut self, out: &mut Vec<u8>) {
        self.data.extend_from_slice(out);
        out.clear();
        self.chunks += 1;
    }
}

impl OutputSink for VecSink {
    fn flush_chunk(&mut self, out: &mut Vec<u8>) -> std::io::Result<()> {
        self.take(out);
        Ok(())
    }

    fn finish_file(&mut self, out: &mut Vec<u8>) -> std::io::Result<()> {
        self.take(out);
        Ok(())
    }
}

/// Parses `args` in a pipe-to-pipe environment.
fn parse(args: &[&str]) -> ParsedArgs {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let errors = ErrorSink::with_writer(false, Box::new(std::io::sink()));
    must(
        parse_args(&args, &CliEnv::default(), &errors),
        "arguments parse",
    )
}

/// A worker's buffers, its printer, and a sink, built once so that a measured search is warm.
struct HotWorker {
    context: CachePadded<WorkerContext>,
    printer: Printer,
    sink: VecSink,
}

impl HotWorker {
    fn new(parsed: &ParsedArgs, engine: &CompiledEngine, sink_bytes: usize) -> Self {
        Self {
            context: WorkerContext::new(&parsed.search, engine),
            printer: Printer::new(&parsed.printer, &parsed.search),
            sink: VecSink::new(sink_bytes),
        }
    }

    /// Searches `target` as a file. The measured walk and the in-memory searches both end here.
    fn search(&mut self, runner: &SearchRunner<'_>, target: SearchTarget<'_>) -> FileStats {
        let Self {
            context,
            printer,
            sink,
        } = self;
        must(
            context.search_target(runner, target, printer, sink),
            "search succeeds",
        )
    }
}

const MIB: usize = 1024 * 1024;

/// 10,000 lines of 104 bytes is about 1 MiB.
const MATCH_LINES: usize = 10_000;

/// Lines of `line_bytes` bytes each, newline included, with `needle` in every line when
/// `matching` is set and `noodle` otherwise.
fn lines_of(total_bytes: usize, line_bytes: usize, matching: bool) -> Vec<u8> {
    assert!(line_bytes > 16);
    let word = if matching { "needle" } else { "noodle" };
    let mut line = format!("{word} padding ").into_bytes();
    line.resize(line_bytes - 1, b'.');
    line.push(b'\n');
    let mut data = Vec::with_capacity(total_bytes);
    while data.len() + line_bytes <= total_bytes {
        data.extend_from_slice(&line);
    }
    assert!(!data.is_empty());
    data
}

/// What one measured search did.
struct Measured {
    allocator_calls: usize,
    stats: FileStats,
    /// Chunks the sink received: one per mid-file flush, and one at the end of the file.
    chunks: usize,
}

/// Searches `haystack` twice to warm every buffer, then once under the counter.
fn measure_search(args: &[&str], haystack: &[u8], sink_bytes: usize) -> Measured {
    let parsed = parse(args);
    let engine = must(compile_engine(&parsed.search), "pattern compiles");
    let runner = must(SearchRunner::new(&parsed.search, &engine), "runner builds");
    let mut worker = HotWorker::new(&parsed, &engine, sink_bytes);
    let target = SearchTarget::explicit(Path::new("input.txt"));
    let search = |worker: &mut HotWorker| {
        worker.sink.data.clear();
        let mut reader = Cursor::new(haystack);
        let mut input = ReaderInput {
            target: &target,
            reader: &mut reader,
        };
        let HotWorker {
            context,
            printer,
            sink,
        } = worker;
        must(
            context.search_reader(&runner, &mut input, printer, sink),
            "search succeeds",
        )
    };
    search(&mut worker);
    search(&mut worker);
    let capacity_bytes = worker.sink.data.capacity();
    let chunks_before = worker.sink.chunks;
    let mut stats = FileStats::default();
    let allocator_calls = count_allocator_calls(|| stats = search(&mut worker));
    assert_eq!(worker.sink.data.capacity(), capacity_bytes);
    let chunks = worker.sink.chunks - chunks_before;
    assert!(chunks > 0);
    Measured {
        allocator_calls,
        stats,
        chunks,
    }
}

fn search_no_match() -> usize {
    let haystack = lines_of(MIB, 64, false);
    let run = measure_search(&["-n", "needle", "input.txt"], &haystack, 4 * MIB);
    assert_eq!(run.stats.matches, 0);
    assert!(run.stats.bytes_searched >= 1_000_000);
    assert_eq!(run.chunks, 1);
    run.allocator_calls
}

fn search_standard_matches() -> usize {
    let haystack = lines_of(MATCH_LINES * 104, 104, true);
    let run = measure_search(&["-n", "needle", "input.txt"], &haystack, 8 * MIB);
    assert_eq!(run.stats.matches, MATCH_LINES as u64);
    assert_eq!(run.stats.matched_lines, MATCH_LINES as u64);
    assert!(
        run.chunks >= 2,
        "about 1.1 MB of output flushes before the end of the file"
    );
    run.allocator_calls
}

/// `-c` sizes the worker for a summary: a 16 KiB output buffer and no span slab.
fn search_count_matches() -> usize {
    let haystack = lines_of(MATCH_LINES * 104, 104, true);
    let parsed = parse(&["-c", "needle", "input.txt"]);
    let arena = IoArena::new(parsed.search.io_arena_config());
    assert_eq!(
        arena.output_buffer.capacity(),
        SUMMARY_OUTPUT_BUFFER_CAPACITY
    );
    assert_eq!(arena.match_spans.capacity(), 0);
    let run = measure_search(&["-c", "needle", "input.txt"], &haystack, MIB);
    assert_eq!(run.stats.matched_lines, MATCH_LINES as u64);
    run.allocator_calls
}

fn search_json_matches() -> usize {
    let haystack = lines_of(MATCH_LINES * 104, 104, true);
    let run = measure_search(&["--json", "needle", "input.txt"], &haystack, 16 * MIB);
    assert_eq!(run.stats.matches, MATCH_LINES as u64);
    assert_eq!(run.stats.matched_lines, MATCH_LINES as u64);
    assert!(run.chunks >= 2, "JSON output is larger than the buffer");
    run.allocator_calls
}

/// One line of 100 KiB with 100,000 matches. `-o` prints every match on its own line, so the
/// output outgrows the buffer: the printer streams continuation chunks and the search flushes
/// in the middle of the line.
fn search_one_long_line() -> usize {
    let mut haystack = vec![b'a'; 100_000];
    haystack.resize(100 * 1024, b'b');
    haystack.push(b'\n');
    let args = ["-n", "-b", "-o", "a", "input.txt"];
    let run = measure_search(&args, &haystack, 16 * MIB);
    assert_eq!(run.stats.matches, 100_000);
    assert_eq!(run.stats.matched_lines, 1);
    assert!(run.chunks >= 2, "the line is flushed before it ends");
    run.allocator_calls
}

/// A tree of files on disk that is removed when it goes out of scope.
struct Tree {
    root: PathBuf,
}

const TREE_DIRS: usize = 10;

impl Tree {
    /// `files` files spread over ten directories, a `.gitignore`, and a `.git` directory so the
    /// ignore rules apply. Each file has one line with `needle`.
    fn new(label: &str, files: usize) -> Self {
        assert_eq!(files % TREE_DIRS, 0);
        let base = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let root = base.join(format!("alloc_budget_{label}_{}", std::process::id()));
        fs::remove_dir_all(&root).ok();
        must(fs::create_dir_all(root.join(".git")), "create tree");
        must(
            fs::write(root.join(".gitignore"), "*.log\nbuild/\n"),
            "write rules",
        );
        for dir in 0..TREE_DIRS {
            let directory = root.join(format!("dir{dir}"));
            must(fs::create_dir_all(&directory), "create directory");
            for file in 0..files / TREE_DIRS {
                let text = "first line\nthe needle is here\nlast line\n";
                must(
                    fs::write(directory.join(format!("f{file}.txt")), text),
                    "write file",
                );
            }
            must(
                fs::write(directory.join("skipped.log"), "needle\n"),
                "write ignored file",
            );
        }
        Self { root }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).ok();
    }
}

/// Walks `tree` with one worker and searches every file. The walk runs twice; the second run
/// is counted. Returns the allocator calls of the second run and the files that matched.
fn measure_walk(tree: &Tree) -> (usize, usize) {
    let root = tree.root.to_string_lossy().into_owned();
    let parsed = parse(&["-j1", "needle", &root]);
    let engine = must(compile_engine(&parsed.search), "pattern compiles");
    let runner = must(SearchRunner::new(&parsed.search, &engine), "runner builds");
    let slot = Mutex::new(HotWorker::new(&parsed, &engine, 8 * MIB));
    let errors = ErrorSink::with_writer(false, Box::new(std::io::sink()));
    let run = || {
        let mut matched_files = 0;
        let counter = Mutex::new(&mut matched_files);
        neog_walk::walk_parallel(
            &parsed.walk,
            &errors,
            |_| slot.lock(),
            |worker, target| {
                let Ok(worker) = worker else {
                    return WalkControl::Quit;
                };
                let stats = worker.search(&runner, target);
                if stats.has_match() {
                    if let Ok(mut count) = counter.lock() {
                        **count += 1;
                    }
                }
                worker.sink.data.clear();
                WalkControl::Continue
            },
        );
        matched_files
    };
    run();
    let mut matched_files = 0;
    let calls = count_allocator_calls(|| matched_files = run());
    assert!(!errors.has_error());
    (calls, matched_files)
}

/// The walk's own setup allocates a fixed amount: the deques, the injector, the ignore tree,
/// and one buffer set per directory. This ratchet is the exact count observed; a change that
/// makes it grow with the number of files must fail here.
const WALK_FIXTURE_FILES: usize = 1_000;

/// 611 allocator calls observed on Linux with one worker, plus the 0.5% ratchet (it was 2,879
/// while every search built the built-in file type table). What is left is directory listings,
/// the ignore tree, and one task and buffer set per directory. Lower this when that shrinks.
const WALK_BUDGET: usize = 614;

/// The walk reuses one buffer set per directory depth, and a buffer doubles when a directory
/// is bigger than any listed before it, so doubling the files adds a step or two, not a call
/// per file.
const WALK_GROWTH_STEPS: usize = 4;

fn walk_one_thousand_files() -> usize {
    let tree = Tree::new("walk", WALK_FIXTURE_FILES);
    let (calls, matched_files) = measure_walk(&tree);
    assert_eq!(matched_files, WALK_FIXTURE_FILES);
    calls
}

/// Doubling the files in the same directories must add no more than a buffer doubling or two:
/// the walk and the search allocate per directory at most, never per file.
fn walk_cost_per_file() -> usize {
    let small = Tree::new("walk_small", WALK_FIXTURE_FILES);
    let large = Tree::new("walk_large", 2 * WALK_FIXTURE_FILES);
    let (small_calls, small_matched) = measure_walk(&small);
    let (large_calls, large_matched) = measure_walk(&large);
    assert_eq!(small_matched, WALK_FIXTURE_FILES);
    assert_eq!(large_matched, 2 * WALK_FIXTURE_FILES);
    println!("alloc_budget: walk calls at 1000 files {small_calls}, at 2000 files {large_calls}");
    large_calls.saturating_sub(small_calls)
}

/// A deliberate allocation, to prove the counter can see one.
fn counter_sanity() -> usize {
    count_allocator_calls(|| {
        black_box(Vec::<u8>::with_capacity(black_box(64)));
    })
}

/// Every budget, in the order they run.
fn checks() -> [Check; 10] {
    [
        Check {
            name: "IoArena::reset_for_next_file",
            max_allocations: 0,
            run: arena_reset,
        },
        Check {
            name: "PathScratch push/pop",
            max_allocations: 0,
            run: path_scratch,
        },
        Check {
            name: "ReplacementTemplate::interpolate",
            max_allocations: 0,
            run: interpolate,
        },
        Check {
            name: "search 1 MiB, 0 matches",
            max_allocations: 0,
            run: search_no_match,
        },
        Check {
            name: "search 1 MiB, 10,000 matches (standard, -n)",
            max_allocations: 0,
            run: search_standard_matches,
        },
        Check {
            name: "search 1 MiB, 10,000 matches (-c)",
            max_allocations: 0,
            run: search_count_matches,
        },
        Check {
            name: "search 1 MiB, 10,000 matches (--json)",
            max_allocations: 0,
            run: search_json_matches,
        },
        Check {
            name: "search 100 KiB single line, 100,000 matches",
            max_allocations: 0,
            run: search_one_long_line,
        },
        Check {
            name: "walk + search 1,000 files with .gitignore",
            max_allocations: WALK_BUDGET,
            run: walk_one_thousand_files,
        },
        Check {
            name: "walk + search: extra allocator calls for 1,000 more files",
            max_allocations: WALK_GROWTH_STEPS,
            run: walk_cost_per_file,
        },
    ]
}

fn main() -> ExitCode {
    let checks = checks();
    let mut failures = 0_u32;
    for check in &checks {
        let used = (check.run)();
        let verdict = if used <= check.max_allocations {
            "pass"
        } else {
            "FAIL"
        };
        println!(
            "alloc_budget: {verdict} {} ({used} allocator calls, max {})",
            check.name, check.max_allocations
        );
        failures += u32::from(used > check.max_allocations);
    }
    let sanity = counter_sanity();
    if sanity == 0 {
        println!("alloc_budget: FAIL the counting allocator did not see a known allocation");
        failures += 1;
    } else {
        println!("alloc_budget: pass counter sanity ({sanity} allocator calls seen)");
    }
    if failures == 0 {
        println!("alloc_budget: all checks within budget");
        ExitCode::SUCCESS
    } else {
        println!("alloc_budget: {failures} check(s) failed");
        ExitCode::FAILURE
    }
}
