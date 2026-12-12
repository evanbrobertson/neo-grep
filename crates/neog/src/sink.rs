//! Where output bytes go: the writers behind `OutputSink` for one thread and for many.
//!
//! Stdout is written without a second layer of buffering. The search loop already fills a
//! 1 MiB buffer per worker and hands it over in large chunks, so one `write` per chunk is the
//! cheapest shape.

use std::io::{self, Write};
use std::sync::{Mutex, MutexGuard, PoisonError};

use neog_common::OutputSink;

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
pub struct StdoutSink<'a> {
    output: &'a Output,
    guard: Option<MutexGuard<'a, Inner>>,
}

impl<'a> StdoutSink<'a> {
    pub fn new(output: &'a Output) -> Self {
        Self {
            output,
            guard: None,
        }
    }

    /// True while this sink holds the stdout lock between two chunks of one file.
    pub fn holds_lock(&self) -> bool {
        self.guard.is_some()
    }

    /// Writes `out`, taking the lock first and writing the file separator if this is the
    /// first output of the file and another file printed before it.
    fn write(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        assert!(!out.is_empty(), "an empty chunk takes no lock");
        let output = self.output;
        if self.guard.is_none() {
            let mut guard = lock(&output.inner);
            if let (true, Some(separator)) = (guard.printed, &output.separator) {
                guard.writer.write_all(separator)?;
            }
            self.guard = Some(guard);
        }
        let Some(guard) = self.guard.as_mut() else {
            return Ok(());
        };
        guard.printed = true;
        drain(&mut *guard.writer, out)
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
        } else {
            self.write(out)
        };
        self.guard = None;
        assert!(!self.holds_lock(), "a file never outlives its lock");
        written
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
        let mut sink = StdoutSink::new(&output);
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
        let mut sink = StdoutSink::new(&output);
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
        let mut first = StdoutSink::new(&output);
        let mut second = StdoutSink::new(&output);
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
}
