//! The public entry points: `SearchRunner` holds the run-wide setup and `WorkerContext`
//! owns one worker's buffers and searches one file at a time.

use std::io::Read;
use std::time::Instant;

use neog_common::{
    BinaryMode, CachePadded, FileStats, IoArena, OutputSink, PrinterSink, SearchConfig,
    SearchTarget,
};
use neog_regex::{CompiledEngine, EngineOps, SearchEngine, SearchScratch};

use crate::core::{Core, Out};
use crate::error::SearchError;
use crate::feed::{Feed, Source};
use crate::plan::Plan;

/// The immutable setup shared by every worker: the configuration, the compiled pattern, and
/// the decisions derived from them.
#[derive(Debug)]
pub struct SearchRunner<'a> {
    cfg: &'a SearchConfig,
    engine: &'a CompiledEngine,
    plan: Plan,
}

impl<'a> SearchRunner<'a> {
    /// Resolves `cfg` against `engine`. Fails when `-E` names an unknown encoding.
    pub fn new(cfg: &'a SearchConfig, engine: &'a CompiledEngine) -> Result<Self, SearchError> {
        let plan = Plan::new(cfg, engine)?;
        Ok(Self { cfg, engine, plan })
    }

    /// The name of the loop the runner uses once the binary sniff clears a file: `general`,
    /// `exists`, `count-matches`, `count-lines`, or `invert-bulk`.
    pub fn mode_name(&self) -> &'static str {
        self.plan.mode.name()
    }

    /// The configuration the runner was built from.
    pub fn config(&self) -> &SearchConfig {
        self.cfg
    }

    /// The compiled pattern the runner searches with.
    pub fn engine(&self) -> &CompiledEngine {
        self.engine
    }
}

/// A reader to search in place of a file, with the target that names it for the printer.
pub struct ReaderInput<'a> {
    /// What the printer is told this input is.
    pub target: &'a SearchTarget<'a>,
    /// The bytes to search, such as the output of a decompressor.
    pub reader: &'a mut dyn Read,
}

/// One worker's buffers and caches, allocated once and reused for every file.
#[derive(Debug)]
pub struct WorkerContext {
    /// The read, transcode, span, record, capture, ring, and output buffers.
    pub io: IoArena,
    /// The engine caches.
    pub scratch: SearchScratch,
}

/// Borrows everything one file search needs, so the monomorphized loop takes few arguments.
pub(crate) struct Job<'a, E, P, O> {
    pub plan: &'a Plan,
    pub engine: &'a E,
    pub scratch: &'a mut SearchScratch,
    pub io: &'a mut IoArena,
    pub printer: &'a mut P,
    pub sink: &'a mut O,
}

impl WorkerContext {
    /// Allocates a worker's buffers for `cfg` and `engine`.
    pub fn new(cfg: &SearchConfig, engine: &CompiledEngine) -> CachePadded<Self> {
        let mut io = IoArena::new(cfg.io_arena_config());
        if cfg.need_captures {
            let groups = engine.props().slot_group_count();
            io.capture_slots.group_count = groups;
            let slots = usize::from(groups) * neog_common::limits::MATCH_SPAN_SLAB_CAPACITY;
            io.capture_slots.slots.reserve(slots);
        }
        let scratch = SearchScratch::new(engine);
        assert_eq!(io.capture_slots.group_count > 0, cfg.need_captures);
        CachePadded::new(Self { io, scratch })
    }

    /// Searches one target and reports it to `printer`. Output goes to `sink` as it fills.
    pub fn search_target<P: PrinterSink, O: OutputSink>(
        &mut self,
        runner: &SearchRunner<'_>,
        mut target: SearchTarget<'_>,
        printer: &mut P,
        sink: &mut O,
    ) -> Result<FileStats, SearchError> {
        let source = if target.is_stdin {
            Source::Stdin
        } else if let Some(file) = target.preopened_file.take() {
            Source::File(file)
        } else {
            open_path(&target)?
        };
        self.search_source(runner, &target, source, (printer, sink))
    }

    /// Searches an arbitrary reader, such as a decompressor's output.
    pub fn search_reader<P: PrinterSink, O: OutputSink>(
        &mut self,
        runner: &SearchRunner<'_>,
        input: &mut ReaderInput<'_>,
        printer: &mut P,
        sink: &mut O,
    ) -> Result<FileStats, SearchError> {
        let source = Source::Reader(&mut *input.reader);
        self.search_source(runner, input.target, source, (printer, sink))
    }

    fn search_source<P: PrinterSink, O: OutputSink>(
        &mut self,
        runner: &SearchRunner<'_>,
        target: &SearchTarget<'_>,
        source: Source<'_>,
        outputs: (&mut P, &mut O),
    ) -> Result<FileStats, SearchError> {
        let (printer, sink) = outputs;
        self.io.reset_for_next_file();
        let meta = FileMeta {
            binary: target.binary_mode(runner.cfg.binary_mode),
            started: Instant::now(),
        };
        printer.begin_file(target, &mut self.io.output_buffer);
        if runner.plan.max_count == Some(0) {
            return finish_empty(&mut self.io, printer, sink);
        }
        let plan = &runner.plan;
        let (scratch, io) = (&mut self.scratch, &mut self.io);
        match runner.engine.engine() {
            SearchEngine::SingleLiteral(engine) => run_with_lines(
                Job {
                    plan,
                    engine,
                    scratch,
                    io,
                    printer,
                    sink,
                },
                source,
                meta,
            ),
            SearchEngine::AsciiCaseInsensitiveLiteral(engine) => run_with_lines(
                Job {
                    plan,
                    engine,
                    scratch,
                    io,
                    printer,
                    sink,
                },
                source,
                meta,
            ),
            SearchEngine::MultiLiteral(engine) => {
                let engine = &**engine;
                run_with_lines(
                    Job {
                        plan,
                        engine,
                        scratch,
                        io,
                        printer,
                        sink,
                    },
                    source,
                    meta,
                )
            }
            SearchEngine::RegexAutomata(engine) => {
                let engine = &**engine;
                run_with_lines(
                    Job {
                        plan,
                        engine,
                        scratch,
                        io,
                        printer,
                        sink,
                    },
                    source,
                    meta,
                )
            }
        }
    }
}

/// Opens the path of a target the walker did not open.
#[cold]
#[inline(never)]
fn open_path(target: &SearchTarget<'_>) -> Result<Source<'static>, SearchError> {
    let path = target
        .path
        .ok_or_else(|| SearchError::Open(std::io::Error::from(std::io::ErrorKind::InvalidInput)))?;
    let file = std::fs::File::open(path).map_err(SearchError::Open)?;
    Ok(Source::File(file))
}

/// `-m 0` searches nothing: the file is begun and ended with zero counters.
fn finish_empty<P: PrinterSink, O: OutputSink>(
    io: &mut IoArena,
    printer: &mut P,
    sink: &mut O,
) -> Result<FileStats, SearchError> {
    let stats = FileStats::started();
    printer.end_file(None, &stats, &mut io.output_buffer);
    sink.finish_file(&mut io.output_buffer)
        .map_err(SearchError::from_write)?;
    Ok(stats)
}

/// Picks the line-counting variant once, so the loop never tests it.
fn run_with_lines<E: EngineOps, P: PrinterSink, O: OutputSink>(
    job: Job<'_, E, P, O>,
    source: Source<'_>,
    meta: FileMeta,
) -> Result<FileStats, SearchError> {
    if job.plan.need_line_numbers {
        search_file_inner::<E, P, O, true>(job, source, meta)
    } else {
        search_file_inner::<E, P, O, false>(job, source, meta)
    }
}

/// What differs from one target to the next.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FileMeta {
    pub binary: BinaryMode,
    pub started: Instant,
}

/// Searches one file with an engine, a printer, and a sink known at compile time.
pub(crate) fn search_file_inner<E, P, O, const COUNT_LINES: bool>(
    job: Job<'_, E, P, O>,
    source: Source<'_>,
    meta: FileMeta,
) -> Result<FileStats, SearchError>
where
    E: EngineOps,
    P: PrinterSink,
    O: OutputSink,
{
    let Job {
        plan,
        engine,
        scratch,
        io,
        printer,
        sink,
    } = job;
    let IoArena {
        read_buffer,
        transcode_buffer,
        match_spans,
        line_records,
        capture_slots,
        context_ring,
        output_buffer,
        ..
    } = io;
    let out = Out {
        output: output_buffer,
        spans: match_spans,
        records: line_records,
        captures: capture_slots,
        ring: context_ring,
    };
    let mut feed = Feed::new(
        (read_buffer, transcode_buffer),
        source,
        plan.encoding,
        plan.max_bytes,
    );
    if plan.multiline {
        feed.for_multiline();
    }
    let mut core = Core::<E, P, O, COUNT_LINES>::new(plan, engine, scratch, out, (printer, sink));
    core.st.binary_mode = if plan.null_data {
        BinaryMode::Text
    } else {
        meta.binary
    };
    let result = if plan.multiline {
        core.run_multiline(&mut feed)
    } else {
        core.run(&mut feed)
    };
    let searched = core.st.stopped_at.unwrap_or_else(|| feed.consumed_offset());
    feed.finish();
    core.complete(result, searched, meta.started)
}
