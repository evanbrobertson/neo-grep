//! Parallel read-ahead for large regular files.
//!
//! One `read()` copies at about 14 GiB/s, which is slower than the scan that follows it, and
//! safe code cannot map the file. A few helper threads read chunks with `pread` while the
//! searching thread works on the chunk before, so the copy overlaps the scan and also runs
//! on several cores. Each helper also looks for a NUL in the chunk it just read, while the
//! bytes are in its cache, so the searching thread skips that pass.
//!
//! Chunk `i` belongs to helper `i % HELPERS`, and the consumer takes the chunks in order.
//! A chunk buffer has `HEAD_BYTES` of room before its data, so the unconsumed tail of the
//! previous buffer is copied in front of the data and the buffer then replaces the scan
//! buffer without a copy of the chunk.

use std::fs::File;
use std::io;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::thread::JoinHandle;

use memchr::memchr;

/// Helper threads that read chunks.
pub(crate) const HELPERS: usize = 3;

/// Bytes of file data in one chunk.
pub(crate) const CHUNK_BYTES: usize = 512 * 1024;

/// Bytes before the data of a chunk buffer, for the tail of the buffer it replaces.
pub(crate) const HEAD_BYTES: usize = 128 * 1024;

/// Total bytes of a chunk buffer.
pub(crate) const BUFFER_BYTES: usize = HEAD_BYTES + CHUNK_BYTES;

/// Chunks a helper may hold ahead of the consumer.
const DEPTH: usize = 2;

/// Files smaller than this are read in place, which costs less than starting threads.
pub(crate) const MIN_FILE_BYTES: u64 = 32 * 1024 * 1024;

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
    handles: Vec<JoinHandle<()>>,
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
fn read_full_at(file: &File, dst: &mut [u8], offset: u64) -> io::Result<usize> {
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
fn take_buffer(returned: &Receiver<Vec<u8>>, made: &mut usize) -> Option<Vec<u8>> {
    match returned.try_recv() {
        Ok(buf) => Some(buf),
        Err(TryRecvError::Disconnected) => None,
        Err(TryRecvError::Empty) if *made < DEPTH + 1 => {
            *made += 1;
            Some(vec![0; BUFFER_BYTES])
        }
        Err(TryRecvError::Empty) => returned.recv().ok(),
    }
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
        let helpers = HELPERS.min(total);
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
            handles.push(handle);
        }
        Ok(Self {
            lanes,
            handles,
            next: 0,
            total,
        })
    }

    /// The next chunk in file order, or `None` after the last one.
    pub fn next_chunk(&mut self) -> io::Result<Option<Chunk>> {
        if self.next >= self.total {
            return Ok(None);
        }
        let lane = self.next % self.lanes.len();
        let Ok(message) = self.lanes[lane].chunks.recv() else {
            // The helper stopped early, because the file got shorter.
            self.next = self.total;
            return Ok(None);
        };
        self.next += 1;
        let chunk = message?;
        if chunk.len < CHUNK_BYTES {
            self.next = self.total;
        }
        Ok(Some(chunk))
    }

    /// True when `next_chunk` has nothing more to give.
    pub fn is_finished(&self) -> bool {
        self.next >= self.total
    }

    /// Hands a used buffer back to the helper that made it. A buffer of another size is
    /// dropped.
    pub fn recycle(&self, lane: usize, buf: Vec<u8>) {
        if buf.len() == BUFFER_BYTES {
            self.lanes[lane].returns.try_send(buf).ok();
        }
    }
}

impl Drop for Prefetcher {
    fn drop(&mut self) {
        self.lanes.clear();
        for handle in self.handles.drain(..) {
            handle.join().ok();
        }
    }
}
