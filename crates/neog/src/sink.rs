//! Where output bytes go: the writers behind `OutputSink` for one thread and for many.
//!
//! Stdout is written without a second layer of buffering. The search loop already fills a
//! 1 MiB buffer per worker and hands it over in large chunks, so one `write` per chunk is the
//! cheapest shape. A worker whose files each print a line or two (`-l`, `-c`) would pay a lock
//! and a `write` per file, so a batching sink collects the output of small files and writes it
//! in blocks.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use neog_common::OutputSink;
use neog_common::limits::{
    SINK_BATCH_BYTES, SINK_BATCH_MAX_AGE_MS, SINK_HOLD_BYTES, SINK_HOLD_RETAIN_BYTES,
};

/// The writer behind stdout. Boxed so the binary compiles on targets without raw descriptors.
pub type StdoutWriter = Box<dyn Write + Send>;

/// An unbuffered writer on the process's stdout.
pub fn open_stdout() -> StdoutWriter {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        if let Ok(descriptor) = io::stdout().as_fd().try_clone_to_owned() {
            return Box::new(std::fs::File::from(descriptor));
        }
    }
    Box::new(io::stdout())
}

/// Writes all of `out` to `writer` and empties it, so the buffer is ready for the next chunk.
pub fn drain(writer: &mut dyn Write, out: &mut Vec<u8>) -> io::Result<()> {
    if out.is_empty() {
        return Ok(());
    }
    writer.write_all(out)?;
    writer.flush()?;
    out.clear();
    assert!(out.is_empty());
    Ok(())
}

/// Locks `mutex`, ignoring poison: a panicked worker leaves nothing half-written that a
/// reader could mistake for valid output.
pub fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The state behind the stdout lock.
struct Inner {
    writer: StdoutWriter,
    /// Some file already printed, so the next one starts with the file separator.
    printed: bool,
    /// A write failed. Every later writer drops its output instead of failing again, so the
    /// run reports one error.
    failed: bool,
}

impl Inner {
    /// Writes `head` and `body`, flushes, and remembers a failure. After a failure it writes
    /// nothing and reports nothing: the run has reported the error already.
    fn put(&mut self, head: &[u8], body: &[u8]) -> io::Result<()> {
        if self.failed {
            return Ok(());
        }
        let written = self
            .writer
            .write_all(head)
            .and_then(|()| self.writer.write_all(body))
            .and_then(|()| self.writer.flush());
        self.failed |= written.is_err();
        written
    }
}

/// Stdout, shared by every worker.
///
/// The printers do not write the separator between files themselves: with one printer per
/// worker none of them can know what the others printed. The output writes it, once, before
/// the output of a file when an earlier file printed, as `rg` does.
pub struct Output {
    inner: Mutex<Inner>,
    separator: Option<Vec<u8>>,
}

impl Output {
    pub fn new(writer: StdoutWriter, separator: Option<Vec<u8>>) -> Self {
        assert!(separator.as_ref().is_none_or(|bytes| !bytes.is_empty()));
        Self {
            inner: Mutex::new(Inner {
                writer,
                printed: false,
                failed: false,
            }),
            separator,
        }
    }

    /// Writes `bytes` outside any file, such as the `--stats` block.
    pub fn write_footer(&self, out: &mut Vec<u8>) -> io::Result<()> {
        drain(&mut *lock(&self.inner).writer, out)
    }
}

/// The sink of one worker.
///
/// A file whose output fits in one buffer takes the stdout lock once, in `finish_file`. A file
/// that fills the buffer takes the lock at its first `flush_chunk` and keeps it until
/// `finish_file`, so the chunks of one file are never split by another worker's output. A
/// single-threaded run takes the same path; its lock is never contended.
///
/// A batching sink, which only runs with several threads and a pipe or file behind stdout,
/// keeps the output of small files in `pending` and takes the lock once per
/// [`SINK_BATCH_BYTES`] or [`SINK_BATCH_MAX_AGE_MS`], whichever comes first. The age bound
/// keeps a slow trickle of matches from waiting for company: a consumer sees the first lines
/// soon, and a closed pipe stops the run soon. The worker checks the age when it finishes a
/// file, so a batch can wait longer while the worker is inside one large file. The files of
/// one worker stay in order and the separator goes between them, so the bytes are those of one
/// write per file. `flush_pending` writes what remains, and the worker calls it when it is
/// done.
///
/// A batching sink also keeps the output of a larger file in `held`, up to
/// [`SINK_HOLD_BYTES`], instead of taking the lock at the file's first full buffer. The lock
/// then covers one write at the end of the file, not the search of the rest of it. A file whose
/// output outgrows the limit takes the lock and streams as an unbatched sink does.
pub struct StdoutSink<'a> {
    output: &'a Output,
    guard: Option<MutexGuard<'a, Inner>>,
    batch: bool,
    pending: Vec<u8>,
    /// Output of the file in progress that has not taken the lock. Empty while `guard` is set.
    held: Vec<u8>,
    /// Bytes `held` may grow to. 0 when the sink does not batch.
    hold_limit: usize,
    /// When `pending` last went from empty to non-empty.
    pending_since: Instant,
    /// How long `pending` may wait for more files.
    max_age: Duration,
    /// The file the worker is searching, and the first file of `pending`.
    current: PathBuf,
    first: PathBuf,
    /// The first file of the batch that failed to write, until the worker takes it.
    failed_file: Option<PathBuf>,
}

impl<'a> StdoutSink<'a> {
    pub fn new(output: &'a Output, batch: bool) -> Self {
        Self {
            output,
            guard: None,
            batch,
            pending: Vec::new(),
            held: Vec::new(),
            hold_limit: if batch { SINK_HOLD_BYTES } else { 0 },
            pending_since: Instant::now(),
            max_age: Duration::from_millis(SINK_BATCH_MAX_AGE_MS),
            current: PathBuf::new(),
            first: PathBuf::new(),
            failed_file: None,
        }
    }

    /// Like `new`, with another bound on how long a batch waits.
    #[cfg(test)]
    fn with_max_age(mut self, max_age: Duration) -> Self {
        self.max_age = max_age;
        self
    }

    /// True when the batch has waited as long as it may.
    fn pending_is_old(&self) -> bool {
        !self.pending.is_empty() && self.pending_since.elapsed() >= self.max_age
    }

    /// Like `new`, with a smaller limit on the output a file may hold.
    #[cfg(test)]
    fn with_hold_limit(mut self, bytes: usize) -> Self {
        self.hold_limit = bytes;
        self
    }

    /// True while this sink holds the stdout lock between two chunks of one file.
    pub fn holds_lock(&self) -> bool {
        self.guard.is_some()
    }

    /// Takes the lock for a new file, writes what the batch holds, and writes the separator
    /// that goes before the file.
    fn begin_write(&mut self) -> io::Result<()> {
        assert!(self.guard.is_none());
        let output = self.output;
        let mut guard = lock(&output.inner);
        if !self.pending.is_empty() {
            self.write_pending(&mut guard)?;
        }
        if let (true, Some(separator)) = (guard.printed, &output.separator) {
            guard.put(separator, &[])?;
        }
        self.guard = Some(guard);
        Ok(())
    }

    /// Writes the batch behind the separator that follows the last file printed, and empties
    /// it even when the write fails, so nothing is written twice. After a failed write the
    /// batch is dropped: the run has reported the failure already. The failure is blamed on the
    /// first file of the batch, as the earliest file that could not be written.
    fn write_pending(&mut self, guard: &mut Inner) -> io::Result<()> {
        assert!(!self.pending.is_empty());
        let separator = match (guard.printed, &self.output.separator) {
            (true, Some(separator)) => separator.as_slice(),
            _ => &[],
        };
        let written = guard.put(separator, &self.pending);
        guard.printed = true;
        self.pending.clear();
        if written.is_err() {
            self.failed_file = Some(self.first.clone());
        }
        written
    }

    /// Writes what the file holds and `out`, taking the lock first and writing the file
    /// separator if this is the first output of the file and another file printed before it.
    fn write(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        assert!(
            !out.is_empty() || !self.held.is_empty(),
            "an empty chunk takes no lock"
        );
        if self.guard.is_none() {
            if let Err(error) = self.begin_write() {
                self.release_held();
                return Err(error);
            }
        }
        let Some(guard) = self.guard.as_mut() else {
            return Ok(());
        };
        guard.printed = true;
        let written = guard.put(&self.held, out);
        self.release_held();
        if written.is_ok() {
            out.clear();
        }
        written
    }

    /// Empties `held` after it was written or dropped, and gives a large allocation back.
    fn release_held(&mut self) {
        self.held.clear();
        if self.held.capacity() > SINK_HOLD_RETAIN_BYTES {
            self.held = Vec::new();
        }
    }

    /// Keeps `out`, part of the file in progress, in memory. The caller checked that it fits.
    fn hold(&mut self, out: &mut Vec<u8>) {
        let need = self.held.len() + out.len();
        assert!(need <= self.hold_limit && self.guard.is_none());
        if need > self.held.capacity() {
            // Doubling, but never past the limit, so the allocation stays within it.
            let target = need.max(self.held.capacity().saturating_mul(2));
            self.held
                .reserve_exact(target.min(self.hold_limit) - self.held.len());
        }
        self.held.extend_from_slice(out);
        out.clear();
    }

    /// Moves a small file's output into the batch.
    fn batch_file(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        assert!(out.len() < SINK_BATCH_BYTES && self.guard.is_none());
        if self.pending.capacity() == 0 {
            // The batch is flushed at `SINK_BATCH_BYTES`, so it never holds more than twice that.
            self.pending.reserve_exact(2 * SINK_BATCH_BYTES);
        }
        let was_empty = self.pending.is_empty();
        match (was_empty, &self.output.separator) {
            (true, _) => {
                self.pending_since = Instant::now();
                std::mem::swap(&mut self.first, &mut self.current);
            }
            (false, Some(separator)) => self.pending.extend_from_slice(separator),
            (false, None) => {}
        }
        self.pending.extend_from_slice(out);
        out.clear();
        if self.pending.len() >= SINK_BATCH_BYTES || (!was_empty && self.pending_is_old()) {
            return self.flush_pending();
        }
        Ok(())
    }
}

impl OutputSink for StdoutSink<'_> {
    fn flush_chunk(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        if out.is_empty() {
            return Ok(());
        }
        if self.guard.is_none() && self.held.len() + out.len() <= self.hold_limit {
            self.hold(out);
            return Ok(());
        }
        self.write(out)
    }

    fn finish_file(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        let written = if out.is_empty() && self.held.is_empty() {
            if self.guard.is_none() && self.pending_is_old() {
                return self.flush_pending();
            }
            Ok(())
        } else if self.batch
            && self.guard.is_none()
            && self.held.is_empty()
            && out.len() < SINK_BATCH_BYTES
        {
            return self.batch_file(out);
        } else {
            self.write(out)
        };
        self.guard = None;
        assert!(!self.holds_lock(), "a file never outlives its lock");
        written
    }

    fn begin_file(&mut self, path: Option<&Path>) {
        if !self.batch {
            return;
        }
        // Reuses the buffer, so a worker allocates once.
        let name = self.current.as_mut_os_string();
        name.clear();
        if let Some(path) = path {
            name.push(path.as_os_str());
        }
    }

    fn take_failed_file(&mut self) -> Option<PathBuf> {
        self.failed_file.take()
    }

    fn flush_pending(&mut self) -> io::Result<()> {
        self.release_held();
        if self.pending.is_empty() {
            return Ok(());
        }
        assert!(self.guard.is_none(), "a batch is flushed between files");
        let mut guard = lock(&self.output.inner);
        self.write_pending(&mut guard)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            lock(&self.0).extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn output(separator: Option<&[u8]>) -> (Output, Capture) {
        let capture = Capture::default();
        let output = Output::new(Box::new(capture.clone()), separator.map(<[u8]>::to_vec));
        (output, capture)
    }

    #[test]
    fn a_sink_empties_the_buffer_it_is_given() {
        let (output, capture) = output(None);
        let mut sink = StdoutSink::new(&output, false);
        let mut out = b"one\n".to_vec();
        sink.flush_chunk(&mut out).unwrap();
        assert!(out.is_empty());
        out.extend_from_slice(b"two\n");
        sink.finish_file(&mut out).unwrap();
        assert_eq!(*lock(&capture.0), b"one\ntwo\n");
    }

    #[test]
    fn the_lock_is_held_from_the_first_chunk_to_the_end_of_the_file() {
        let (output, _) = output(None);
        let mut sink = StdoutSink::new(&output, false);
        let mut out = Vec::new();
        sink.finish_file(&mut out).unwrap();
        assert!(!sink.holds_lock(), "an empty file takes no lock");
        out.extend_from_slice(b"chunk\n");
        sink.flush_chunk(&mut out).unwrap();
        assert!(sink.holds_lock());
        assert!(output.inner.try_lock().is_err(), "other workers wait");
        out.extend_from_slice(b"rest\n");
        sink.finish_file(&mut out).unwrap();
        assert!(!sink.holds_lock());
        assert!(output.inner.try_lock().is_ok(), "the next file may print");
    }

    #[test]
    fn the_separator_goes_between_files_that_print_and_nowhere_else() {
        let (output, capture) = output(Some(b"--\n"));
        let mut first = StdoutSink::new(&output, false);
        let mut second = StdoutSink::new(&output, false);
        let mut empty = Vec::new();
        second.finish_file(&mut empty).unwrap();
        for sink in [&mut first, &mut second] {
            let mut out = b"a\n".to_vec();
            sink.flush_chunk(&mut out).unwrap();
            out.extend_from_slice(b"b\n");
            sink.finish_file(&mut out).unwrap();
        }
        first.finish_file(&mut empty).unwrap();
        assert_eq!(*lock(&capture.0), b"a\nb\n--\na\nb\n");
    }

    /// A writer that counts `write` calls and can be told to fail.
    #[derive(Clone, Default)]
    struct Counting {
        bytes: Arc<Mutex<Vec<u8>>>,
        writes: Arc<Mutex<usize>>,
        fail: Arc<Mutex<bool>>,
    }

    impl Write for Counting {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if *lock(&self.fail) {
                return Err(io::Error::other("disk full"));
            }
            *lock(&self.writes) += 1;
            lock(&self.bytes).extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn counting(separator: Option<&[u8]>) -> (Output, Counting) {
        let writer = Counting::default();
        let output = Output::new(Box::new(writer.clone()), separator.map(<[u8]>::to_vec));
        (output, writer)
    }

    fn finish(sink: &mut StdoutSink<'_>, text: &[u8]) -> io::Result<()> {
        let mut out = text.to_vec();
        sink.finish_file(&mut out)?;
        assert!(out.is_empty());
        Ok(())
    }

    #[test]
    fn a_batching_sink_writes_small_files_in_blocks_and_the_rest_when_flushed() {
        let (output, writer) = counting(Some(b"--\n"));
        let mut sink = StdoutSink::new(&output, true).with_max_age(Duration::MAX);
        finish(&mut sink, b"a\n").unwrap();
        finish(&mut sink, b"").unwrap();
        finish(&mut sink, b"b\n").unwrap();
        assert_eq!(
            *lock(&writer.writes),
            0,
            "nothing is written below the batch size"
        );
        assert!(output.inner.try_lock().is_ok(), "no lock is held");
        sink.flush_pending().unwrap();
        assert_eq!(*lock(&writer.bytes), b"a\n--\nb\n");
        sink.flush_pending().unwrap();
        assert_eq!(
            *lock(&writer.bytes),
            b"a\n--\nb\n",
            "an empty flush writes nothing"
        );
    }

    #[test]
    fn a_batch_that_has_waited_too_long_is_written_at_the_next_file() {
        let (output, writer) = counting(Some(b"--\n"));
        let mut sink = StdoutSink::new(&output, true).with_max_age(Duration::ZERO);
        finish(&mut sink, b"a\n").unwrap();
        assert_eq!(*lock(&writer.writes), 0, "a new batch starts its clock");
        finish(&mut sink, b"").unwrap();
        assert_eq!(*lock(&writer.bytes), b"a\n", "a file without output counts");
        finish(&mut sink, b"b\n").unwrap();
        finish(&mut sink, b"c\n").unwrap();
        assert_eq!(*lock(&writer.bytes), b"a\n--\nb\n--\nc\n");
        assert_eq!(*lock(&writer.writes), 3);
    }

    #[test]
    fn a_batch_that_is_young_waits_for_more_files() {
        let (output, writer) = counting(None);
        let mut sink = StdoutSink::new(&output, true).with_max_age(Duration::from_secs(3600));
        finish(&mut sink, b"a\n").unwrap();
        finish(&mut sink, b"").unwrap();
        finish(&mut sink, b"b\n").unwrap();
        assert_eq!(*lock(&writer.writes), 0);
    }

    #[test]
    fn a_full_batch_is_written_once_and_the_next_batch_follows_with_a_separator() {
        let (output, writer) = counting(Some(b"--\n"));
        let mut sink = StdoutSink::new(&output, true).with_max_age(Duration::MAX);
        let file = vec![b'x'; SINK_BATCH_BYTES / 2 - 1];
        let mut files = 0;
        while *lock(&writer.writes) == 0 {
            finish(&mut sink, &file).unwrap();
            files += 1;
        }
        assert_eq!(
            files, 2,
            "the block goes out when it reaches the batch size"
        );
        assert_eq!(*lock(&writer.writes), 1, "the block is one write");
        finish(&mut sink, b"tail\n").unwrap();
        sink.flush_pending().unwrap();
        let bytes = lock(&writer.bytes).clone();
        let mut want = file.clone();
        want.extend_from_slice(b"--\n");
        want.extend_from_slice(&file);
        want.extend_from_slice(b"--\ntail\n");
        assert!(bytes == want, "{} bytes", bytes.len());
    }

    #[test]
    fn a_streamed_file_flushes_the_batch_first_and_keeps_its_place() {
        let (output, writer) = counting(Some(b"--\n"));
        let mut sink = StdoutSink::new(&output, true)
            .with_max_age(Duration::MAX)
            .with_hold_limit(0);
        finish(&mut sink, b"small1\n").unwrap();
        let mut chunk = b"big1\n".to_vec();
        sink.flush_chunk(&mut chunk).unwrap();
        assert!(sink.holds_lock());
        let mut rest = b"big2\n".to_vec();
        sink.finish_file(&mut rest).unwrap();
        assert!(!sink.holds_lock());
        finish(&mut sink, b"small2\n").unwrap();
        let mut large = vec![b'z'; SINK_BATCH_BYTES];
        sink.finish_file(&mut large).unwrap();
        sink.flush_pending().unwrap();
        let bytes = lock(&writer.bytes).clone();
        let head = b"small1\n--\nbig1\nbig2\n--\nsmall2\n--\n";
        assert!(
            bytes.starts_with(head),
            "{:?}",
            String::from_utf8_lossy(&bytes)
        );
        assert_eq!(bytes.len(), head.len() + SINK_BATCH_BYTES);
    }

    #[test]
    fn a_failed_batch_is_reported_once_and_never_written_again() {
        let (output, writer) = counting(None);
        let mut first = StdoutSink::new(&output, true).with_max_age(Duration::MAX);
        let mut second = StdoutSink::new(&output, true).with_max_age(Duration::MAX);
        finish(&mut first, b"a\n").unwrap();
        finish(&mut second, b"b\n").unwrap();
        *lock(&writer.fail) = true;
        assert!(first.flush_pending().is_err());
        *lock(&writer.fail) = false;
        assert!(first.flush_pending().is_ok(), "the failed batch is gone");
        assert!(
            second.flush_pending().is_ok(),
            "the run has reported the failure"
        );
        assert_eq!(*lock(&writer.bytes), b"");
    }

    #[test]
    fn a_failed_batch_is_blamed_on_its_first_file() {
        let (output, writer) = counting(None);
        let mut sink = StdoutSink::new(&output, true).with_max_age(Duration::MAX);
        sink.begin_file(Some(Path::new("one.txt")));
        finish(&mut sink, b"a\n").unwrap();
        sink.begin_file(Some(Path::new("two.txt")));
        finish(&mut sink, b"b\n").unwrap();
        sink.begin_file(Some(Path::new("three.txt")));
        *lock(&writer.fail) = true;
        assert!(sink.flush_pending().is_err());
        assert_eq!(sink.take_failed_file(), Some(PathBuf::from("one.txt")));
        assert_eq!(sink.take_failed_file(), None, "the name is given once");
        *lock(&writer.fail) = false;
        sink.begin_file(Some(Path::new("four.txt")));
        finish(&mut sink, b"c\n").unwrap();
        sink.flush_pending().unwrap();
        assert_eq!(
            sink.take_failed_file(),
            None,
            "nothing is written after a failure"
        );
    }

    #[test]
    fn a_file_that_does_not_batch_fails_on_its_own() {
        let (output, writer) = counting(None);
        let mut sink = StdoutSink::new(&output, false);
        sink.begin_file(Some(Path::new("one.txt")));
        *lock(&writer.fail) = true;
        assert!(finish(&mut sink, b"a\n").is_err());
        assert_eq!(sink.take_failed_file(), None);
    }

    #[test]
    fn a_file_that_streams_after_a_failure_writes_nothing_and_reports_nothing() {
        let (output, writer) = counting(None);
        let mut first = StdoutSink::new(&output, true).with_hold_limit(0);
        let mut second = StdoutSink::new(&output, true).with_hold_limit(0);
        *lock(&writer.fail) = true;
        let mut out = b"a\n".to_vec();
        assert!(first.flush_chunk(&mut out).is_err());
        assert!(first.finish_file(&mut Vec::new()).is_ok());
        *lock(&writer.fail) = false;
        let mut out = b"b\n".to_vec();
        assert!(
            second.flush_chunk(&mut out).is_ok(),
            "the failure is reported once"
        );
        assert!(out.is_empty());
        finish(&mut second, b"c\n").unwrap();
        assert_eq!(*lock(&writer.bytes), b"");
    }

    #[test]
    fn a_sink_without_batching_writes_every_file_at_once() {
        let (output, writer) = counting(None);
        let mut sink = StdoutSink::new(&output, false);
        finish(&mut sink, b"a\n").unwrap();
        assert_eq!(*lock(&writer.bytes), b"a\n");
        assert_eq!(*lock(&writer.writes), 1);
    }

    fn chunk(sink: &mut StdoutSink<'_>, text: &[u8]) {
        let mut out = text.to_vec();
        sink.flush_chunk(&mut out).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn a_large_file_waits_for_its_end_without_the_lock_and_is_written_whole() {
        let (output, writer) = counting(Some(b"--\n"));
        let mut sink = StdoutSink::new(&output, true)
            .with_max_age(Duration::MAX)
            .with_hold_limit(64);
        finish(&mut sink, b"small\n").unwrap();
        for part in [b"0123456789\n", b"abcdefghij\n", b"ABCDEFGHIJ\n"] {
            chunk(&mut sink, part);
            assert!(!sink.holds_lock(), "the search runs without the lock");
            assert!(output.inner.try_lock().is_ok());
        }
        assert_eq!(
            *lock(&writer.writes),
            0,
            "nothing is written while the file is searched"
        );
        finish(&mut sink, b"tail\n").unwrap();
        assert!(!sink.holds_lock());
        sink.flush_pending().unwrap();
        let want: &[u8] = b"small\n--\n0123456789\nabcdefghij\nABCDEFGHIJ\ntail\n";
        assert_eq!(*lock(&writer.bytes), want);
    }

    #[test]
    fn a_file_over_the_hold_limit_takes_the_lock_and_streams_from_there() {
        let (output, writer) = counting(Some(b"--\n"));
        let mut sink = StdoutSink::new(&output, true)
            .with_max_age(Duration::MAX)
            .with_hold_limit(24);
        finish(&mut sink, b"small\n").unwrap();
        chunk(&mut sink, b"0123456789\n");
        chunk(&mut sink, b"abcdefghij\n");
        assert!(!sink.holds_lock());
        chunk(&mut sink, b"ABCDEFGHIJ\n");
        assert!(sink.holds_lock(), "the third chunk does not fit");
        assert_eq!(
            *lock(&writer.bytes),
            b"small\n--\n0123456789\nabcdefghij\nABCDEFGHIJ\n",
            "the held bytes go first, behind the batch and the separator"
        );
        assert!(output.inner.try_lock().is_err(), "other workers wait");
        chunk(&mut sink, b"klmnopqrst\n");
        finish(&mut sink, b"tail\n").unwrap();
        assert!(!sink.holds_lock());
        finish(&mut sink, b"next\n").unwrap();
        sink.flush_pending().unwrap();
        let bytes = lock(&writer.bytes).clone();
        assert!(bytes.ends_with(b"ABCDEFGHIJ\nklmnopqrst\ntail\n--\nnext\n"));
    }

    #[test]
    fn two_workers_keep_their_large_files_apart() {
        let (output, writer) = counting(None);
        let mut first = StdoutSink::new(&output, true)
            .with_max_age(Duration::MAX)
            .with_hold_limit(1024);
        let mut second = StdoutSink::new(&output, true)
            .with_max_age(Duration::MAX)
            .with_hold_limit(1024);
        chunk(&mut first, b"a1\n");
        chunk(&mut second, b"b1\n");
        chunk(&mut first, b"a2\n");
        chunk(&mut second, b"b2\n");
        finish(&mut second, b"b3\n").unwrap();
        finish(&mut first, b"a3\n").unwrap();
        assert_eq!(*lock(&writer.bytes), b"b1\nb2\nb3\na1\na2\na3\n");
    }

    #[test]
    fn a_held_file_that_fails_to_write_is_dropped_and_reported_once() {
        let (output, writer) = counting(None);
        let mut sink = StdoutSink::new(&output, true)
            .with_max_age(Duration::MAX)
            .with_hold_limit(1024);
        chunk(&mut sink, b"held\n");
        *lock(&writer.fail) = true;
        assert!(finish(&mut sink, b"tail\n").is_err());
        *lock(&writer.fail) = false;
        assert!(sink.flush_pending().is_ok());
        finish(&mut sink, b"next\n").unwrap();
        sink.flush_pending().unwrap();
        assert_eq!(
            *lock(&writer.bytes),
            b"",
            "a failed write marks stdout failed for good"
        );
    }

    #[test]
    fn a_large_held_buffer_is_given_back_after_the_file() {
        let (output, _writer) = counting(None);
        let mut sink = StdoutSink::new(&output, true)
            .with_max_age(Duration::MAX)
            .with_hold_limit(4 * SINK_HOLD_RETAIN_BYTES);
        chunk(&mut sink, &vec![b'x'; 2 * SINK_HOLD_RETAIN_BYTES]);
        assert!(sink.held.capacity() >= 2 * SINK_HOLD_RETAIN_BYTES);
        finish(&mut sink, b"tail\n").unwrap();
        assert!(sink.held.capacity() <= SINK_HOLD_RETAIN_BYTES);
    }

    #[test]
    fn a_sink_that_does_not_batch_takes_the_lock_at_the_first_chunk() {
        let (output, _writer) = counting(None);
        let mut sink = StdoutSink::new(&output, false);
        chunk(&mut sink, b"first\n");
        assert!(sink.holds_lock());
        finish(&mut sink, b"last\n").unwrap();
        assert!(!sink.holds_lock());
    }
}
