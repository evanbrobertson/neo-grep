//! `neog_search`: the per-file search loop.
//!
//! `WorkerContext::search_target` reads one file through a 256 KiB buffer, sniffs each
//! 64 KiB window for NUL, searches it in 32 KiB sub-windows, and hands lines to a
//! `PrinterSink`. The loop is generic over the engine, the printer, and the sink, so a
//! search makes no dynamic calls and, once the worker is built, no allocations.
//!
//! The search follows `rg 16.0.0` (`grep-searcher`): context, `-m`, `--passthru`,
//! `--stop-on-nonmatch`, binary detection, BOM stripping and `-E`, and `-U`.

#![deny(unsafe_code)]

mod context;
mod core;
mod emit;
mod error;
mod fast;
mod feed;
mod lineloop;
mod lines;
mod multiline;
mod plan;
mod prefetch;
mod runner;
mod spans;

pub use error::SearchError;
pub use runner::{ReaderInput, SearchRunner, WorkerContext};
