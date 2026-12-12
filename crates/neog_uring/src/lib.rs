//! `neog_uring`: batched small-file reads through Linux `io_uring`.
//!
//! One [`UringBatcher`] opens, reads, and closes up to [`SLOTS`] files in a single
//! `io_uring_enter` call. Each file is a chain of three linked requests: `openat` into a
//! registered file slot, `read_fixed` into a registered buffer, and `close` of the slot.
//!
//! This crate holds the only `unsafe` code of the workspace, and all of it sits in `ring.rs`.
//! The rest of `neog` stays `#![deny(unsafe_code)]`, and builds this crate only when the
//! `io-uring` feature asks for it. Every way the kernel can refuse (`EPERM` under seccomp,
//! `ENOSYS`, `ENOMEM`, an old kernel) makes [`UringBatcher::try_new`] return `None`, and the
//! caller then reads files with ordinary system calls.

#![deny(unsafe_code)]

#[cfg(target_os = "linux")]
mod ring;

#[cfg(target_os = "linux")]
pub use ring::{BUF_BYTES, MAX_SLOTS, MIN_BUF_BYTES, Outcome, SLOTS, UringBatcher, buf_bytes_for};
