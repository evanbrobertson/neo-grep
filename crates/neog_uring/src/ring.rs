//! The audited `io_uring` wrapper. This is the only file in the workspace that may hold `unsafe`.
//!
//! # Invariants
//!
//! Three things make the `unsafe` calls sound, and each is asserted where it matters:
//!
//! 1. **The buffers outlive the ring's use of them.** `buffers` is a boxed slice that never
//!    moves or grows, it is registered once with the kernel, and `ring` is declared before it,
//!    so the ring (and its registration) drops first.
//! 2. **No request outlives `read_batch`.** `read_batch` queues `2 * n` requests, reaps exactly
//!    `2 * n` completions, then queues one install request per file that filled its buffer and
//!    reaps those, so the names it was given are valid while the kernel reads them. A ring
//!    error it cannot recover from panics. The release profile aborts on a panic, and
//!    `InFlightGuard` aborts on an unwind (tests and debug builds), so neither returns with
//!    requests in flight.
//! 3. **No slice of a buffer exists while the kernel can write it.** [`UringBatcher::take`]
//!    borrows the batcher mutably, so a slice ends before the next `read_batch` (which needs
//!    `&mut`) can start.
//!
//! Per file `i` the chain is `OpenAt` into fixed file slot `i` (`IO_LINK`), then `ReadFixed`
//! from slot `i` into buffer `i`. Nothing closes the slot: the next batch's `OpenAt` into it
//! replaces the file, and the ring's drop closes the rest. When the open fails, the kernel
//! cancels the read. A file that fills its buffer may hold more, so `FixedFdInstall` turns its
//! slot into an ordinary descriptor, positioned after the bytes already read, and the caller
//! reads the rest from it: each file is opened once and each byte read once.

#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};

use io_uring::squeue::{Entry, Flags};
use io_uring::types::{DestinationSlot, Fd, Fixed};
use io_uring::{IoUring, Probe, opcode};

/// Files one batch reads at most, and what `neog` asks for.
pub const SLOTS: usize = 16;

/// Bytes each slot reads at most. A file this large or larger is `TooLarge`.
pub const BUF_BYTES: usize = 64 * 1024;

/// The most slots a batcher accepts.
pub const MAX_SLOTS: usize = 64;

const OPS_PER_FILE: usize = 2;
const MAX_BUF_BYTES: usize = 1 << 30;
const PAGE_BYTES: usize = 4096;
/// The smallest buffer worth registering: below it, too many files take the slow path.
pub const MIN_BUF_BYTES: usize = 8 * 1024;
/// Bounds the retries of `io_uring_enter` after `EINTR`, `EAGAIN`, or `EBUSY`.
const MAX_ENTER_ATTEMPTS: u32 = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Open = 0,
    Read = 1,
    Install = 2,
}

fn encode(slot: usize, op: Op) -> u64 {
    assert!(slot < MAX_SLOTS, "a slot is below MAX_SLOTS");
    (u64::try_from(slot).unwrap_or(u64::MAX) << 2) | op as u64
}

fn decode(user_data: u64, count: usize) -> (usize, Op) {
    let slot = usize::try_from(user_data >> 2).unwrap_or(usize::MAX);
    assert!(slot < count, "a completion names a slot of this batch");
    let op = match user_data & 3 {
        0 => Op::Open,
        1 => Op::Read,
        2 => Op::Install,
        _ => panic!("a completion names a known request"),
    };
    (slot, op)
}

/// Aborts the process when dropped while armed. An unwinding panic would otherwise free the
/// names and buffers the kernel may still read or write (invariant 2).
struct InFlightGuard(bool);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if self.0 {
            std::process::abort();
        }
    }
}

/// What one file's requests produced, indexed by [`Op`].
#[derive(Debug, Clone, Copy, Default)]
struct SlotResult {
    results: [Option<i32>; 3],
}

/// What a batch found in one slot.
#[derive(Debug)]
pub enum Outcome<'a> {
    /// The whole file, which is shorter than the buffer.
    Whole(&'a [u8]),
    /// The file fills the buffer and may hold more: its first bytes, and the open file, whose
    /// position is right after them. Read the rest from it.
    Head(&'a [u8], OwnedFd),
    /// The open, the read, or the install failed with this positive `errno`.
    Failed(i32),
}

/// Reads batches of small files with one `io_uring_enter` call per batch, and one more when a
/// file in it fills its buffer.
pub struct UringBatcher {
    // Declared first so that it drops first: see invariant 1.
    ring: IoUring,
    buffers: Box<[u8]>,
    slots: usize,
    buf_bytes: usize,
    results: Vec<SlotResult>,
    /// The descriptor of each slot whose file filled its buffer, until `take` hands it out.
    installed: Vec<Option<OwnedFd>>,
    /// Files in the last batch, or 0 before the first one.
    count: usize,
}

impl UringBatcher {
    /// Sets up a ring with `slots` file slots and as many `buf_bytes` buffers. Returns `None`
    /// when the kernel or a sandbox refuses any step, so the caller can read files the usual way.
    pub fn try_new(slots: usize, buf_bytes: usize) -> Option<Self> {
        assert!(
            (1..=MAX_SLOTS).contains(&slots),
            "slots is in 1..=MAX_SLOTS"
        );
        assert!(buf_bytes > 0 && buf_bytes <= MAX_BUF_BYTES);
        assert!(
            buf_bytes.is_multiple_of(PAGE_BYTES),
            "a buffer is whole pages"
        );
        let entries = u32::try_from((slots * OPS_PER_FILE).next_power_of_two()).ok()?;
        // One thread issues and reaps every request, so completions can wait for the next
        // `io_uring_enter` instead of interrupting the thread. Older kernels lack the flags.
        let mut ring = IoUring::builder()
            .setup_single_issuer()
            .setup_defer_taskrun()
            .build(entries)
            .or_else(|_| IoUring::new(entries))
            .ok()?;
        let mut probe = Probe::new();
        ring.submitter().register_probe(&mut probe).ok()?;
        let supported = [
            opcode::OpenAt::CODE,
            opcode::ReadFixed::CODE,
            opcode::FixedFdInstall::CODE,
        ];
        if !supported.iter().all(|code| probe.is_supported(*code)) {
            return None;
        }
        ring.submitter()
            .register_files_sparse(u32::try_from(slots).ok()?)
            .ok()?;
        let mut buffers = vec![0_u8; slots * buf_bytes].into_boxed_slice();
        register(&ring, &mut buffers, slots, buf_bytes)?;
        assert!(ring.submission().capacity() >= slots * OPS_PER_FILE);
        Some(Self {
            ring,
            buffers,
            slots,
            buf_bytes,
            results: vec![SlotResult::default(); slots],
            installed: (0..slots).map(|_| None).collect(),
            count: 0,
        })
    }

    /// Opens and reads `names` in the directory `dir`, all in one kernel call, plus one more
    /// when a file fills its buffer. Look at each file with [`take`](Self::take). `noatime`
    /// asks for `O_NOATIME`, which the kernel refuses with `EPERM` for a file the caller does
    /// not own.
    pub fn read_batch(&mut self, dir: BorrowedFd<'_>, names: &[&CStr], noatime: bool) {
        assert!(!names.is_empty(), "a batch holds a file");
        assert!(names.len() <= self.slots, "a batch fits the slots");
        for name in names {
            assert!(!name.is_empty(), "a name is never empty");
            assert!(!name.to_bytes().contains(&b'/'), "a name is one component");
        }
        self.count = 0;
        self.results.fill(SlotResult::default());
        // A descriptor nobody took belongs to the last batch: close it.
        self.installed.fill_with(|| None);
        let mut guard = InFlightGuard(true);
        self.queue(dir, names, noatime);
        self.complete(names.len() * OPS_PER_FILE, names.len());
        let full = self.queue_installs(names.len());
        if full > 0 {
            self.complete(full, names.len());
        }
        // Every request of the batch was reaped: nothing is in flight.
        guard.0 = false;
        self.count = names.len();
    }

    /// What the last batch found in slot `slot`, the position of the file in `names`. A
    /// [`Outcome::Head`] hands out the open file once: ask for that slot again and it panics.
    pub fn take(&mut self, slot: usize) -> Outcome<'_> {
        assert!(slot < self.count, "the slot is in the last batch");
        let [open, read, install] = self.results[slot].results;
        let (Some(open), Some(read)) = (open, read) else {
            panic!("every request of a finished batch completed");
        };
        if open < 0 {
            return Outcome::Failed(-open);
        }
        assert_eq!(open, 0, "a fixed-slot open returns zero");
        if read < 0 {
            return Outcome::Failed(-read);
        }
        let length = usize::try_from(read).unwrap_or(usize::MAX);
        assert!(length <= self.buf_bytes, "a read never exceeds its buffer");
        let start = slot * self.buf_bytes;
        let head = &self.buffers[start..start + length];
        if length < self.buf_bytes {
            assert!(
                install.is_none(),
                "only a full buffer asks for a descriptor"
            );
            return Outcome::Whole(head);
        }
        match install {
            Some(error) if error < 0 => Outcome::Failed(-error),
            Some(_) => {
                let Some(file) = self.installed[slot].take() else {
                    panic!("a descriptor is handed out once");
                };
                Outcome::Head(head, file)
            }
            None => panic!("a full buffer asked for a descriptor"),
        }
    }

    /// Files per batch.
    pub fn slots(&self) -> usize {
        self.slots
    }

    fn queue(&mut self, dir: BorrowedFd<'_>, names: &[&CStr], noatime: bool) {
        // The kernel refuses `O_CLOEXEC` with a file slot, and a slot is never inherited anyway.
        let mut flags = libc::O_RDONLY;
        if noatime {
            flags |= libc::O_NOATIME;
        }
        let base = self.buffers.as_mut_ptr();
        let length = u32::try_from(self.buf_bytes).unwrap_or(u32::MAX);
        let mut queue = self.ring.submission();
        assert!(queue.is_empty(), "no request is left from an earlier batch");
        assert!(queue.capacity() >= names.len() * OPS_PER_FILE);
        for (slot, name) in names.iter().enumerate() {
            let target = u32::try_from(slot).unwrap_or(u32::MAX);
            let index = u16::try_from(slot).unwrap_or(u16::MAX);
            assert!(slot < self.slots && index < u16::MAX);
            let Ok(dest) = DestinationSlot::try_from_slot_target(target) else {
                panic!("a slot fits a file index");
            };
            // SAFETY: the offset stays inside `buffers`, which holds `slots * buf_bytes` bytes.
            let buffer = unsafe { base.add(slot * self.buf_bytes) };
            // Opening into an occupied slot replaces its file, which closes the last batch's.
            let open = opcode::OpenAt::new(Fd(dir.as_raw_fd()), name.as_ptr())
                .flags(flags)
                .file_index(Some(dest))
                .build()
                .flags(Flags::IO_LINK)
                .user_data(encode(slot, Op::Open));
            // An offset of -1 reads at the file position and moves it, so a descriptor
            // installed afterwards continues where this read stopped.
            let read = opcode::ReadFixed::new(Fixed(target), buffer, length, index)
                .offset(u64::MAX)
                .build()
                .user_data(encode(slot, Op::Read));
            for entry in [&open, &read] {
                push(&mut queue, entry);
            }
        }
        assert_eq!(queue.len(), names.len() * OPS_PER_FILE);
    }

    /// Queues an install request for each slot whose read filled its buffer, and returns how
    /// many. Their results are final, so this runs after `complete` reaped the batch.
    fn queue_installs(&mut self, count: usize) -> usize {
        let mut queue = self.ring.submission();
        assert!(queue.is_empty(), "the batch's requests were all reaped");
        let mut queued = 0;
        for slot in 0..count {
            let [Some(0), Some(read), None] = self.results[slot].results else {
                continue;
            };
            if usize::try_from(read).ok() != Some(self.buf_bytes) {
                continue;
            }
            let target = u32::try_from(slot).unwrap_or(u32::MAX);
            let install = opcode::FixedFdInstall::new(Fixed(target), 0)
                .build()
                .user_data(encode(slot, Op::Install));
            push(&mut queue, &install);
            queued += 1;
        }
        assert_eq!(queue.len(), queued);
        queued
    }

    /// Submits the queue and waits for `total` completions of a batch of `count` files.
    fn complete(&mut self, total: usize, count: usize) {
        assert!(total > 0, "a wait has something to wait for");
        let mut reaped = 0;
        for _ in 0..MAX_ENTER_ATTEMPTS {
            match self.ring.submit_and_wait(total - reaped) {
                Ok(_) => {}
                Err(error) if retryable(&error) => {}
                Err(error) => panic!("io_uring_enter failed with requests in flight: {error}"),
            }
            reaped += self.reap(count);
            assert!(reaped <= total, "no completion arrives twice");
            if reaped == total {
                assert!(self.ring.submission().is_empty());
                assert!(self.ring.completion().is_empty());
                return;
            }
        }
        panic!("io_uring_enter did not finish a batch of {count} files");
    }

    /// Takes every completion that is ready and returns how many.
    fn reap(&mut self, count: usize) -> usize {
        let Self {
            ring,
            results,
            installed,
            ..
        } = self;
        let mut taken = 0;
        let mut queue = ring.completion();
        queue.sync();
        for entry in &mut queue {
            let (slot, op) = decode(entry.user_data(), count);
            let cell = &mut results[slot].results[op as usize];
            assert!(cell.is_none(), "a request completes once");
            *cell = Some(entry.result());
            if op == Op::Install && entry.result() >= 0 {
                assert!(installed[slot].is_none(), "a slot installs once per batch");
                // SAFETY: a successful install returns a descriptor the kernel just made, which
                // nothing else owns or has closed.
                installed[slot] = Some(unsafe { OwnedFd::from_raw_fd(entry.result()) });
            }
            taken += 1;
        }
        taken
    }
}

/// The buffer size for each of `slots` slots when `workers` rings register buffers at once.
///
/// The kernel charges registered buffers to `RLIMIT_MEMLOCK` of the whole process (8 MiB by
/// default), and refuses a registration past it with `ENOMEM`. This takes three quarters of
/// the limit, splits it evenly, and rounds down to whole pages, so no worker is left without a
/// ring. Returns `None` when that is below [`MIN_BUF_BYTES`], and `max_bytes` at most.
pub fn buf_bytes_for(workers: usize, slots: usize, max_bytes: usize) -> Option<usize> {
    assert!(workers >= 1 && (1..=MAX_SLOTS).contains(&slots));
    assert!(max_bytes.is_multiple_of(PAGE_BYTES) && max_bytes >= MIN_BUF_BYTES);
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a valid, writable `rlimit` that lives across the call.
    let status = unsafe { libc::getrlimit(libc::RLIMIT_MEMLOCK, &raw mut limit) };
    if status != 0 {
        return None;
    }
    if limit.rlim_cur == libc::RLIM_INFINITY {
        return Some(max_bytes);
    }
    let budget = usize::try_from(limit.rlim_cur / 4 * 3).unwrap_or(usize::MAX);
    let each = budget / workers / slots / PAGE_BYTES * PAGE_BYTES;
    (each >= MIN_BUF_BYTES).then_some(each.min(max_bytes))
}

fn retryable(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Interrupted
        || matches!(error.raw_os_error(), Some(libc::EAGAIN | libc::EBUSY))
}

fn push(queue: &mut io_uring::SubmissionQueue<'_>, entry: &Entry) {
    // SAFETY: `entry` points at a name that `read_batch` borrows until it has reaped every
    // completion (invariant 2), and at a buffer registered with the ring (invariant 1). The
    // file slot, buffer index, and length were checked against the batch.
    let pushed = unsafe { queue.push(entry) };
    assert!(pushed.is_ok(), "the queue holds three requests per slot");
}

/// Registers one buffer per slot. Returns `None` when the kernel refuses.
fn register(ring: &IoUring, buffers: &mut [u8], slots: usize, buf_bytes: usize) -> Option<()> {
    assert_eq!(buffers.len(), slots * buf_bytes);
    let base = buffers.as_mut_ptr();
    let vectors: Vec<libc::iovec> = (0..slots)
        .map(|slot| libc::iovec {
            // SAFETY: the offset stays inside `buffers`.
            iov_base: unsafe { base.add(slot * buf_bytes) }.cast(),
            iov_len: buf_bytes,
        })
        .collect();
    assert_eq!(vectors.len(), slots);
    // SAFETY: every vector lies inside `buffers`, which the batcher keeps alive, unmoved, and
    // unresized for as long as `ring` exists (invariant 1).
    unsafe { ring.submitter().register_buffers(&vectors) }.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::Command;

    const PROBE: &str = "NEOG_URING_GUARD_PROBE";

    #[test]
    fn an_armed_guard_aborts_when_a_panic_unwinds() {
        if std::env::var_os(PROBE).is_some() {
            let _guard = InFlightGuard(true);
            panic!("a request is in flight");
        }
        let exe = std::env::current_exe().unwrap();
        let status = Command::new(exe)
            .args([
                "--exact",
                "ring::tests::an_armed_guard_aborts_when_a_panic_unwinds",
            ])
            .env(PROBE, "1")
            .status()
            .unwrap();
        assert_eq!(status.signal(), Some(libc::SIGABRT));
    }

    #[test]
    fn a_disarmed_guard_does_nothing() {
        let mut guard = InFlightGuard(true);
        guard.0 = false;
        drop(guard);
    }
}
