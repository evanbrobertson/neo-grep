//! Parallel read-ahead for large regular files.
//!
//! One `read()` copies at about 14 GiB/s, which is slower than the scan that follows it, and
//! safe code cannot map the file. A few helper threads read chunks with `pread` while the
//! searching thread works on the chunk before, so the copy overlaps the scan and also runs
//! on several cores. Each helper also looks for a NUL in the chunk it just read, while the
//! bytes are in its cache, so the searching thread skips that pass.
//!
//! Chunk `i` belongs to helper `i % helpers`, and the consumer takes the chunks in order.
//! A chunk buffer has `HEAD_BYTES` of room before its data, so the unconsumed tail of the
//! previous buffer is copied in front of the data and the buffer then replaces the scan
//! buffer without a copy of the chunk.

use std::fs::File;
use std::io;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel};
use std::thread::JoinHandle;

use memchr::memchr;

/// Helper threads that read the chunks of a file of `BIG_FILE_BYTES` or more, and of a
/// smaller one.
const HELPERS: usize = 3;
const HELPERS_SMALL: usize = 2;

/// A third helper pays for its startup and its buffers only on a file this large.
const BIG_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Bytes of file data in one chunk.
pub(crate) const CHUNK_BYTES: usize = 512 * 1024;

/// Bytes before the data of a chunk buffer, for the tail of the buffer it replaces.
pub(crate) const HEAD_BYTES: usize = 128 * 1024;

/// Total bytes of a chunk buffer.
pub(crate) const BUFFER_BYTES: usize = HEAD_BYTES + CHUNK_BYTES;

/// Chunks a helper may hold ahead of the consumer.
const DEPTH: usize = 1;

/// Files smaller than this are read in place, which costs less than starting threads.
pub(crate) const MIN_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// A chunk of file data at `buf[HEAD_BYTES..HEAD_BYTES + len]`.
#[derive(Debug)]
pub(crate) struct Chunk {
    pub buf: Vec<u8>,
    pub len: usize,
    /// Index, from the start of the data, of the first NUL byte.
    pub nul: Option<usize>,
    /// The helper that read it, which takes the buffer back.
    pub lane: usize,
}

type Message = io::Result<Chunk>;

struct Lane {
    chunks: Receiver<Message>,
    returns: SyncSender<Vec<u8>>,
}

/// The helper threads of one file and the receiving ends of their queues.
pub(crate) struct Prefetcher {
    lanes: Vec<Lane>,
    handles: Vec<Option<JoinHandle<()>>>,
    next: usize,
    total: usize,
}

/// What one helper needs to read its chunks.
struct Job {
    file: File,
    first: usize,
    stride: usize,
    total: usize,
    base: u64,
    end: u64,
}

/// Reads until `dst` is full or the file ends. Returns the bytes read.
pub(crate) fn read_full_at(file: &File, dst: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::os::unix::fs::FileExt;
    let mut done = 0;
    while done < dst.len() {
        match file.read_at(&mut dst[done..], offset + done as u64) {
            Ok(0) => break,
            Ok(count) => done += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(done)
}

/// A buffer for the next chunk: one the consumer gave back, a new one while the helper is
/// under its quota, or else the next one the consumer returns. `None` when the consumer left.
/// The consumer returns an empty `Vec` for a buffer it had to grow or drop, and the helper
/// makes a new one in its place, so a helper never runs out of buffers.
fn take_buffer(returned: &Receiver<Vec<u8>>, made: &mut usize) -> Option<Vec<u8>> {
    assert!(
        *made <= DEPTH + 1,
        "a helper makes at most its quota of buffers"
    );
    let given = match returned.try_recv() {
        Ok(buf) => buf,
        Err(TryRecvError::Disconnected) => return None,
        Err(TryRecvError::Empty) if *made < DEPTH + 1 => {
            *made += 1;
            Vec::new()
        }
        Err(TryRecvError::Empty) => returned.recv().ok()?,
    };
    Some(if given.len() == BUFFER_BYTES {
        given
    } else {
        vec![0; BUFFER_BYTES]
    })
}

fn run_helper(job: &Job, lane: usize, chunks: &SyncSender<Message>, returned: &Receiver<Vec<u8>>) {
    let mut made = 0;
    let mut index = job.first;
    while index < job.total {
        let Some(mut buf) = take_buffer(returned, &mut made) else {
            return;
        };
        assert_eq!(buf.len(), BUFFER_BYTES);
        let offset = job.base + (index * CHUNK_BYTES) as u64;
        let left = usize::try_from(job.end - offset).unwrap_or(usize::MAX);
        let want = left.min(CHUNK_BYTES);
        let read = read_full_at(&job.file, &mut buf[HEAD_BYTES..HEAD_BYTES + want], offset);
        let (message, short) = match read {
            Ok(len) => {
                let nul = memchr(0, &buf[HEAD_BYTES..HEAD_BYTES + len]);
                (
                    Ok(Chunk {
                        buf,
                        len,
                        nul,
                        lane,
                    }),
                    len < want,
                )
            }
            Err(error) => (Err(error), true),
        };
        if chunks.send(message).is_err() || short {
            return;
        }
        index += job.stride;
    }
}

impl Prefetcher {
    /// Starts the helpers on `file`, from byte `base` to byte `end`.
    pub fn start(file: &File, base: u64, end: u64) -> io::Result<Self> {
        assert!(base < end, "there is something to read");
        let total = usize::try_from((end - base).div_ceil(CHUNK_BYTES as u64)).unwrap_or(0);
        assert!(total > 0);
        let wanted = if end - base < BIG_FILE_BYTES {
            HELPERS_SMALL
        } else {
            HELPERS
        };
        let helpers = wanted.min(total);
        let mut lanes = Vec::with_capacity(helpers);
        let mut handles = Vec::with_capacity(helpers);
        for lane in 0..helpers {
            let (chunk_tx, chunk_rx) = sync_channel::<Message>(DEPTH);
            let (return_tx, return_rx) = sync_channel::<Vec<u8>>(DEPTH + 2);
            let job = Job {
                file: file.try_clone()?,
                first: lane,
                stride: helpers,
                total,
                base,
                end,
            };
            let handle = std::thread::Builder::new()
                .name(String::from("neog-read"))
                .spawn(move || run_helper(&job, lane, &chunk_tx, &return_rx))?;
            lanes.push(Lane {
                chunks: chunk_rx,
                returns: return_tx,
            });
            handles.push(Some(handle));
        }
        Ok(Self {
            lanes,
            handles,
            next: 0,
            total,
        })
    }

    /// The next chunk in file order, or `None` after the last one. It waits for the helper as
    /// long as the read takes, since a stopped process or a slow mount is not an error.
    ///
    /// A helper that is not at its end always has a buffer to fill. The consumer holds at
    /// most one lane buffer, as the scan buffer, and hands it back before it asks for the
    /// next chunk of that lane, so the lane's other buffer is free or in flight. The wait
    /// therefore ends with a chunk or with a closed queue, and a closed queue before the
    /// last chunk means the helper panicked.
    pub fn next_chunk(&mut self) -> io::Result<Option<Chunk>> {
        if self.next >= self.total {
            return Ok(None);
        }
        let lane = self.next % self.lanes.len();
        let Ok(message) = self.lanes[lane].chunks.recv() else {
            self.next = self.total;
            return Err(self.helper_failure(lane));
        };
        self.next += 1;
        let chunk = message?;
        if chunk.len < CHUNK_BYTES {
            // The file got shorter than it was at the start.
            self.next = self.total;
        }
        Ok(Some(chunk))
    }

    /// Why `lane` closed its queue before it sent every chunk it owed.
    #[cold]
    fn helper_failure(&mut self, lane: usize) -> io::Error {
        let handle = self.handles[lane].take();
        let Some(Err(payload)) = handle.map(JoinHandle::join) else {
            return io::Error::other("read-ahead helper stopped before its last chunk");
        };
        io::Error::other(panic_message(&*payload))
    }

    /// Stops the helpers and waits for them. A helper that panicked is an error, so a file
    /// is never reported as searched when part of it was not.
    pub fn finish(mut self) -> io::Result<()> {
        self.lanes.clear();
        let mut failure = None;
        for handle in self.handles.iter_mut().filter_map(Option::take) {
            if let Err(payload) = handle.join() {
                failure.get_or_insert_with(|| io::Error::other(panic_message(&*payload)));
            }
        }
        failure.map_or(Ok(()), Err)
    }

    /// True when `next_chunk` has nothing more to give.
    pub fn is_finished(&self) -> bool {
        self.next >= self.total
    }

    /// Hands a used buffer back to the helper that made it, so the helper keeps its quota
    /// of buffers. A buffer that is no longer the right size goes back as an empty `Vec`,
    /// and the helper makes a new one.
    pub fn recycle(&self, lane: usize, buf: Vec<u8>) {
        let buf = if buf.len() == BUFFER_BYTES {
            buf
        } else {
            Vec::new()
        };
        // A helper that has read its last chunk has left, and its queue is closed.
        let sent = self.lanes[lane].returns.try_send(buf);
        assert!(
            !matches!(sent, Err(TrySendError::Full(_))),
            "a lane holds at most its quota of buffers"
        );
    }
}

/// The text a helper panicked with.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    let text = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("no message");
    format!("read-ahead helper panicked: {text}")
}

/// A search that ends early drops the helpers: closing the queues wakes any that wait on
/// them. The result is no longer needed, so a panic is not reported here.
impl Drop for Prefetcher {
    fn drop(&mut self) {
        self.lanes.clear();
        for handle in self.handles.iter_mut().filter_map(Option::take) {
            handle.join().ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A prefetcher whose only helper runs `body` and then leaves, as one that panicked does.
    fn with_helper(body: impl FnOnce(SyncSender<Message>) + Send + 'static) -> Prefetcher {
        let (chunk_tx, chunk_rx) = sync_channel::<Message>(DEPTH);
        let (return_tx, _return_rx) = sync_channel::<Vec<u8>>(DEPTH + 2);
        let handle = std::thread::spawn(move || body(chunk_tx));
        Prefetcher {
            lanes: vec![Lane {
                chunks: chunk_rx,
                returns: return_tx,
            }],
            handles: vec![Some(handle)],
            next: 0,
            total: 1,
        }
    }

    #[test]
    fn a_helper_that_panics_is_an_error_not_a_short_file() {
        let mut prefetcher = with_helper(|_| panic!("boom in the helper"));
        let error = prefetcher.next_chunk().unwrap_err();
        assert!(error.to_string().contains("boom in the helper"), "{error}");
        assert!(prefetcher.is_finished());
    }

    #[test]
    fn a_helper_that_leaves_without_its_chunk_is_an_error() {
        let mut prefetcher = with_helper(|_| {});
        let error = prefetcher.next_chunk().unwrap_err();
        assert!(error.to_string().contains("stopped"), "{error}");
    }

    #[test]
    fn finish_reports_a_panic_after_the_last_chunk() {
        let (chunk_tx, chunk_rx) = sync_channel::<Message>(DEPTH);
        let (return_tx, _return_rx) = sync_channel::<Vec<u8>>(DEPTH + 2);
        let handle = std::thread::spawn(move || {
            drop(chunk_tx);
            panic!("late boom");
        });
        let prefetcher = Prefetcher {
            lanes: vec![Lane {
                chunks: chunk_rx,
                returns: return_tx,
            }],
            handles: vec![Some(handle)],
            next: 1,
            total: 1,
        };
        let error = prefetcher.finish().unwrap_err();
        assert!(error.to_string().contains("late boom"), "{error}");
    }
}
