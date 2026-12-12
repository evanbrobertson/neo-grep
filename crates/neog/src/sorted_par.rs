//! `--sort` on many threads: the walk runs in sort order on one thread and hands each file to a
//! pool of workers, and the results are settled in walk order.
//!
//! A worker searches into a buffer of its own. The result goes into a reorder map keyed by the
//! file's place in the walk, and whichever worker completes the file the run waits for settles
//! it and every finished file after it: it writes the bytes, reports the diagnostics the walk
//! raised before the file, and updates the statistics and the exit status. The output, the
//! errors, and the exit status are therefore those of a single thread searching in sort order.
//!
//! Memory stays bounded. The walk runs at most `window` files ahead of the oldest unsettled
//! one, and a file whose output outgrows [`BUFFER_LIMIT_BYTES`] waits for its turn and then
//! writes straight to stdout. The two cannot deadlock: files go to workers in walk order, so
//! the oldest unsettled file is always held by a worker that can finish it.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use neog_common::limits::MAX_WORKERS;
use neog_common::{Diagnostic, OutputSink, SearchTarget, SortField, WalkConfig, WalkControl};
use neog_search::SearchError;
use neog_walk::Held;

use crate::sink::{StdoutSink, lock};
use crate::worker::{Searched, Shared, Worker};

/// `rg` runs at most this many threads when `-j` does not say.
const DEFAULT_THREADS_MAX: usize = 12;

/// A file's output waits in memory until it grows this large.
const BUFFER_LIMIT_BYTES: usize = 1024 * 1024;

/// The walk runs at most this many files per worker ahead of the oldest unsettled file.
const WINDOW_PER_WORKER: u64 = 4;
const WINDOW_MIN: u64 = 32;
const WINDOW_MAX: u64 = 128;

/// A file the walk found, waiting for a worker.
struct Item {
    seq: u64,
    path: PathBuf,
    explicit: bool,
    /// Diagnostics the walk raised since the previous file.
    held: Vec<Diagnostic>,
}

/// A searched file, waiting to be settled.
struct Done {
    path: PathBuf,
    held: Vec<Diagnostic>,
    bytes: Vec<u8>,
    searched: Searched,
}

#[derive(Default)]
struct State {
    queue: VecDeque<Item>,
    done: BTreeMap<u64, Done>,
    /// Every file below this place in the walk is settled.
    settled: u64,
    produced: u64,
    /// The walk is over.
    closed: bool,
    /// A worker is settling files.
    draining: bool,
    /// Workers that hold no file.
    free: usize,
    spawned: usize,
    /// Bytes that files with a failed search printed, owed to the next file that succeeds.
    carry: u64,
    /// Diagnostics the walk raised after its last file.
    trailing: Vec<Diagnostic>,
}

enum Submitted {
    Stopped,
    Queued,
    /// The file is queued, and a worker should be started for it.
    Grow,
}

struct Pipeline<'s, 'a> {
    shared: &'s Shared<'a>,
    state: Mutex<State>,
    /// Signals a queued file or the end of the walk.
    work: Condvar,
    /// Signals that the settled place moved or the run stopped.
    progress: Condvar,
    window: u64,
    max_workers: usize,
}

fn wait<'g>(condvar: &Condvar, guard: MutexGuard<'g, State>) -> MutexGuard<'g, State> {
    condvar.wait(guard).unwrap_or_else(PoisonError::into_inner)
}

impl<'s, 'a> Pipeline<'s, 'a> {
    fn new(shared: &'s Shared<'a>, max_workers: usize) -> Self {
        assert!((2..=MAX_WORKERS).contains(&max_workers));
        let window = (max_workers as u64 * WINDOW_PER_WORKER).clamp(WINDOW_MIN, WINDOW_MAX);
        Self {
            shared,
            state: Mutex::new(State::default()),
            work: Condvar::new(),
            progress: Condvar::new(),
            window,
            max_workers,
        }
    }

    /// Wakes every thread so it sees that the run stopped.
    fn wake_all(&self) {
        drop(lock(&self.state));
        self.work.notify_all();
        self.progress.notify_all();
    }

    /// Queues the next file of the walk, once it is within the window.
    fn submit(&self, path: PathBuf, explicit: bool, held: Vec<Diagnostic>) -> Submitted {
        let mut state = lock(&self.state);
        while !self.shared.is_stopped() && state.produced >= state.settled + self.window {
            state = wait(&self.progress, state);
        }
        if self.shared.is_stopped() {
            return Submitted::Stopped;
        }
        let seq = state.produced;
        state.produced += 1;
        state.queue.push_back(Item {
            seq,
            path,
            explicit,
            held,
        });
        let grow = state.queue.len() > state.free && state.spawned < self.max_workers;
        if grow {
            state.spawned += 1;
            state.free += 1;
        }
        drop(state);
        self.work.notify_one();
        if grow {
            Submitted::Grow
        } else {
            Submitted::Queued
        }
    }

    /// Ends the walk. `trailing` holds what it raised after its last file.
    fn close(&self, trailing: Vec<Diagnostic>) {
        let mut state = lock(&self.state);
        state.closed = true;
        state.trailing = trailing;
        drop(state);
        self.work.notify_all();
    }

    /// The next file for a worker, or `None` when there is no more work.
    fn take(&self) -> Option<Item> {
        let mut state = lock(&self.state);
        loop {
            if self.shared.is_stopped() {
                return None;
            }
            if let Some(item) = state.queue.pop_front() {
                assert!(state.free > 0, "a worker that takes a file was free");
                state.free -= 1;
                return Some(item);
            }
            if state.closed {
                return None;
            }
            state = wait(&self.work, state);
        }
    }

    /// Blocks until every earlier file is settled. Fails when the run stops first.
    fn wait_turn(&self, seq: u64) -> io::Result<()> {
        let mut state = lock(&self.state);
        loop {
            if self.shared.is_stopped() {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            if state.settled == seq {
                return Ok(());
            }
            assert!(state.settled < seq, "a file waits only for earlier ones");
            state = wait(&self.progress, state);
        }
    }

    /// Takes in a searched file and settles every file that is ready, if no one else is.
    fn complete(&self, seq: u64, done: Done) {
        let mut state = lock(&self.state);
        state.free += 1;
        if self.shared.is_stopped() {
            return;
        }
        state.done.insert(seq, done);
        if !state.draining {
            state.draining = true;
            self.drain(state);
        }
    }

    /// Settles files in walk order for as long as the next one is ready.
    fn drain<'b>(&'b self, mut state: MutexGuard<'b, State>) {
        loop {
            let place = state.settled;
            let Some(done) = state.done.remove(&place) else {
                state.draining = false;
                return;
            };
            let mut carry = state.carry;
            drop(state);
            let control = self.settle(done, &mut carry);
            state = lock(&self.state);
            state.carry = carry;
            state.settled += 1;
            self.progress.notify_all();
            if control == WalkControl::Quit {
                state.queue.clear();
                state.done.clear();
                state.draining = false;
                drop(state);
                self.wake_all();
                return;
            }
        }
    }

    fn settle(&self, done: Done, carry: &mut u64) -> WalkControl {
        let shared = self.shared;
        let Done {
            path,
            held,
            mut bytes,
            mut searched,
        } = done;
        for diagnostic in &held {
            shared.errors.report(diagnostic);
        }
        if !bytes.is_empty() {
            let written = StdoutSink::new(&shared.output).finish_file(&mut bytes);
            if let Err(error) = written {
                searched.result = Err(SearchError::from_write(error));
            }
        }
        shared.settle_ordered(searched, Some(&path), carry)
    }

    /// One worker thread: searches files until the walk is over.
    fn work(&self) {
        let _abort = AbortOnPanic(self);
        let mut worker = Worker::new(self.shared, BufferSink::new(self));
        while let Some(item) = self.take() {
            let Item {
                seq,
                path,
                explicit,
                held,
            } = item;
            worker.sink_mut().begin(seq);
            let target = if explicit {
                SearchTarget::explicit(&path)
            } else {
                SearchTarget::walked(&path, None)
            };
            let searched = worker.search_apart(target);
            let bytes = worker.sink_mut().finish();
            self.complete(
                seq,
                Done {
                    path,
                    held,
                    bytes,
                    searched,
                },
            );
        }
    }

    /// After every thread is done: reports what the walk raised after its last file.
    fn finish(&self) {
        let mut state = lock(&self.state);
        if self.shared.is_stopped() {
            return;
        }
        assert!(state.closed && state.queue.is_empty() && state.done.is_empty());
        assert_eq!(state.settled, state.produced, "every file is settled");
        let trailing = std::mem::take(&mut state.trailing);
        drop(state);
        for diagnostic in &trailing {
            self.shared.errors.report(diagnostic);
        }
    }
}

/// Stops the run if a thread panics, so no other thread waits for it for ever.
struct AbortOnPanic<'p, 's, 'a>(&'p Pipeline<'s, 'a>);

impl Drop for AbortOnPanic<'_, '_, '_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0
                .shared
                .stop
                .store(true, std::sync::atomic::Ordering::Relaxed);
            self.0.wake_all();
        }
    }
}

/// A worker's sink: output waits in memory for its turn, unless it grows large.
struct BufferSink<'p, 's, 'a> {
    pipe: &'p Pipeline<'s, 'a>,
    seq: u64,
    bytes: Vec<u8>,
    /// Set once the file writes straight to stdout.
    direct: Option<StdoutSink<'s>>,
}

impl<'p, 's, 'a> BufferSink<'p, 's, 'a> {
    fn new(pipe: &'p Pipeline<'s, 'a>) -> Self {
        Self {
            pipe,
            seq: 0,
            bytes: Vec::new(),
            direct: None,
        }
    }

    /// Starts the file at place `seq`.
    fn begin(&mut self, seq: u64) {
        self.seq = seq;
        self.bytes.clear();
        self.direct = None;
    }

    /// What the file wrote and did not stream.
    fn finish(&mut self) -> Vec<u8> {
        self.direct = None;
        std::mem::take(&mut self.bytes)
    }

    /// Waits for the turn of the file, then writes what it holds to stdout and keeps writing.
    fn stream(&mut self) -> io::Result<()> {
        self.pipe.wait_turn(self.seq)?;
        let mut direct = StdoutSink::new(&self.pipe.shared.output);
        direct.flush_chunk(&mut self.bytes)?;
        self.direct = Some(direct);
        Ok(())
    }
}

impl OutputSink for BufferSink<'_, '_, '_> {
    fn flush_chunk(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        if let Some(direct) = self.direct.as_mut() {
            return direct.flush_chunk(out);
        }
        self.bytes.extend_from_slice(out);
        out.clear();
        if self.bytes.len() >= BUFFER_LIMIT_BYTES {
            self.stream()?;
        }
        Ok(())
    }

    fn finish_file(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        if let Some(mut direct) = self.direct.take() {
            return direct.finish_file(out);
        }
        self.bytes.extend_from_slice(out);
        out.clear();
        Ok(())
    }
}

/// The thread count from a command line and `RIPGREP_THREADS`, or `None` for the default. The
/// parsed configuration cannot say: sorting sets it to one thread. A config file's `-j` is not
/// seen here.
fn requested_threads(args: impl Iterator<Item = OsString>, env: Option<OsString>) -> Option<usize> {
    let number = |text: &str| text.trim().parse::<usize>().ok().filter(|&count| count > 0);
    let mut found = env.and_then(|text| number(&text.to_string_lossy()));
    let mut args = args.map(|arg| arg.to_string_lossy().into_owned());
    while let Some(arg) = args.next() {
        let value = if arg == "--" {
            break;
        } else if let Some(rest) = arg.strip_prefix("--threads") {
            match rest.strip_prefix('=') {
                Some(value) => Some(value.to_owned()),
                None if rest.is_empty() => args.next(),
                None => continue,
            }
        } else if arg.starts_with("--") {
            continue;
        } else if arg.starts_with('-') && arg.len() > 1 {
            let Some((_, rest)) = arg.split_once('j') else {
                continue;
            };
            if rest.is_empty() {
                args.next()
            } else {
                Some(rest.to_owned())
            }
        } else {
            continue;
        };
        if let Some(count) = value.as_deref().and_then(number) {
            found = Some(count);
        }
    }
    found
}

/// The thread count the process was started with, if it said.
pub fn requested_threads_of_process() -> Option<usize> {
    let env = std::env::var_os("RIPGREP_THREADS");
    requested_threads(std::env::args_os().skip(1), env)
}

/// How many threads search a `--sort` run: 1 means the walk searches the files itself. `asked`
/// is the thread count the user gave.
pub fn workers_for(shared: &Shared<'_>, walk: &WalkConfig, asked: Option<usize>) -> usize {
    let one_file = walk.in_files.is_empty() && walk.paths.len() == 1 && !walk.paths[0].is_dir();
    // `-q` stops at the first match, so a single thread is as fast and its errors are exact.
    if walk.sort.field == SortField::None || shared.quiet || walk.files_only || one_file {
        return 1;
    }
    let available = std::thread::available_parallelism().map_or(1, usize::from);
    asked
        .unwrap_or_else(|| available.min(DEFAULT_THREADS_MAX))
        .clamp(1, MAX_WORKERS)
}

/// Walks in sort order and searches the files on `workers` threads.
pub fn run(shared: &Shared<'_>, walk: &WalkConfig, workers: usize) {
    let pipe = Pipeline::new(shared, workers);
    let held = Held::new();
    // The workers open the files, so the walk does not.
    let cfg = WalkConfig {
        preopen_files: false,
        ..walk.clone()
    };
    std::thread::scope(|scope| {
        let _abort = AbortOnPanic(&pipe);
        let visit = |(): &mut (), target: SearchTarget<'_>| {
            let Some(path) = target.path else {
                return WalkControl::Continue;
            };
            match pipe.submit(path.to_path_buf(), target.is_explicit, held.take()) {
                Submitted::Stopped => WalkControl::Quit,
                Submitted::Queued => WalkControl::Continue,
                Submitted::Grow => {
                    scope.spawn(|| pipe.work());
                    WalkControl::Continue
                }
            }
        };
        neog_walk::walk_held(&cfg, &held, shared.errors, |_| (), visit);
        pipe.close(held.take());
    });
    pipe.finish();
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::io::Write;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Instant;

    use neog_common::ErrorSink;
    use neog_flags::{CliEnv, parse_args};

    use super::*;
    use crate::search::run_with;

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Capture {
        fn bytes(&self) -> Vec<u8> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    /// Runs `neog <flags> needle <root> <root>/missing` with `threads` and returns the exit
    /// status, stdout, and stderr.
    fn search(root: &Path, flags: &[&str], threads: usize) -> (u8, Vec<u8>, Vec<u8>) {
        let (out, err) = (Capture::default(), Capture::default());
        let errors = ErrorSink::with_writer(false, Box::new(err.clone()));
        let root_text = root.to_string_lossy().into_owned();
        let missing = format!("{root_text}/missing");
        let mut all = vec!["--sort", "path"];
        all.extend(flags);
        all.extend(["needle", &root_text, &missing]);
        let parsed = parse_args(&args(&all), &CliEnv::default(), &errors).expect("flags parse");
        let stdout: crate::sink::StdoutWriter = Box::new(out.clone());
        let code = run_with(parsed, &errors, Instant::now(), (stdout, Some(threads)));
        (code, out.bytes(), err.bytes())
    }

    /// Six directories of files, one of them past the buffer limit, and an unreadable file.
    fn tree(name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let root =
            std::env::temp_dir().join(format!("neog_sorted_par_{name}_{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        for dir in 0..6 {
            let path = root.join(format!("d{dir}/sub"));
            std::fs::create_dir_all(&path).expect("create directory");
            for file in 0..40 {
                let text = if file % 3 == 0 {
                    "none\nhere\n"
                } else {
                    "a\nneedle\nb needle\n"
                };
                std::fs::write(root.join(format!("d{dir}/f{file:02}.txt")), text).expect("write");
                std::fs::write(path.join(format!("g{file:02}.txt")), "needle\n").expect("write");
            }
        }
        let mut big = String::new();
        for line in 0..40_000 {
            writeln!(big, "needle line {line} {:->40}", "").expect("write to a string");
        }
        assert!(big.len() > 2 * BUFFER_LIMIT_BYTES);
        std::fs::write(root.join("d3/f20.txt"), big).expect("write big file");
        let locked = root.join("d4/f10.txt");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        root
    }

    #[test]
    fn many_threads_print_what_one_thread_prints() {
        let root = tree("parity");
        let cases: [&[&str]; 6] = [
            &[],
            &["-c"],
            &["-l"],
            &["--files-without-match"],
            &["-n", "-C1", "--heading"],
            &["--sortr", "path"],
        ];
        for flags in cases {
            let one = search(&root, flags, 1);
            let many = search(&root, flags, 4);
            assert_eq!(one.0, many.0, "exit status of {flags:?}");
            assert!(one.1 == many.1, "stdout of {flags:?}");
            assert_eq!(
                String::from_utf8_lossy(&one.2),
                String::from_utf8_lossy(&many.2),
                "stderr of {flags:?}"
            );
            assert!(!one.1.is_empty());
        }
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_thread_count_comes_from_the_last_flag_or_the_environment() {
        let asked = |list: &[&str], env: Option<&str>| {
            requested_threads(args(list).into_iter(), env.map(OsString::from))
        };
        assert_eq!(asked(&["x"], None), None);
        assert_eq!(asked(&["-j3", "x"], None), Some(3));
        assert_eq!(asked(&["-j", "5", "x"], None), Some(5));
        assert_eq!(asked(&["-nj2", "x"], None), Some(2));
        assert_eq!(asked(&["--threads=7", "x"], None), Some(7));
        assert_eq!(asked(&["--threads", "8", "x"], None), Some(8));
        assert_eq!(asked(&["-j2", "-j1"], Some("6")), Some(1));
        assert_eq!(asked(&["x"], Some("6")), Some(6));
        assert_eq!(asked(&["-j0", "x"], None), None, "0 means the default");
        assert_eq!(asked(&["--json", "x"], None), None);
        assert_eq!(asked(&["--", "-j4"], None), None);
    }
}
