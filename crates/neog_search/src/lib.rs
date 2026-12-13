//! `neog_search`: the per-file search loop.
//!
//! `WorkerContext::search_target` reads one file through a 256 KiB buffer (its first read asks
//! for one 64 KiB window when nothing reads the file ahead), sniffs each
//! 64 KiB window for NUL, searches it in 32 KiB sub-windows, and hands lines to a
//! `PrinterSink`. The loop is generic over the engine, the printer, and the sink, so a
//! search makes no dynamic calls and, once the worker is built, no allocations.
//!
//! A regular file of 16 MiB or more is read ahead by two or three helper threads that
//! `pread` 256 KiB chunks and look for NUL in them (`prefetch`), because one `read()` copy
//! costs more than the scan after it. The size of a file is asked for only once its first read
//! has filled the buffer, so a file of under 256 KiB, which is nearly every file of a tree,
//! costs no `statx`. A printer that ignores match spans (`PrinterSink::needs_match_spans`) gets
//! each matching line without a search for the matches after the first.
//!
//! `SearchRunner::set_file_threads` lets several threads search one regular file of 2 MiB or
//! more (`split`, `chunk`). Workers `pread` line-aligned chunks and search them with the
//! ordinary loops, and the searching thread replays what they recorded into the printer in
//! file order, so a printer and a sink see what a sequential search would have shown them.
//! A setting whose result depends on the lines before a line (context, `-m`, `-U`) or on a
//! decoder keeps the sequential loop, and so does a file that holds a NUL.
//!
//! Mapping a large file instead of reading it was measured (files of 20, 50 and 500 MiB searched
//! in chunks) and dropped: once a chunk read stops copying twice the file, a mapping is within
//! 5% of `pread` on the smaller files and 10% slower on 500 MiB, and it keeps the file resident
//! unless every chunk is dropped after its search. The chunk search therefore stays in safe code.
//!
//! The search follows `rg 16.0.0` (`grep-searcher`): context, `-m`, `--passthru`,
//! `--stop-on-nonmatch`, binary detection, BOM stripping and `-E`, and `-U`.

#![forbid(unsafe_code)]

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
mod stage;

pub use error::SearchError;
pub use runner::{ReaderInput, SearchRunner, WorkerContext};
