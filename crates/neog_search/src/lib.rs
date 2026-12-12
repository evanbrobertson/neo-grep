//! `neog_search`: the per-file search loop.
//!
//! `WorkerContext::search_target` reads one file through a 256 KiB buffer, sniffs each
//! 64 KiB window for NUL, searches it in 32 KiB sub-windows, and hands lines to a
//! `PrinterSink`. The loop is generic over the engine, the printer, and the sink, so a
//! search makes no dynamic calls and, once the worker is built, no allocations.
//!
//! A regular file of 16 MiB or more is read ahead by two or three helper threads that
//! `pread` 512 KiB chunks and look for NUL in them (`prefetch`), because safe code cannot map
//! a file and one `read()` copy costs more than the scan after it. A printer that ignores
//! match spans (`PrinterSink::needs_match_spans`) gets each matching line without a search
//! for the matches after the first.
//!
//! The search follows `rg 16.0.0` (`grep-searcher`): context, `-m`, `--passthru`,
//! `--stop-on-nonmatch`, binary detection, BOM stripping and `-E`, and `-U`.

#![deny(unsafe_code)]

mod chunk;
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
mod split;

pub use error::SearchError;
pub use runner::{ReaderInput, SearchRunner, WorkerContext};
