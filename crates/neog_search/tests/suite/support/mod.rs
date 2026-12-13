//! Test support: a recording printer, a collecting sink, and helpers to run a search over
//! bytes or a file and read the result back as events.

use std::fmt::Write as _;
use std::io::Cursor;
use std::num::NonZeroU64;
use std::path::Path;

use neog_common::{
    CaptureSlots, FileOffset, FileStats, LINE_FLAG_CONTINUATION, LineKind, MatchBatchView,
    MatchLineView, OutputSink, PrinterSink, SearchConfig, SearchStats, SearchTarget,
};
use neog_regex::compile_engine;
use neog_search::{ReaderInput, SearchError, SearchRunner, WorkerContext};

pub mod oracle;

/// One line the search handed to the printer, with merged continuation chunks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub kind: LineKind,
    pub number: Option<u64>,
    pub abs: u64,
    pub text: Vec<u8>,
    pub spans: Vec<(u32, u32)>,
    pub continuation: bool,
}

/// How a printer that writes plain lines puts one down: `prefix`, the line, and `terminator`
/// unless the line ends in `term_byte`.
#[derive(Debug, Clone)]
pub struct Plain {
    pub prefix: Vec<u8>,
    pub term_byte: u8,
    pub terminator: Vec<u8>,
}

/// Everything a printer was told.
#[derive(Debug, Default)]
pub struct Recorder {
    /// Set to be a plain-line printer: it offers `plain_chunk_prefix` and writes lines in
    /// that shape.
    pub plain: Option<Plain>,
    /// Bytes the searcher said it wrote for the printer with `account_direct_bytes`.
    pub accounted: u64,
    pub shown: Vec<Shown>,
    pub binary_detected: Option<u64>,
    pub end: Option<(Option<u64>, FileStats)>,
    pub stop_after_binary: bool,
    /// Answers `quit_after_first_match`, as the printer of `-l` does.
    pub quit_after_first: bool,
    /// Answers `needs_match_spans` with false, as a printer that only shows lines does.
    pub ignores_spans: bool,
    /// Answers `counts_empty_match_at_end`, as the summary printers do.
    pub counts_empty_end: bool,
    pub fused_calls: usize,
    pub batch_calls: usize,
    pub captures: Vec<Vec<Option<(u32, u32)>>>,
}

impl PrinterSink for Recorder {
    fn begin_file(&mut self, _target: &SearchTarget<'_>, _out: &mut Vec<u8>) {}

    fn write_match_line(
        &mut self,
        view: &MatchLineView<'_>,
        captures: &CaptureSlots,
        out: &mut Vec<u8>,
    ) {
        self.fused_calls += 1;
        if let Some(plain) = &self.plain {
            out.extend_from_slice(&plain.prefix);
            out.extend_from_slice(view.line);
            if view.line.last() != Some(&plain.term_byte) {
                out.extend_from_slice(&plain.terminator);
            }
        } else {
            out.extend_from_slice(view.line);
        }
        let spans: Vec<(u32, u32)> = view
            .spans()
            .map(|s| (s.start_bytes.0, s.end_bytes.0))
            .collect();
        for index in 0..spans.len() {
            let groups = (0..captures.group_count)
                .map(|group| {
                    captures
                        .get(index, group)
                        .map(|s| (s.start_bytes.0, s.end_bytes.0))
                })
                .collect();
            self.captures.push(groups);
        }
        if view.flags & LINE_FLAG_CONTINUATION != 0 {
            let last = self
                .shown
                .last_mut()
                .expect("a continuation follows a first chunk");
            last.spans.extend(spans);
            return;
        }
        self.shown.push(Shown {
            kind: LineKind::Match,
            number: view.line_number.map(NonZeroU64::get),
            abs: view.absolute_offset_bytes.0,
            text: view.line.to_vec(),
            spans,
            continuation: false,
        });
    }

    fn write_batch(&mut self, batch: &MatchBatchView<'_>, out: &mut Vec<u8>) {
        self.batch_calls += 1;
        for record in batch.records {
            out.push(b'#');
            if record.kind == LineKind::Separator {
                self.shown.push(Shown {
                    kind: LineKind::Separator,
                    number: None,
                    abs: 0,
                    text: Vec::new(),
                    spans: Vec::new(),
                    continuation: false,
                });
                continue;
            }
            let text = record
                .line_of(batch.chunk)
                .expect("record points into the chunk");
            out.extend_from_slice(text);
            let spans = record.spans_of(batch.spans).expect("spans in range");
            let spans: Vec<(u32, u32)> = spans
                .iter()
                .map(|s| (s.start_bytes.0, s.end_bytes.0))
                .collect();
            let more = record.flags & LINE_FLAG_CONTINUATION != 0;
            if more && record.kind == LineKind::Match {
                if let Some(last) = self.shown.last_mut() {
                    if last.abs == record.absolute_offset_bytes.0 {
                        last.spans.extend(spans);
                        continue;
                    }
                }
            }
            self.shown.push(Shown {
                kind: record.kind,
                number: (record.line_number.0 != 0).then_some(record.line_number.0),
                abs: record.absolute_offset_bytes.0,
                text: text.to_vec(),
                spans,
                continuation: more,
            });
        }
    }

    fn on_binary_detected(&mut self, offset: FileOffset) {
        self.binary_detected = Some(offset.0);
    }

    fn plain_chunk_prefix(&mut self) -> Option<&[u8]> {
        self.plain.as_ref().map(|plain| &plain.prefix[..])
    }

    fn account_direct_bytes(&mut self, bytes: u64) {
        self.accounted += bytes;
    }

    fn stop_after_binary_match(&self) -> bool {
        self.stop_after_binary
    }

    fn quit_after_first_match(&self) -> bool {
        self.quit_after_first
    }

    fn needs_match_spans(&self) -> bool {
        !self.ignores_spans
    }

    fn counts_empty_match_at_end(&self) -> bool {
        self.counts_empty_end
    }

    fn end_file(
        &mut self,
        binary_offset: Option<FileOffset>,
        stats: &FileStats,
        out: &mut Vec<u8>,
    ) {
        out.extend_from_slice(b"<end>");
        self.end = Some((binary_offset.map(|o| o.0), *stats));
    }

    fn finish(&mut self, _total: &SearchStats, _out: &mut Vec<u8>) {}
}

/// Collects flushed output and can be told to fail.
#[derive(Debug, Default)]
pub struct Collector {
    pub written: Vec<u8>,
    pub flushes: usize,
    pub finished: usize,
    pub fail_after_flushes: Option<usize>,
}

impl OutputSink for Collector {
    fn flush_chunk(&mut self, out: &mut Vec<u8>) -> std::io::Result<()> {
        if self
            .fail_after_flushes
            .is_some_and(|limit| self.flushes >= limit)
        {
            return Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
        }
        self.flushes += 1;
        self.written.append(out);
        Ok(())
    }

    fn finish_file(&mut self, out: &mut Vec<u8>) -> std::io::Result<()> {
        self.finished += 1;
        self.written.append(out);
        Ok(())
    }
}

/// The result of one search.
pub struct Run {
    pub recorder: Recorder,
    pub collector: Collector,
    pub result: Result<FileStats, SearchError>,
    /// Files the runner searched in chunks on several threads.
    pub split_files: u64,
}

impl Run {
    pub fn stats(&self) -> FileStats {
        match &self.result {
            Ok(stats) => *stats,
            Err(error) => panic!("search failed: {error}"),
        }
    }

    /// The shown lines as `N:text`, `N-text`, and `--`, one per line.
    pub fn rendered(&self) -> String {
        let mut text = String::new();
        for shown in &self.recorder.shown {
            let number = shown.number.map_or(String::new(), |n| n.to_string());
            match shown.kind {
                LineKind::Match => write!(text, "{number}:").unwrap(),
                LineKind::Context => write!(text, "{number}-").unwrap(),
                LineKind::Separator => {
                    text.push_str("--\n");
                    continue;
                }
            }
            text.push_str(&String::from_utf8_lossy(&shown.text));
            if !shown.text.ends_with(b"\n") {
                text.push('\n');
            }
        }
        text
    }
}

pub fn config(patterns: &[&str]) -> SearchConfig {
    SearchConfig {
        patterns: patterns.iter().map(|p| (*p).to_owned()).collect(),
        need_line_numbers: true,
        ..SearchConfig::default()
    }
}

pub fn worker(
    cfg: &SearchConfig,
) -> (
    neog_regex::CompiledEngine,
    neog_common::CachePadded<WorkerContext>,
) {
    let engine = match compile_engine(cfg) {
        Ok(engine) => engine,
        Err(error) => panic!("compile failed: {error}"),
    };
    let context = WorkerContext::new(cfg, &engine);
    (engine, context)
}

/// Searches `data` through the reader entry point, as an explicit path.
pub fn run_bytes(cfg: &SearchConfig, data: &[u8]) -> Run {
    run_with(cfg, data, false, Recorder::default())
}

/// Searches `data` as a file the walk found, so default binary mode quits.
pub fn run_implicit(cfg: &SearchConfig, data: &[u8]) -> Run {
    run_with(cfg, data, true, Recorder::default())
}

pub fn run_with(cfg: &SearchConfig, data: &[u8], implicit: bool, mut recorder: Recorder) -> Run {
    let (engine, mut context) = worker(cfg);
    let runner = SearchRunner::new(cfg, &engine).expect("runner");
    let path = Path::new("input.txt");
    let target = if implicit {
        SearchTarget::walked(path, None)
    } else {
        SearchTarget::explicit(path)
    };
    let mut cursor = Cursor::new(data.to_vec());
    let mut input = ReaderInput {
        target: &target,
        reader: &mut cursor,
    };
    let mut collector = Collector::default();
    let result = context.search_reader(&runner, &mut input, &mut recorder, &mut collector);
    Run {
        recorder,
        collector,
        result,
        split_files: 0,
    }
}

/// Searches a real file through `search_target`, so the file path and `fadvise` run.
pub fn run_file(cfg: &SearchConfig, file: &Path, implicit: bool) -> Run {
    run_file_with(cfg, file, implicit, Recorder::default())
}

/// Like `run_file`, with a recorder the caller set up.
pub fn run_file_with(cfg: &SearchConfig, file: &Path, implicit: bool, recorder: Recorder) -> Run {
    run_file_threads(cfg, file, implicit, (1, recorder))
}

/// Like `run_file_with`, letting up to `threads` threads split a large file.
pub fn run_file_threads(
    cfg: &SearchConfig,
    file: &Path,
    implicit: bool,
    threads: (usize, Recorder),
) -> Run {
    let (threads, mut recorder) = threads;
    let (engine, mut context) = worker(cfg);
    let mut runner = SearchRunner::new(cfg, &engine).expect("runner");
    runner.set_file_threads(threads);
    // The probe only chooses the faster path. Tests compare the two paths, so they force it.
    runner.set_split_probe(false);
    let target = if implicit {
        SearchTarget::walked(file, None)
    } else {
        SearchTarget::explicit(file)
    };
    let mut collector = Collector::default();
    let result = context.search_target(&runner, target, &mut recorder, &mut collector);
    Run {
        recorder,
        collector,
        result,
        split_files: runner.split_files(),
    }
}

/// Like `run_file`, as a search of a tree runs it: nothing reads the file ahead, so the first read
/// of the file is one window of `rg`.
pub fn run_file_unread_ahead(cfg: &SearchConfig, file: &Path, implicit: bool) -> Run {
    let mut recorder = Recorder::default();
    let (engine, mut context) = worker(cfg);
    let mut runner = SearchRunner::new(cfg, &engine).expect("runner");
    runner.set_allow_prefetch(false);
    let target = if implicit {
        SearchTarget::walked(file, None)
    } else {
        SearchTarget::explicit(file)
    };
    let mut collector = Collector::default();
    let result = context.search_target(&runner, target, &mut recorder, &mut collector);
    Run {
        recorder,
        collector,
        result,
        split_files: runner.split_files(),
    }
}

/// A scratch directory under the target directory, one per test name.
pub fn scratch(name: &str) -> std::path::PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("neog_search")
        .join(name);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}
