//! Batched reads of the small files of one directory, through `io_uring`.
//!
//! The walk collects the regular files it is about to visit, up to [`BATCH_FILES`] at a time,
//! and has the ring open, read, and close them in one system call (when at least
//! [`MIN_BATCH_FILES`] wait). A file that fits the buffer
//! reaches the visitor with its bytes. Any other outcome (too large, unreadable, vanished) goes
//! through the ordinary open path, which also words the error exactly as before.

use std::ffi::CStr;
use std::os::fd::BorrowedFd;

use neog_uring::{BUF_BYTES, Outcome, SLOTS, UringBatcher, buf_bytes_for};
use rustix::io::Errno;

use crate::entries::DirEntries;

/// Files per batch.
pub(crate) const BATCH_FILES: usize = SLOTS;

/// A batch smaller than this reads its files the ordinary way: the ring's fixed cost per call
/// is more than the system calls it saves. Measured on a tree of 65 thousand small files.
const MIN_BATCH_FILES: usize = 8;

/// What the ring made of one waiting file.
pub(crate) enum Found<'a> {
    /// The whole file.
    Bytes(&'a [u8]),
    /// Open it the ordinary way.
    Fallback,
    /// The kernel refused `O_NOATIME`: open it the ordinary way, and ask for no `O_NOATIME`
    /// from now on in this directory.
    NoAtime,
}

/// Whether a worker has its ring yet.
enum Ring {
    /// The first big enough batch makes it, so a walk that never fills one pays nothing.
    Unmade,
    Ready(Box<UringBatcher>),
    /// The system refused `io_uring`: every file takes the ordinary path.
    Refused,
}

/// A worker's ring and the entries that wait for the next batch.
pub(crate) struct Prefetcher {
    ring: Ring,
    /// Walkers that share the memory the process may lock.
    workers: usize,
    /// Listing indexes of the waiting files, in visiting order.
    pending: Vec<usize>,
    /// The last batch asked for `O_NOATIME`.
    noatime: bool,
    /// The last batch went through the ring, not the ordinary path.
    read_ring: bool,
}

impl Prefetcher {
    /// A prefetcher for one of `workers` walkers. Its ring comes on first use, with buffers
    /// sized so that every walker's fit the memory the process may lock.
    pub(crate) fn new(workers: usize) -> Self {
        assert!(workers >= 1);
        Self {
            ring: Ring::Unmade,
            workers,
            pending: Vec::with_capacity(BATCH_FILES),
            noatime: false,
            read_ring: false,
        }
    }

    fn make_ring(workers: usize) -> Ring {
        let buf_bytes = buf_bytes_for(workers, BATCH_FILES, BUF_BYTES);
        match buf_bytes.and_then(|bytes| UringBatcher::try_new(BATCH_FILES, bytes)) {
            Some(batcher) => {
                assert_eq!(batcher.slots(), BATCH_FILES);
                Ring::Ready(Box::new(batcher))
            }
            None => Ring::Refused,
        }
    }

    /// Adds the listing entry `index` to the batch. Returns true when the batch is full.
    pub(crate) fn push(&mut self, index: usize) -> bool {
        assert!(self.pending.len() < BATCH_FILES, "a full batch is flushed");
        self.pending.push(index);
        self.pending.len() == BATCH_FILES
    }

    pub(crate) fn len(&self) -> usize {
        self.pending.len()
    }

    /// The listing index of waiting file `slot`.
    pub(crate) fn index(&self, slot: usize) -> usize {
        self.pending[slot]
    }

    /// Forgets the waiting files, once each has been visited.
    pub(crate) fn clear(&mut self) {
        self.pending.clear();
    }

    /// Reads every waiting file of the directory `dir`.
    pub(crate) fn read(&mut self, dir: BorrowedFd<'_>, entries: &DirEntries, noatime: bool) {
        assert!(!self.pending.is_empty(), "a batch holds a file");
        let mut names = [c""; BATCH_FILES];
        for (name, &index) in names.iter_mut().zip(&self.pending) {
            *name = entries.name_cstr(index);
            assert!(!CStr::is_empty(name), "a name is never empty");
        }
        self.noatime = noatime;
        self.read_ring = false;
        if self.pending.len() < MIN_BATCH_FILES {
            return;
        }
        if matches!(self.ring, Ring::Unmade) {
            self.ring = Self::make_ring(self.workers);
        }
        if let Ring::Ready(batcher) = &mut self.ring {
            batcher.read_batch(dir, &names[..self.pending.len()], noatime);
            self.read_ring = true;
        }
    }

    /// What the last [`read`](Self::read) found for waiting file `slot`.
    pub(crate) fn found(&self, slot: usize) -> Found<'_> {
        assert!(slot < self.pending.len());
        let Ring::Ready(batcher) = &self.ring else {
            return Found::Fallback;
        };
        if !self.read_ring {
            return Found::Fallback;
        }
        match batcher.outcome(slot) {
            Outcome::Data(bytes) => Found::Bytes(bytes),
            Outcome::Failed(errno) if self.noatime && errno == Errno::PERM.raw_os_error() => {
                Found::NoAtime
            }
            Outcome::Failed(_) | Outcome::TooLarge => Found::Fallback,
        }
    }
}
