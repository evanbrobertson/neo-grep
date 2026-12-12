//! Searching one large regular file on several threads.
//!
//! Workers `pread` line-aligned chunks and search them in parallel (`chunk`). The searching
//! thread takes the chunks in file order and replays what each worker recorded into the real
//! printer, so the printer sees exactly the calls of a sequential search, with line numbers
//! from a running count of the terminators in the chunks before. Neither `PrinterSink` nor
//! `OutputSink` changes, and the printer never leaves the searching thread.
//!
//! The windows the sequential loop sniffs for NUL, and where it stops after a match, depend
//! on the lines before them, which a chunk does not know. So a search whose result would
//! depend on that never starts here. A file that holds a NUL is searched sequentially: a
//! search that prints lines first reads the whole file for NUL in parallel, and a counting or
//! existence search watches the chunks as it takes them and falls back before it has told the
//! printer anything. `-l` and `-q` fall back at their first match for the same reason: the
//! bytes searched they report end at a sequential window.

use std::fs::File;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use memchr::{memchr, memrchr};
use neog_common::{BinaryMode, FileOffset, FileStats, MatchLineView, OutputSink, PrinterSink};
use neog_regex::{CompiledEngine, EngineOps, SearchEngine};
use std::time::Instant;

use crate::chunk::{CHUNK_BYTES, Caps, Job, Piece};
use crate::core::Core;
use crate::error::SearchError;
use crate::feed::Feed;
use crate::lines::{count_terminators, line_end_after};
use crate::prefetch::read_full_at;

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
/// split probe is off, which forces every file the settings allow.
const LITERAL_MIN_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// The probe times a pass over the first read this many times and keeps the fastest.
const PROBE_PASSES: usize = 2;

/// A pass over the 256 KiB of the first read that takes at least this long is a search slower
/// than 8 GB/s, which is about what reading the file costs.
const PROBE_COSTLY_NANOS: u128 = 32_000;

/// Most threads that split one file, so the chunks in flight stay a few MiB.
const MAX_THREADS: usize = 8;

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
    fn new(chunks: usize, window: usize) -> Self {
        assert!(window > 0 && chunks > 0);
        Self {
            queue: Mutex::new(Queue {
                next_claim: 0,
                next_take: 0,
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

/// True when some chunk-sized range of `file` holds a NUL. Several threads read the ranges.
fn prescan_has_nul(file: &File, len: u64, threads: usize) -> Result<bool, SearchError> {
    let chunks = usize::try_from(len.div_ceil(CHUNK_BYTES as u64)).unwrap_or(usize::MAX);
    let found = AtomicBool::new(false);
    let flag = &found;
    let results: Vec<std::io::Result<()>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|first| {
                scope.spawn(move || scan_stride(file, (first, threads, chunks), len, flag))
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
    /// not for a literal search on a file below `LITERAL_MIN_FILE_BYTES`, otherwise when the
    /// probe of `first` finds the search slow.
    fn worth_splitting(&mut self, first: &[u8], len: u64, env: SplitEnv<'_>) -> bool {
        let literal = matches!(
            env.compiled.engine(),
            SearchEngine::SingleLiteral(_)
                | SearchEngine::AsciiCaseInsensitiveLiteral(_)
                | SearchEngine::MultiLiteral(_)
        );
        if literal && len < LITERAL_MIN_FILE_BYTES {
            return false;
        }
        self.looks_costly(first)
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
        if !text && prints && prescan_has_nul(file, len, threads)? {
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
            scan_nul: !text && !prints,
        };
        let watch = Watch {
            nul: job.scan_nul,
            first_match: self.quit_on_first,
        };
        let verdict = self.search_chunks(&job, threads, watch)?;
        match verdict {
            Verdict::Done => {
                env.files.fetch_add(1, Ordering::Relaxed);
                feed.finish_split(len);
                Ok(true)
            }
            Verdict::Declined => Ok(false),
        }
    }

    fn search_chunks(
        &mut self,
        job: &Job<'_, E>,
        threads: usize,
        watch: Watch,
    ) -> Result<Verdict, SearchError> {
        let chunks = job.chunk_count();
        let workers = threads.min(chunks);
        let shared = Shared::new(chunks, workers + 2);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| work(job, &shared));
            }
            stop_when_done(&shared, || self.take_chunks(&shared, watch))
        })
    }

    /// Takes the chunks in file order, reports each, and adds up the counters.
    fn take_chunks(&mut self, shared: &Shared, watch: Watch) -> Result<Verdict, SearchError> {
        let mut lines_before = 0_u64;
        let mut totals = FileStats::default();
        for index in 0..shared.chunks {
            let Some(mut piece) = shared.take(index) else {
                return Ok(Verdict::Declined);
            };
            let step = self.accept(&mut piece, lines_before, watch);
            lines_before += piece.lines;
            add_stats(&mut totals, &piece.stats);
            shared.recycle(piece);
            if !step? {
                return Ok(Verdict::Declined);
            }
        }
        // A search that is sent back to the sequential loop counts nothing of its own.
        add_stats(&mut self.stats, &totals);
        Ok(Verdict::Done)
    }

    /// Reports one chunk. Returns false when the sequential loop must take over.
    fn accept(
        &mut self,
        piece: &mut Piece,
        lines_before: u64,
        watch: Watch,
    ) -> Result<bool, SearchError> {
        if let Some(error) = piece.failure.take() {
            return Err(error);
        }
        let stats = piece.stats;
        if (watch.nul && piece.nul) || (watch.first_match && stats.matched_lines > 0) {
            return Ok(false);
        }
        self.replay(piece, lines_before)?;
        Ok(true)
    }

    /// Tells the printer what the worker saw, as the sequential loop would have.
    fn replay(&mut self, piece: &Piece, lines_before: u64) -> Result<(), SearchError> {
        if !piece.output.is_empty() {
            self.io.output.extend_from_slice(&piece.output);
            self.maybe_flush()?;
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
    fn a_nul_in_any_range_is_found() {
        let path = std::env::temp_dir().join(format!("neog-split-nul-{}", std::process::id()));
        let mut data = vec![b'a'; 5 * CHUNK_BYTES + 17];
        std::fs::write(&path, &data).unwrap();
        let file = File::open(&path).unwrap();
        let len = data.len() as u64;
        assert!(!prescan_has_nul(&file, len, 3).unwrap());
        let last = data.len() - 1;
        data[last] = 0;
        std::fs::write(&path, &data).unwrap();
        let file = File::open(&path).unwrap();
        assert!(prescan_has_nul(&file, len, 3).unwrap());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_panic_on_the_searching_thread_releases_the_workers() {
        let (done, finished) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let shared = Shared::new(100, 2);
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
