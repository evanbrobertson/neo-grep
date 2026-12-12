//! Where output bytes go: the writers behind `OutputSink` for one thread and for many.
//!
//! Stdout is written without a second layer of buffering. The search loop already fills a
//! 1 MiB buffer per worker and hands it over in large chunks, so one `write` per chunk is the
//! cheapest shape. A worker whose files each print a line or two (`-l`, `-c`) would pay a lock
//! and a `write` per file, so a batching sink collects the output of small files and writes it
//! in blocks.

use std::io::{self, Write};
use std::sync::{Mutex, MutexGuard, PoisonError};

use neog_common::OutputSink;
use neog_common::limits::SINK_BATCH_BYTES;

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
    /// Writes `head` and `body`, flushes, and remembers a failure.
    fn put(&mut self, head: &[u8], body: &[u8]) -> io::Result<()> {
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
/// [`SINK_BATCH_BYTES`]. The files of one worker stay in order and the separator goes between
/// them, so the bytes are those of one write per file. `flush_pending` writes what remains, and
/// the worker calls it when it is done.
pub struct StdoutSink<'a> {
    output: &'a Output,
    guard: Option<MutexGuard<'a, Inner>>,
    batch: bool,
    pending: Vec<u8>,
}

impl<'a> StdoutSink<'a> {
    pub fn new(output: &'a Output, batch: bool) -> Self {
        Self {
            output,
            guard: None,
            batch,
            pending: Vec::new(),
        }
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
            Self::write_pending(&mut guard, output, &mut self.pending)?;
        }
        if let (true, Some(separator)) = (guard.printed, &output.separator) {
            guard.put(separator, &[])?;
        }
        self.guard = Some(guard);
        Ok(())
    }

    /// Writes the batch behind the separator that follows the last file printed, and empties
    /// it even when the write fails, so nothing is written twice. After a failed write the
    /// batch is dropped: the run has reported the failure already.
    fn write_pending(guard: &mut Inner, output: &Output, pending: &mut Vec<u8>) -> io::Result<()> {
        assert!(!pending.is_empty());
        let separator = match (guard.printed, &output.separator) {
            (true, Some(separator)) => separator.as_slice(),
            _ => &[],
        };
        let written = if guard.failed {
            Ok(())
        } else {
            guard.put(separator, pending)
        };
        guard.printed = true;
        pending.clear();
        written
    }

    /// Writes `out`, taking the lock first and writing the file separator if this is the
    /// first output of the file and another file printed before it.
    fn write(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        assert!(!out.is_empty(), "an empty chunk takes no lock");
        if self.guard.is_none() {
            self.begin_write()?;
        }
        let Some(guard) = self.guard.as_mut() else {
            return Ok(());
        };
        guard.printed = true;
        let written = guard.put(&[], out);
        if written.is_ok() {
            out.clear();
        }
        written
    }

    /// Moves a small file's output into the batch.
    fn batch_file(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        assert!(out.len() < SINK_BATCH_BYTES && self.guard.is_none());
        if self.pending.capacity() == 0 {
            // The batch is flushed at `SINK_BATCH_BYTES`, so it never holds more than twice that.
            self.pending.reserve_exact(2 * SINK_BATCH_BYTES);
        }
        if let (false, Some(separator)) = (self.pending.is_empty(), &self.output.separator) {
            self.pending.extend_from_slice(separator);
        }
        self.pending.extend_from_slice(out);
        out.clear();
        if self.pending.len() >= SINK_BATCH_BYTES {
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
        self.write(out)
    }

    fn finish_file(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        let written = if out.is_empty() {
            Ok(())
        } else if self.batch && self.guard.is_none() && out.len() < SINK_BATCH_BYTES {
            return self.batch_file(out);
        } else {
            self.write(out)
        };
        self.guard = None;
        assert!(!self.holds_lock(), "a file never outlives its lock");
        written
    }

    fn flush_pending(&mut self) -> io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        assert!(self.guard.is_none(), "a batch is flushed between files");
        let output = self.output;
        let mut guard = lock(&output.inner);
        Self::write_pending(&mut guard, output, &mut self.pending)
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
        let mut sink = StdoutSink::new(&output, true);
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
    fn a_full_batch_is_written_once_and_the_next_batch_follows_with_a_separator() {
        let (output, writer) = counting(Some(b"--\n"));
        let mut sink = StdoutSink::new(&output, true);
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
        let mut sink = StdoutSink::new(&output, true);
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
        let mut first = StdoutSink::new(&output, true);
        let mut second = StdoutSink::new(&output, true);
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
    fn a_sink_without_batching_writes_every_file_at_once() {
        let (output, writer) = counting(None);
        let mut sink = StdoutSink::new(&output, false);
        finish(&mut sink, b"a\n").unwrap();
        assert_eq!(*lock(&writer.bytes), b"a\n");
        assert_eq!(*lock(&writer.writes), 1);
    }
}
