//! The `neog` binary: a thin entry point that wires the library crates together.
//!
//! Milestone 0 installs the allocator and exits. Milestone 2 adds the pipeline.

#![deny(unsafe_code)]

use std::process::ExitCode;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    ExitCode::SUCCESS
}
