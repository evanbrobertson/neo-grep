//! Batched reads of the small files of one directory, through `io_uring`.
//!
//! The walk collects the regular files it is about to visit, up to [`BATCH_FILES`] at a time,
//! and has the ring open, read, and close them in one system call (when at least
//! [`MIN_BATCH_FILES`] wait). A file that fits the buffer reaches the visitor with its bytes. A
//! larger one reaches it with its first bytes and the open file, which continues after them, so
//! no file is opened twice and no byte read twice. Any other outcome (unreadable, vanished)
//! goes through the ordinary open path, which also words the error exactly as before.

use std::ffi::CStr;
use std::fs::File;
use std::os::fd::BorrowedFd;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use neog_uring::{BUF_BYTES, Outcome, SLOTS, UringBatcher};
use rustix::fs::{Mode, OFlags, fstatfs, openat};
use rustix::io::Errno;

use crate::entries::DirEntries;

/// Files per batch.
pub(crate) const BATCH_FILES: usize = SLOTS;

/// A batch smaller than this reads its files the ordinary way: the ring's fixed cost per call
/// is more than the system calls it saves. Measured on a tree of 65 thousand small files.
const MIN_BATCH_FILES: usize = 8;

/// Filesystem magic numbers (`statfs.f_type`) where one `read` of a regular file shorter than the
/// buffer returns all of it. Network, FUSE, 9P, `procfs` and `sysfs` files may return short
/// reads that are not the end, which the ring would take for the end of the file.
const LOCAL_FILESYSTEMS: [u32; 8] = [
    0x0000_EF53, // ext2, ext3, ext4
    0x9123_683E, // btrfs
    0x5846_5342, // xfs
    0x0102_1994, // tmpfs
    0x2FC1_2FC1, // zfs
    0xF2F5_2010, // f2fs
    0xCA45_1A4E, // bcachefs
    0x2011_BAB0, // exfat
];

/// True when the filesystem with this `statfs.f_type` is known to read whole small files.
fn reads_whole_files(f_type: i128) -> bool {
    // A 32-bit `f_type` sign-extends the magic numbers that have the high bit set.
    let magic = u32::try_from(f_type & 0xFFFF_FFFF).unwrap_or(0);
    LOCAL_FILESYSTEMS.contains(&magic)
}

/// When a walk reads files through the ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readahead {
    /// The first worker that meets a batch of files times the ring against ordinary reads of
    /// the same files, and every worker uses the ring only when it is clearly faster. A kernel
    /// call costs little on most machines, and then the ring only adds its own set-up and an
    /// extra copy. It pays where each call is dear: a security agent that traces `openat`, a
    /// seccomp filter, a sandbox such as `gVisor`.
    Auto,
    /// Every worker uses the ring whenever it can.
    Always,
}

/// Each way reads the batch this many times, and the fastest time counts: a worker that the
/// scheduler interrupts would otherwise tip the verdict.
const TRIAL_ROUNDS: u32 = 6;

/// The ring must beat ordinary reads by this share of their time to be used. The trial reads
/// the same few files again and again, so it flatters the ring: on a machine with cheap kernel
/// calls the ring's time was 75% to 110% of the ordinary time, and a whole search was never
/// faster by more than a few percent. With an `openat` hook such as a security agent's, the
/// ordinary time grows by about a third and the ring's does not.
const MIN_GAIN_PERCENT: u32 = 30;

/// True when reading a batch through the ring took clearly less time than reading it with
/// ordinary calls.
fn ring_pays(ordinary: Duration, ring: Duration) -> bool {
    ring.as_nanos() * 100 <= ordinary.as_nanos() * u128::from(100 - MIN_GAIN_PERCENT)
}

const UNDECIDED: u8 = 0;
const TRIAL: u8 = 1;
const USE_RING: u8 = 2;
const NO_RING: u8 = 3;

/// What the workers of one walk have found out about the ring: shared, so that one worker's
/// trial settles it for all.
#[derive(Debug)]
pub(crate) struct Verdict {
    state: AtomicU8,
}

impl Verdict {
    pub(crate) fn new(readahead: Readahead) -> Self {
        let state = match readahead {
            Readahead::Auto => UNDECIDED,
            Readahead::Always => USE_RING,
        };
        Self {
            state: AtomicU8::new(state),
        }
    }

    fn get(&self) -> u8 {
        self.state.load(Ordering::Acquire)
    }

    /// True for the one worker that gets to run the trial.
    fn claim_trial(&self) -> bool {
        self.state
            .compare_exchange(UNDECIDED, TRIAL, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    fn settle(&self, ring_pays: bool) {
        assert_eq!(self.get(), TRIAL, "only the trial settles the verdict");
        let state = if ring_pays { USE_RING } else { NO_RING };
        self.state.store(state, Ordering::Release);
    }
}

/// What the ring made of one waiting file.
pub(crate) enum Found<'a> {
    /// The whole file.
    Whole(&'a [u8]),
    /// The first bytes of a larger file, and the file, positioned after them.
    Head(&'a [u8], File),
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
    /// Listing indexes of the waiting files, in visiting order.
    pending: Vec<usize>,
    /// The last batch asked for `O_NOATIME`.
    noatime: bool,
    /// The last batch went through the ring, not the ordinary path.
    read_ring: bool,
    /// Whether the directory in the walk is on a filesystem the ring may read, once known.
    local: Option<bool>,
}

impl Prefetcher {
    /// A prefetcher whose ring comes on first use.
    pub(crate) fn new() -> Self {
        Self {
            ring: Ring::Unmade,
            pending: Vec::with_capacity(BATCH_FILES),
            noatime: false,
            read_ring: false,
            local: None,
        }
    }

    /// Starts a directory: its filesystem is looked up again at the first batch.
    pub(crate) fn begin_directory(&mut self) {
        assert!(self.pending.is_empty(), "the last directory was flushed");
        self.local = None;
    }

    fn make_ring() -> Ring {
        match UringBatcher::try_new(BATCH_FILES, BUF_BYTES) {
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

    /// Reads every waiting file of the directory `dir`, when the ring pays.
    pub(crate) fn read(
        &mut self,
        dir: BorrowedFd<'_>,
        entries: &DirEntries,
        noatime: bool,
        verdict: &Verdict,
    ) {
        assert!(!self.pending.is_empty(), "a batch holds a file");
        let mut names = [c""; BATCH_FILES];
        for (name, &index) in names.iter_mut().zip(&self.pending) {
            *name = entries.name_cstr(index);
            assert!(!CStr::is_empty(name), "a name is never empty");
        }
        self.noatime = noatime;
        self.read_ring = false;
        if self.pending.len() < MIN_BATCH_FILES || !self.directory_is_local(dir) {
            return;
        }
        let batch = &names[..self.pending.len()];
        match verdict.get() {
            NO_RING | TRIAL => return,
            UNDECIDED => {
                if !verdict.claim_trial() {
                    return;
                }
                let pays = self.trial(dir, batch);
                verdict.settle(pays);
                if !pays {
                    return;
                }
            }
            state => assert_eq!(state, USE_RING),
        }
        if matches!(self.ring, Ring::Unmade) {
            self.ring = Self::make_ring();
        }
        if let Ring::Ready(batcher) = &mut self.ring {
            batcher.read_batch(dir, batch, noatime);
            self.read_ring = true;
        }
    }

    /// Reads `batch` several times each way, and says whether the ring was clearly faster. The
    /// files are in the page cache after the first read, and the fastest time of each way counts.
    /// A ring that cannot be made does not pay.
    fn trial(&mut self, dir: BorrowedFd<'_>, batch: &[&CStr]) -> bool {
        assert!(batch.len() >= MIN_BATCH_FILES);
        if matches!(self.ring, Ring::Unmade) {
            self.ring = Self::make_ring();
        }
        let Ring::Ready(batcher) = &mut self.ring else {
            return false;
        };
        let mut scratch = vec![0_u8; BUF_BYTES];
        let mut ordinary = Duration::MAX;
        let mut ring = Duration::MAX;
        for _ in 0..TRIAL_ROUNDS {
            let start = Instant::now();
            for name in batch {
                read_ordinarily(dir, name, &mut scratch);
            }
            ordinary = ordinary.min(start.elapsed());
            let start = Instant::now();
            batcher.read_batch(dir, batch, false);
            ring = ring.min(start.elapsed());
        }
        ring_pays(ordinary, ring)
    }

    /// Asks the kernel once per directory. A failed lookup is not local.
    fn directory_is_local(&mut self, dir: BorrowedFd<'_>) -> bool {
        *self.local.get_or_insert_with(|| {
            fstatfs(dir).is_ok_and(|status| reads_whole_files(i128::from(status.f_type)))
        })
    }

    /// What the last [`read`](Self::read) found for waiting file `slot`. Ask for each slot
    /// once: a file that is handed out is not handed out again.
    pub(crate) fn found(&mut self, slot: usize) -> Found<'_> {
        assert!(slot < self.pending.len());
        let Ring::Ready(batcher) = &mut self.ring else {
            return Found::Fallback;
        };
        if !self.read_ring {
            return Found::Fallback;
        }
        match batcher.take(slot) {
            Outcome::Whole(bytes) => Found::Whole(bytes),
            Outcome::Head(bytes, fd) => Found::Head(bytes, File::from(fd)),
            Outcome::Failed(errno) if self.noatime && errno == Errno::PERM.raw_os_error() => {
                Found::NoAtime
            }
            Outcome::Failed(_) => Found::Fallback,
        }
    }
}

/// Opens, reads the first bytes of, and closes one file with three ordinary calls.
fn read_ordinarily(dir: BorrowedFd<'_>, name: &CStr, scratch: &mut [u8]) {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC;
    if let Ok(file) = openat(dir, name, flags, Mode::empty()) {
        rustix::io::read(&file, scratch).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_is_used_only_when_clearly_faster() {
        let us = Duration::from_micros;
        assert!(ring_pays(us(100), us(60)));
        assert!(ring_pays(us(100), us(70)));
        assert!(!ring_pays(us(100), us(71)));
        assert!(!ring_pays(us(100), us(85)));
        assert!(!ring_pays(us(100), us(100)));
        assert!(!ring_pays(us(100), us(150)));
    }

    #[test]
    fn one_trial_settles_the_verdict_for_everyone() {
        let verdict = Verdict::new(Readahead::Auto);
        assert!(verdict.claim_trial());
        assert!(!verdict.claim_trial(), "a second worker does not try");
        assert_eq!(verdict.get(), TRIAL);
        verdict.settle(false);
        assert_eq!(verdict.get(), NO_RING);
        assert!(!verdict.claim_trial());
        assert_eq!(Verdict::new(Readahead::Always).get(), USE_RING);
    }

    #[test]
    fn only_local_filesystems_read_whole_files() {
        for magic in [
            0xEF53_i128,
            0x9123_683E,
            0x5846_5342,
            0x0102_1994,
            0xCA45_1A4E,
        ] {
            assert!(reads_whole_files(magic), "{magic:x}");
        }
        // Sign-extended, as a 32-bit `f_type` reports `f2fs`.
        assert!(reads_whole_files(-i128::from(0x0D0A_DFF0_u32)));
        let network_and_virtual = [
            0x6969,      // nfs
            0x6573_5546, // fuse
            0x0102_1997, // 9p
            0xFF53_4D42, // cifs
            0xFE53_4D42, // smb2
            0x9FA0,      // proc
            0x6265_6572, // sysfs
            0x794C_7630, // overlayfs
            0,
        ];
        for magic in network_and_virtual {
            assert!(!reads_whole_files(magic), "{magic:x}");
        }
    }

    #[test]
    fn a_procfs_directory_is_not_local() {
        let proc = std::fs::File::open("/proc/sys/vm").unwrap();
        let mut prefetcher = Prefetcher::new();
        assert!(!prefetcher.directory_is_local(std::os::fd::AsFd::as_fd(&proc)));
        // The answer holds until the next directory starts.
        assert_eq!(prefetcher.local, Some(false));
        prefetcher.begin_directory();
        assert_eq!(prefetcher.local, None);
    }
}
