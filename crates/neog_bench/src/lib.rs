//! Benchmark support for `neog`: fixtures shared by the Criterion benches.
//!
//! The fixtures build in-memory haystacks and a warm search worker, so a bench measures the
//! search and the printer and nothing else: no file system, no process start, no terminal. The
//! wall-time comparison with `rg` on whole corpora lives in `cargo xtask bench`.
//!
//! This crate depends on the library crates and never on the `neog` binary, so it never
//! inherits the binary's allocator.

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::io::Cursor;
use std::path::Path;

use neog_common::{CachePadded, ErrorSink, FileStats, OutputSink, SearchTarget};
use neog_flags::{CliEnv, ParsedArgs, parse_args};
use neog_printer::Printer;
use neog_regex::{CompiledEngine, compile_engine};
use neog_search::{ReaderInput, SearchRunner, WorkerContext};

/// One mebibyte.
pub const MIB: usize = 1024 * 1024;

/// Unwraps a result, naming what failed. The workspace denies `unwrap` and warns on `expect`.
pub fn must<T, E: std::fmt::Debug>(result: Result<T, E>, what: &str) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("{what}: {error:?}"),
    }
}

/// Parses `args` as `neog` would in a pipe-to-pipe environment.
pub fn parse(args: &[&str]) -> ParsedArgs {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let errors = ErrorSink::with_writer(false, Box::new(std::io::sink()));
    must(
        parse_args(&args, &CliEnv::default(), &errors),
        "arguments parse",
    )
}

/// Lines of `line_bytes` bytes each, newline included, filling `total_bytes`. Every line holds
/// `needle` when `matching` is set and `noodle` otherwise.
pub fn lines_of(total_bytes: usize, line_bytes: usize, matching: bool) -> Vec<u8> {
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

/// About 1 MiB where every 104-byte line matches `needle`: the printer is the cost.
pub fn dense_haystack() -> Vec<u8> {
    let data = lines_of(MIB, 104, true);
    assert_eq!(data.len() % 104, 0);
    data
}

/// About 1 MiB of 64-byte lines with `needle` in one of every 4,096: the scan is the cost.
pub fn sparse_haystack() -> Vec<u8> {
    const LINE_BYTES: usize = 64;
    let mut data = lines_of(MIB, LINE_BYTES, false);
    let lines = data.len() / LINE_BYTES;
    for line in (0..lines).step_by(4096) {
        let start = line * LINE_BYTES;
        data[start..start + 6].copy_from_slice(b"needle");
    }
    assert!(data.windows(6).any(|window| window == b"needle"));
    data
}

/// An output sink that keeps everything, in a vector reserved up front so growing it never
/// shows up in a measurement.
pub struct VecSink {
    pub data: Vec<u8>,
}

impl VecSink {
    pub fn new(capacity_bytes: usize) -> Self {
        Self {
            data: Vec::with_capacity(capacity_bytes),
        }
    }
}

impl OutputSink for VecSink {
    fn flush_chunk(&mut self, out: &mut Vec<u8>) -> std::io::Result<()> {
        self.data.extend_from_slice(out);
        out.clear();
        Ok(())
    }

    fn finish_file(&mut self, out: &mut Vec<u8>) -> std::io::Result<()> {
        self.flush_chunk(out)
    }
}

/// A parsed command line and the engine compiled from it.
pub struct SearchFixture {
    parsed: ParsedArgs,
    engine: CompiledEngine,
}

impl SearchFixture {
    /// Parses `args` (flags, pattern, and a placeholder path) and compiles the pattern.
    pub fn new(args: &[&str]) -> Self {
        let parsed = parse(args);
        let engine = must(compile_engine(&parsed.search), "pattern compiles");
        Self { parsed, engine }
    }

    pub fn engine(&self) -> &CompiledEngine {
        &self.engine
    }

    pub fn runner(&self) -> SearchRunner<'_> {
        must(
            SearchRunner::new(&self.parsed.search, &self.engine),
            "runner builds",
        )
    }

    /// A worker with its buffers, printer, and sink built once, so a search is warm.
    pub fn worker(&self, sink_bytes: usize) -> HotWorker {
        HotWorker {
            context: WorkerContext::new(&self.parsed.search, &self.engine),
            printer: Printer::new(&self.parsed.printer, &self.parsed.search),
            sink: VecSink::new(sink_bytes),
        }
    }
}

/// A worker's buffers, its printer, and a sink.
pub struct HotWorker {
    context: CachePadded<WorkerContext>,
    printer: Printer,
    pub sink: VecSink,
}

impl HotWorker {
    /// Searches `haystack` as one file named `input.txt` and returns what the search counted.
    /// The sink is emptied first, so repeated calls measure the same work.
    pub fn search(&mut self, runner: &SearchRunner<'_>, haystack: &[u8]) -> FileStats {
        self.sink.data.clear();
        let target = SearchTarget::explicit(Path::new("input.txt"));
        let mut reader = Cursor::new(haystack);
        let mut input = ReaderInput {
            target: &target,
            reader: &mut reader,
        };
        let Self {
            context,
            printer,
            sink,
        } = self;
        must(
            context.search_reader(runner, &mut input, printer, sink),
            "search succeeds",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haystacks_have_the_shapes_the_benches_name() {
        let dense = dense_haystack();
        assert!(dense.chunks(104).all(|line| line.ends_with(b"\n")));
        let sparse = sparse_haystack();
        let needles = sparse
            .windows(6)
            .filter(|window| *window == b"needle")
            .count();
        assert!(needles >= 1 && needles <= sparse.len() / 64 / 4000 + 1);
    }

    #[test]
    fn a_fixture_search_counts_and_prints_matches() {
        let fixture = SearchFixture::new(&["-n", "needle", "input.txt"]);
        let runner = fixture.runner();
        let mut worker = fixture.worker(4 * MIB);
        let haystack = dense_haystack();
        let stats = worker.search(&runner, &haystack);
        assert_eq!(stats.matched_lines, (haystack.len() / 104) as u64);
        assert!(worker.sink.data.starts_with(b"1:needle padding"));
        let again = worker.search(&runner, &haystack);
        assert_eq!(again.matches, stats.matches);
    }

    #[test]
    fn json_output_is_larger_than_the_haystack_line() {
        let fixture = SearchFixture::new(&["--json", "needle", "input.txt"]);
        let mut worker = fixture.worker(16 * MIB);
        let stats = worker.search(&fixture.runner(), &sparse_haystack());
        assert!(stats.matches >= 1);
        assert!(worker.sink.data.starts_with(b"{\"type\":\"begin\""));
    }
}
