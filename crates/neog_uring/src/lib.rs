//! `neog_uring`: batched small-file reads through Linux `io_uring`.
//!
//! One [`UringBatcher`] opens and reads up to [`SLOTS`] files in a single `io_uring_enter` call.
//! Each file is a chain of two linked requests: `openat` into a registered file slot, and
//! `read_fixed` into a registered buffer. A file that fills its buffer is turned into an
//! ordinary descriptor, so the caller reads the rest of it without opening it again.
//!
//! This crate holds the only `unsafe` code of the workspace, and all of it sits in `ring.rs`.
//! The rest of `neog` stays `#![deny(unsafe_code)]`, and builds this crate only when the
//! `io-uring` feature asks for it. Every way the kernel can refuse (`EPERM` under seccomp,
//! `ENOSYS`, `ENOMEM`, a kernel before 6.8) makes [`UringBatcher::try_new`] return `None`, and the
//! caller then reads files with ordinary system calls.

#![deny(unsafe_code)]

#[cfg(target_os = "linux")]
mod ring;

#[cfg(target_os = "linux")]
pub use ring::{BUF_BYTES, MAX_SLOTS, MIN_BUF_BYTES, Outcome, SLOTS, UringBatcher, buf_bytes_for};
