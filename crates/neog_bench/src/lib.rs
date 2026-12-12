//! Benchmark support for `neog`: fixtures shared by the Criterion benches and the
//! allocation-budget test.
//!
//! Milestone 0 stub. The corpus presets land in Milestone 3. This crate depends on the library
//! crates and never on the `neog` binary, so it never inherits the binary's allocator.

#![deny(unsafe_code)]
