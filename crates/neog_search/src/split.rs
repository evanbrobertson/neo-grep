//! Searching one large regular file on several threads.
//!
//! Workers `pread` line-aligned chunks and search them in parallel (`chunk`). The searching
//! thread takes the chunks in file order and reports what each worker found into the real
//! printer, so the printer sees exactly the calls of a sequential search, with line numbers
//! from a running count of the terminators in the chunks before. A printer that writes plain
//! lines lets the workers write them (`PrinterSink::plain_chunk_prefix`), and the searching
//! thread then only passes the bytes on. Neither `PrinterSink` nor `OutputSink` changes the
//! order of what is written, and the printer never leaves the searching thread.
//!
//! The windows the sequential loop sniffs for NUL, and where it stops after a match, depend
//! on the lines before them, which a chunk does not know. So a search whose result would
//! depend on that never starts here. Every worker looks for NUL in the chunk it reads. A file
//! that holds a NUL is searched sequentially. A search that prints lines holds back what it
//! finds (`stage`) until the last chunk is clean, and falls back before it has told the
//! printer anything. When the held output grows past its limit, the rest of the file is read
//! once more for NUL alone, and if it is clean the held output goes out and the remaining
//! chunks are reported as they arrive. A file whose output the probe expects to pass that limit
//! is read for NUL alone first, and its chunks then stream with the workers writing the lines.
//! A counting search tells the printer nothing before the end, and `-l` and `-q` fall back at
//! their first match, because the bytes searched they report end at a sequential window.

use std::fs::File;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use memchr::{memchr, memrchr};
use neog_common::{BinaryMode, FileOffset, FileStats, MatchLineView, OutputSink, PrinterSink};
use neog_regex::{CompiledEngine, EngineOps, SearchEngine};
use std::time::Instant;

use crate::chunk::{CHUNK_BYTES, Caps, DirectFormat, Job, Piece};
use crate::core::Core;
use crate::error::SearchError;
use crate::feed::Feed;
use crate::lines::{count_terminators, line_end_after};
use crate::plan::Mode;
use crate::prefetch::read_full_at;
use crate::stage::ChunkStager;

/// What the chunk search takes from the runner.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SplitEnv<'a> {
    /// The compiled pattern, which gives each thread its own scratch.
    pub compiled: &'a CompiledEngine,
    /// Counts the files searched in chunks.
    pub files: &'a AtomicU64,
}

/// Files smaller than this are searched in place: starting threads costs more than it saves.
pub(crate) const MIN_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// A search with a literal engine runs at about the speed of reading the file, so threads pay
/// for their start only on a file this large. A file below it is searched in place, unless the
/// split probe is off, which forces every file the settings allow. From this size on, the
/// threads win for every literal measured (5-20% on files of 8 to 64 MiB), so the probe does not
/// time the pattern.
const LITERAL_MIN_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// Threads finish a file of this size or more sooner than one thread, for every one of 25
/// patterns of 2 to 270 us per 256 KiB (by 7% at 4 MiB, 20% at 8 MiB, 40% at 12 MiB), so a
/// search that does not stop at its first match does not time the pattern first. The timing
/// itself holds the searching thread for up to 0.5 ms before the workers start. Below this size
/// the cheapest patterns lose a few percent to the cost of starting the threads.
const REGEX_SPLIT_ALWAYS_BYTES: u64 = 4 * 1024 * 1024;

/// The probe times a pass over the first read this many times and keeps the fastest.
const PROBE_PASSES: usize = 2;

/// A pass over the 256 KiB of the first read that takes at least this long is a search slower
/// than 8 GB/s, which is about what reading the file costs.
const PROBE_COSTLY_NANOS: u128 = 32_000;

/// Most threads that split one file, so the chunks in flight stay a few MiB.
const MAX_THREADS: usize = 8;

/// Threads that search a file whose output the workers could not format themselves. Each one
/// holds the lines of a chunk it recorded, and the searching thread replaying them is the
/// slow side.
const REPLAY_THREADS: usize = 2;

/// The chunks and pieces being passed from the workers to the searching thread.
struct Queue {
    /// The next chunk a worker may take.
    next_claim: usize,
    /// The next chunk the searching thread will take.
    next_take: usize,
    ready: Vec<Option<Piece>>,
    spare: Vec<Piece>,
    stop: bool,
    failed: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    space: Condvar,
    arrived: Condvar,
    chunks: usize,
}

impl Shared {
    /// The queue for chunks `first..chunks`, with room for `window` in flight.
    fn new(first: usize, chunks: usize, window: usize) -> Self {
        assert!(window > 0 && first < chunks);
        Self {
            queue: Mutex::new(Queue {
                next_claim: first,
                next_take: first,
                ready: (0..window).map(|_| None).collect(),
                spare: Vec::new(),
                stop: false,
                failed: false,
            }),
            space: Condvar::new(),
            arrived: Condvar::new(),
            chunks,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next chunk to work on and a piece to put it in, or `None` when the work is done
    /// or stopped. A worker never runs more than a window ahead of the searching thread, so
    /// the memory in flight is bounded.
    fn claim(&self) -> Option<(usize, Piece)> {
        let mut queue = self.lock();
        loop {
            if queue.stop || queue.next_claim >= self.chunks {
                return None;
            }
            if queue.next_claim < queue.next_take + queue.ready.len() {
                break;
            }
            queue = self
                .space
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let index = queue.next_claim;
        queue.next_claim += 1;
        Some((index, queue.spare.pop().unwrap_or_default()))
    }

    fn publish(&self, piece: Piece) {
        let mut queue = self.lock();
        let slot = piece.index % queue.ready.len();
        assert!(queue.ready[slot].is_none());
        queue.ready[slot] = Some(piece);
        self.arrived.notify_all();
    }

    /// Chunk `index`, once a worker delivers it. `None` when a worker panicked.
    fn take(&self, index: usize) -> Option<Piece> {
        let mut queue = self.lock();
        let slot = index % queue.ready.len();
        while queue.ready[slot].is_none() {
            if queue.failed {
                return None;
            }
            queue = self
                .arrived
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
        queue.next_take = index + 1;
        self.space.notify_all();
        queue.ready[slot].take()
    }

    fn recycle(&self, mut piece: Piece) {
        piece.shrink_retained();
        self.lock().spare.push(piece);
    }

    /// Tells the workers to leave. [`stop_when_done`] calls it on every way out of the searching
    /// thread.
    fn stop(&self) {
        self.lock().stop = true;
        self.space.notify_all();
    }
}

/// Wakes the searching thread when a worker panics, so it does not wait for a chunk that
/// will never come. The scope then raises the panic.
struct Alarm<'a>(&'a Shared);

impl Drop for Alarm<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let mut queue = self.0.lock();
            queue.failed = true;
            queue.stop = true;
            self.0.arrived.notify_all();
            self.0.space.notify_all();
        }
    }
}

/// Stops the workers when the searching thread leaves `body`, by return or by panic. A panic in
/// `accept`, `replay` or the printer would otherwise leave workers asleep on a full window, and
/// the scope would wait for them for ever. An unwinding profile (tests, debug) is where this
/// matters; release aborts.
fn stop_when_done<R>(shared: &Shared, body: impl FnOnce() -> R) -> R {
    struct Stopper<'a>(&'a Shared);
    impl Drop for Stopper<'_> {
        fn drop(&mut self) {
            self.0.stop();
        }
    }
    let _stopper = Stopper(shared);
    body()
}

fn work<E: EngineOps + Sync>(job: &Job<'_, E>, shared: &Shared) {
    let _alarm = Alarm(shared);
    let mut worker = job.worker();
    while let Some((index, mut piece)) = shared.claim() {
        job.run(&mut worker, index, &mut piece);
        shared.publish(piece);
    }
}

/// How the chunk search ended.
enum Verdict {
    /// The whole file was searched and reported.
    Done,
    /// Nothing was reported and the sequential loop must search the file.
    Declined,
}

/// What makes a chunk send the search back to the sequential loop.
#[derive(Clone, Copy)]
struct Watch {
    nul: bool,
    first_match: bool,
}

/// How far taking the chunks of one pass got.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// Every chunk was taken.
    Finished,
    /// The sequential loop must search the file.
    Decline,
    /// The held output is full, or a worker's own formatting of a chunk was too large, and
    /// chunks remain.
    Overflow,
}

/// What the searching thread has taken from the chunks so far.
#[derive(Default)]
struct Pass {
    /// The next chunk to take.
    next: usize,
    /// Line terminators in the chunks before `next`.
    lines: u64,
    totals: FileStats,
    /// Bytes the workers wrote themselves.
    direct_bytes: u64,
}

impl Pass {
    /// Counts one more chunk in.
    fn add(&mut self, piece: &Piece) {
        self.next += 1;
        self.lines += piece.lines;
        add_stats(&mut self.totals, &piece.stats);
        self.direct_bytes += piece.output.len() as u64;
    }
}

/// The matching lines of the first bytes of a file.
#[derive(Debug, Default, Clone, Copy)]
struct Sample {
    bytes: u64,
    matched_bytes: u64,
    matched_lines: u64,
}

impl Sample {
    /// The bytes of output a file of `len` bytes would give if it were all like the sample:
    /// each matching line plus `per_line` bytes in front of it, or, when `inverted`, every
    /// line that does not match. An empty sample says nothing, so the answer is 0.
    fn output_estimate(&self, len: u64, per_line: u64, inverted: bool) -> u64 {
        if self.bytes == 0 {
            return 0;
        }
        let kept = if inverted {
            self.bytes - self.matched_bytes
        } else {
            self.matched_bytes + per_line * self.matched_lines
        };
        let scaled = u128::from(len) * u128::from(kept) / u128::from(self.bytes);
        u64::try_from(scaled).unwrap_or(u64::MAX)
    }
}

/// A pass over the chunks: what to watch for, what is held back, and how far it got.
struct Take {
    watch: Watch,
    stage: Option<ChunkStager>,
    pass: Pass,
    /// A chunk was too large to format in the worker, so the rest is recorded and replayed.
    replay: bool,
}

/// Bytes of output held for a file whose NUL check is not done. A search whose output stays
/// under it reads the file once. A smaller limit keeps less in memory and sends more files to
/// the second read of the rest. The check comes after a chunk is kept, and a chunk keeps at
/// most `MAX_PIECE_OUTPUT_BYTES`, so the stager holds less than the sum of the two.
const MAX_STAGED_BYTES: usize = 8 * 1024 * 1024;

/// The stager holds this many times the estimated output, at least `MIN_STAGED_BYTES`.
const STAGED_MARGIN: u64 = 4;

/// The least the stager is allowed to hold, so a file with little output stages all of it.
const MIN_STAGED_BYTES: usize = 1024 * 1024;

/// True when some byte of `file` from chunk `first` on holds a NUL. Several threads read the
/// chunk-sized ranges.
fn rest_has_nul(file: &File, len: u64, first: usize, threads: usize) -> Result<bool, SearchError> {
    let chunks = usize::try_from(len.div_ceil(CHUNK_BYTES as u64)).unwrap_or(usize::MAX);
    let found = AtomicBool::new(false);
    let flag = &found;
    let results: Vec<std::io::Result<()>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|lane| {
                let stride = (first + lane, threads, chunks);
                scope.spawn(move || scan_stride(file, stride, len, flag))
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    for result in results {
        result.map_err(SearchError::Read)?;
    }
    Ok(found.load(Ordering::Relaxed))
}

/// Looks for NUL in the ranges `first`, `first + stride`, ... of `file`.
fn scan_stride(
    file: &File,
    stride: (usize, usize, usize),
    len: u64,
    found: &AtomicBool,
) -> std::io::Result<()> {
    let (first, step, chunks) = stride;
    let mut buf = vec![0_u8; CHUNK_BYTES];
    for index in (first..chunks).step_by(step) {
        if found.load(Ordering::Relaxed) {
            return Ok(());
        }
        let offset = index as u64 * CHUNK_BYTES as u64;
        let want = usize::try_from((len - offset).min(CHUNK_BYTES as u64)).unwrap_or(CHUNK_BYTES);
        let got = read_full_at(file, &mut buf[..want], offset)?;
        if memchr(0, &buf[..got]).is_some() {
            found.store(true, Ordering::Relaxed);
        }
    }
    Ok(())
}

/// Adds the counters of one chunk to a file's.
fn add_stats(total: &mut FileStats, stats: &FileStats) {
    total.matched_lines = total.matched_lines.saturating_add(stats.matched_lines);
    total.matches = total.matches.saturating_add(stats.matches);
    total.searches_with_match |= stats.searches_with_match;
}

/// What the size of a file decides: `Some(true)` splits it, `Some(false)` searches it in place,
/// and `None` leaves the choice to the probe. See `LITERAL_MIN_FILE_BYTES` and
/// `REGEX_SPLIT_ALWAYS_BYTES`. A search that ends at its first match is never split on size
/// alone, since a chunk that matches sends it back to the sequential loop.
fn split_by_size(literal: bool, quit_on_first: bool, len: u64) -> Option<bool> {
    if literal && len < LITERAL_MIN_FILE_BYTES {
        return Some(false);
    }
    let always_bytes = if literal {
        LITERAL_MIN_FILE_BYTES
    } else {
        REGEX_SPLIT_ALWAYS_BYTES
    };
    (!quit_on_first && len >= always_bytes).then_some(true)
}

impl<E: EngineOps + Sync, P: PrinterSink, O: OutputSink, const C: bool> Core<'_, E, P, O, C> {
    /// Searches a chunk of whole lines. Offsets are relative to the chunk.
    pub fn search_chunk(&mut self, buf: &[u8]) -> Result<(), SearchError> {
        let end = buf.len();
        self.st.window_end_abs = end as u64;
        let mut start = 0;
        while start < end && !self.st.stop {
            let sub_end = self.subwindow_end(buf, start, end);
            self.search_subwindow(buf, start, sub_end)?;
            start = sub_end;
        }
        Ok(())
    }

    /// Line terminators in the chunk just searched.
    pub fn chunk_lines(&self, buf: &[u8]) -> u64 {
        let before = self.st.line_no - 1;
        before + count_terminators(&buf[self.st.count_at()..], self.plan.line_term)
    }

    /// True when searching `first`, the first bytes of the file, costs enough per byte that
    /// threads would finish sooner than the read-ahead path, which scans at memory speed. The
    /// probe finds the matching lines of the whole lines in `first`, which is what every
    /// search does at least, and times the second pass so a cold engine does not count.
    fn looks_costly(&mut self, first: &[u8]) -> bool {
        let Some(last) = memrchr(self.plan.line_term, first) else {
            return false;
        };
        let hay = &first[..=last];
        let mut fastest = u128::MAX;
        for _ in 0..PROBE_PASSES {
            let started = Instant::now();
            self.engine.begin_window(hay, self.scratch);
            let mut at = 0;
            while let Some(hit) = self.engine.find_line_hit(hay, at, self.scratch) {
                at = line_end_after(hay, hit.start, hay.len(), self.plan.line_term);
                if at >= hay.len() {
                    break;
                }
            }
            fastest = fastest.min(started.elapsed().as_nanos());
        }
        fastest >= PROBE_COSTLY_NANOS
    }

    /// True when threads should finish a file of `len` bytes sooner than the read-ahead path:
    /// not for a literal search on a file below `LITERAL_MIN_FILE_BYTES`, always on a file of
    /// `REGEX_SPLIT_ALWAYS_BYTES` or more unless the first match ends the search, and otherwise
    /// when the probe of `first` finds the search slow. A search that ends at its first match
    /// goes back to the sequential loop when a chunk matches, so it is split only when the probe
    /// says the search is slow enough for the threads to pay for that.
    fn worth_splitting(&mut self, first: &[u8], len: u64, env: SplitEnv<'_>) -> bool {
        let literal = match env.compiled.engine() {
            SearchEngine::SingleLiteral(_)
            | SearchEngine::AsciiCaseInsensitiveLiteral(_)
            | SearchEngine::MultiLiteral(_) => true,
            SearchEngine::RegexAutomata(engine) => engine.is_word_literal(),
            _ => false,
        };
        split_by_size(literal, self.quit_on_first, len).unwrap_or_else(|| self.looks_costly(first))
    }

    /// How many bytes the stager may hold, or `None` when the output of the whole file is not
    /// expected to fit `MAX_STAGED_BYTES`, judging by the matching lines of the first bytes.
    /// The limit is a few times the estimate, so a file that is denser than its first bytes
    /// look fills the stager early and takes the second pass, instead of holding the most.
    /// Without the probe the limit is the most, and a file that proves it wrong is handled
    /// when the stager fills.
    fn staged_limit(&mut self, first: &[u8], len: u64, per_line: u64) -> Option<usize> {
        if !self.plan.split_probe() {
            return Some(MAX_STAGED_BYTES);
        }
        let sampled = self.sample_output(first);
        let inverted = self.mode == Mode::InvertBulk;
        let estimate = sampled.output_estimate(len, per_line, inverted);
        if estimate > MAX_STAGED_BYTES as u64 {
            return None;
        }
        let margin = usize::try_from(estimate.saturating_mul(STAGED_MARGIN)).unwrap_or(usize::MAX);
        Some(margin.clamp(MIN_STAGED_BYTES, MAX_STAGED_BYTES))
    }

    /// Finds the matching lines of the whole lines in `first`, and what they are worth.
    fn sample_output(&mut self, first: &[u8]) -> Sample {
        let term = self.plan.line_term;
        let Some(last) = memrchr(term, first) else {
            return Sample::default();
        };
        let hay = &first[..=last];
        let mut sample = Sample {
            bytes: hay.len() as u64,
            ..Sample::default()
        };
        self.engine.begin_window(hay, self.scratch);
        let mut at = 0;
        while let Some(hit) = self.engine.find_line_hit(hay, at, self.scratch) {
            let start = memrchr(term, &hay[at..hit.start]).map_or(at, |found| at + found + 1);
            at = line_end_after(hay, hit.start, hay.len(), term);
            sample.matched_bytes += (at - start) as u64;
            sample.matched_lines += 1;
            if at >= hay.len() {
                break;
            }
        }
        sample
    }

    /// Searches the open file in chunks on several threads when that gives the result of the
    /// sequential loop. Returns false when it did nothing, so the caller searches in place.
    pub fn search_split(
        &mut self,
        feed: &mut Feed<'_, '_>,
        env: SplitEnv<'_>,
    ) -> Result<bool, SearchError> {
        let Some((file, len)) = feed.split_file() else {
            return Ok(false);
        };
        if self.plan.split_probe() && !self.worth_splitting(feed.first_bytes(), len, env) {
            return Ok(false);
        }
        let text = self.st.binary_mode == BinaryMode::Text;
        let prints = self.plan.emit_lines() && !self.quit_on_first;
        let threads = usize::from(self.plan.file_threads).min(MAX_THREADS);
        let direct = self.direct_format(prints);
        let per_line = direct.as_ref().map_or(0, DirectFormat::prefix_len);
        // Output that comes as bytes can be held back until the file is clean. Output the
        // printer formats from recorded lines cannot: it would keep every chunk.
        let bytes_out = direct.is_some() || self.mode == Mode::InvertBulk;
        let limit = if prints && bytes_out {
            self.staged_limit(feed.first_bytes(), len, per_line)
        } else {
            None
        };
        // A file whose output would not fit is checked for NUL before any chunk is searched, and
        // the workers then write its lines. Replaying recorded lines through the printer puts one
        // more copy of every line on the searching thread, which is then the slowest side.
        let fits = limit.is_some();
        let hold = !text && fits;
        let prescan = !text && prints && !hold;
        if prescan && rest_has_nul(file, len, 0, threads)? {
            return Ok(false);
        }
        let job = Job {
            file,
            len,
            plan: self.plan,
            engine: self.engine,
            compiled: env.compiled,
            caps: Caps {
                needs_spans: self.spans_needed,
                counts_empty_end: self.counts_empty_end,
                quit_after_first: self.quit_on_first,
            },
            groups: self.io.captures.group_count,
            scan_nul: !text && !prescan,
            direct: direct.as_ref(),
        };
        let take = Take {
            watch: Watch {
                nul: !text && !prescan,
                first_match: self.quit_on_first,
            },
            stage: limit.filter(|_| hold).map(ChunkStager::new),
            pass: Pass::default(),
            replay: false,
        };
        match self.search_chunks(&job, threads, take)? {
            Verdict::Done => {
                env.files.fetch_add(1, Ordering::Relaxed);
                feed.finish_split(len);
                Ok(true)
            }
            Verdict::Declined => Ok(false),
        }
    }

    /// How the workers write the matching lines themselves, when the printer lets them.
    fn direct_format(&mut self, prints: bool) -> Option<DirectFormat> {
        if !prints || self.mode != Mode::General {
            return None;
        }
        let prefix = self.printer.plain_chunk_prefix()?;
        Some(DirectFormat::new(prefix, self.plan))
    }

    /// Runs the passes over the chunks: all of them while the output is held back, and the
    /// rest, once the held output is out, with the output reported as it comes.
    fn search_chunks(
        &mut self,
        job: &Job<'_, E>,
        threads: usize,
        mut take: Take,
    ) -> Result<Verdict, SearchError> {
        let mut phase = self.run_pass(job, threads, &mut take)?;
        // A pass that ends in an overflow is followed by one that streams, and by one that
        // replays when a chunk was too large to format. Nothing else ends in an overflow.
        for _ in 0..2 {
            if phase != Phase::Overflow {
                break;
            }
            if take.stage.is_some() {
                if rest_has_nul(job.file, job.len, take.pass.next, threads)? {
                    return Ok(Verdict::Declined);
                }
                self.report_held(&mut take)?;
                take.watch.nul = false;
            }
            phase = if take.replay {
                let replayed = job.replayed();
                self.run_pass(&replayed, threads.min(REPLAY_THREADS), &mut take)?
            } else {
                self.run_pass(&job.streaming(), threads, &mut take)?
            };
        }
        assert_ne!(phase, Phase::Overflow);
        if phase != Phase::Finished {
            return Ok(Verdict::Declined);
        }
        self.report_held(&mut take)?;
        // A search that is sent back to the sequential loop counts nothing of its own.
        add_stats(&mut self.stats, &take.pass.totals);
        let direct = take.pass.direct_bytes;
        if direct > 0 && self.mode != Mode::InvertBulk {
            self.printer.account_direct_bytes(direct);
        }
        Ok(Verdict::Done)
    }

    /// Starts the workers on the chunks from `take.pass.next` and takes what they deliver.
    fn run_pass(
        &mut self,
        job: &Job<'_, E>,
        threads: usize,
        take: &mut Take,
    ) -> Result<Phase, SearchError> {
        let chunks = job.chunk_count();
        let first = take.pass.next;
        let workers = threads.min(chunks - first);
        let shared = Shared::new(first, chunks, workers + 2);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| work(job, &shared));
            }
            stop_when_done(&shared, || self.take_chunks(&shared, take))
        })
    }

    /// Takes the chunks in file order. Each is reported, or held back while the file's NUL
    /// check is open, and its counters are added up.
    fn take_chunks(&mut self, shared: &Shared, take: &mut Take) -> Result<Phase, SearchError> {
        while take.pass.next < shared.chunks {
            let Some(mut piece) = shared.take(take.pass.next) else {
                return Ok(Phase::Decline);
            };
            if let Some(phase) = Self::screen(&mut piece, take)? {
                return Ok(phase);
            }
            if piece.overflow {
                // Nothing of this chunk was taken: the next pass searches it again.
                take.replay = true;
                return Ok(Phase::Overflow);
            }
            let lines_before = take.pass.lines;
            take.pass.add(&piece);
            let Some(stage) = take.stage.as_mut() else {
                self.replay(&mut piece, lines_before)?;
                shared.recycle(piece);
                continue;
            };
            stage.keep(&mut piece);
            shared.recycle(piece);
            if stage.is_full() && take.pass.next < shared.chunks {
                return Ok(Phase::Overflow);
            }
        }
        Ok(Phase::Finished)
    }

    /// Checks a chunk before it is reported. A phase comes back when the pass must end: a
    /// chunk that fails sends a held-back search to the sequential loop, which meets the same
    /// failure after the output before it, and ends any other search with the error.
    fn screen(piece: &mut Piece, take: &Take) -> Result<Option<Phase>, SearchError> {
        if let Some(error) = piece.failure.take() {
            return if take.stage.is_some() {
                Ok(Some(Phase::Decline))
            } else {
                Err(error)
            };
        }
        let nul = take.watch.nul && piece.nul;
        let first_match = take.watch.first_match && piece.stats.matched_lines > 0;
        Ok((nul || first_match).then_some(Phase::Decline))
    }

    /// Passes on what the stager holds, in file order, and drops the stager.
    fn report_held(&mut self, take: &mut Take) -> Result<(), SearchError> {
        let Some(stage) = take.stage.take() else {
            return Ok(());
        };
        for mut bytes in stage.into_held() {
            self.pass_on(&mut bytes)?;
        }
        Ok(())
    }

    /// Passes bytes a worker wrote on to the sink, and clears `bytes`. Nothing is copied when
    /// the output buffer holds nothing that must go first.
    fn pass_on(&mut self, bytes: &mut Vec<u8>) -> Result<(), SearchError> {
        if !self.io.output.is_empty() {
            self.io.output.extend_from_slice(bytes);
            bytes.clear();
            return self.maybe_flush();
        }
        self.st.flushed_bytes += bytes.len() as u64;
        self.sink
            .flush_chunk(bytes)
            .map_err(SearchError::from_write)
    }

    /// Tells the printer what the worker saw, as the sequential loop would have.
    fn replay(&mut self, piece: &mut Piece, lines_before: u64) -> Result<(), SearchError> {
        if !piece.output.is_empty() {
            self.pass_on(&mut piece.output)?;
        }
        let body = piece.body();
        let rec = &piece.rec;
        for event in &rec.events {
            let start = event.start as usize;
            let spans = event.spans as usize;
            let slots = event.slots as usize;
            if self.plan.need_captures() {
                self.io.captures.clear();
                let kept = &rec.slots[slots..slots + event.slot_count as usize];
                self.io.captures.slots.extend_from_slice(kept);
            }
            let view = MatchLineView {
                line: &body[start..start + event.len as usize],
                line_number: NonZeroU64::new(lines_before + u64::from(event.number))
                    .filter(|_| event.number > 0),
                absolute_offset_bytes: FileOffset(piece.base + u64::from(event.start)),
                first_span: event.has_first.then_some(event.first),
                extra_spans: &rec.spans[spans..spans + event.span_count as usize],
                flags: event.flags,
            };
            self.printer
                .write_match_line(&view, &*self.io.captures, &mut *self.io.output);
            self.maybe_flush()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_of_a_file_decides_the_split_for_all_but_the_middle_sizes() {
        const MIB: u64 = 1024 * 1024;
        // (literal, quit_on_first, MiB) -> decided by size, or left to the probe.
        let cases = [
            (true, false, 2, Some(false)),
            (true, false, 7, Some(false)),
            (true, true, 7, Some(false)),
            (true, false, 8, Some(true)),
            (true, false, 500, Some(true)),
            (true, true, 8, None),
            (true, true, 500, None),
            (false, false, 2, None),
            (false, false, 3, None),
            (false, false, 4, Some(true)),
            (false, false, 20, Some(true)),
            (false, true, 3, None),
            (false, true, 4, None),
            (false, true, 500, None),
        ];
        for (literal, quit, mib, expected) in cases {
            assert_eq!(
                split_by_size(literal, quit, mib * MIB),
                expected,
                "literal {literal} quit {quit} {mib} MiB"
            );
        }
        assert_eq!(split_by_size(false, false, 4 * MIB - 1), None);
    }

    #[test]
    fn a_nul_in_any_range_from_a_chunk_on_is_found() {
        let path = std::env::temp_dir().join(format!("neog-split-nul-{}", std::process::id()));
        let mut data = vec![b'a'; 5 * CHUNK_BYTES + 17];
        std::fs::write(&path, &data).unwrap();
        let file = File::open(&path).unwrap();
        let len = data.len() as u64;
        assert!(!rest_has_nul(&file, len, 0, 3).unwrap());
        let last = data.len() - 1;
        data[last] = 0;
        std::fs::write(&path, &data).unwrap();
        let file = File::open(&path).unwrap();
        assert!(rest_has_nul(&file, len, 0, 3).unwrap());
        assert!(rest_has_nul(&file, len, 5, 3).unwrap(), "the last chunk");
        data[last] = b'a';
        data[CHUNK_BYTES + 5] = 0;
        std::fs::write(&path, &data).unwrap();
        let file = File::open(&path).unwrap();
        assert!(rest_has_nul(&file, len, 1, 4).unwrap());
        assert!(
            !rest_has_nul(&file, len, 2, 4).unwrap(),
            "chunk 1 is not read"
        );
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_panic_on_the_searching_thread_releases_the_workers() {
        let (done, finished) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let shared = Shared::new(0, 100, 2);
            std::thread::scope(|scope| {
                for _ in 0..3 {
                    // A worker that never publishes fills the window, then waits on `space`.
                    scope.spawn(|| while shared.claim().is_some() {});
                }
                let outcome = std::panic::catch_unwind(|| {
                    stop_when_done(&shared, || panic!("the printer failed"));
                });
                assert!(outcome.is_err());
            });
            done.send(()).unwrap();
        });
        let timeout = std::time::Duration::from_secs(20);
        assert!(finished.recv_timeout(timeout).is_ok(), "the workers hang");
    }
}
