//! Shared contracts for the `neog` workspace: limits, layouts, configs, and traits.
//!
//! This crate depends on `std` only. Every other crate builds against it, so a change here is
//! a change to every crate. Milestone 0 freezes it: later milestones add code to their own
//! crates and leave this one alone.

#![forbid(unsafe_code)]

pub mod arena;
pub mod config;
pub mod counters;
pub mod diagnostic;
pub mod limits;
pub mod luts;
pub mod replacement;
pub mod stats;
pub mod traits;
pub mod types;

pub use arena::{CaptureSlots, IoArena, IoArenaConfig, PathScratch};
pub use config::{
    BinaryMode, BufferMode, CaseMode, ColorChoice, ColorScope, ColorSpec, ColorValue,
    ContextConfig, EncodingMode, GlobPattern, HyperlinkFormat, HyperlinkSegment, HyperlinkVariable,
    IgnoreFlags, InFileDelimiter, InFileSpec, OutputMode, PrinterConfig, RegexEngineChoice,
    SearchConfig, SearchFastPath, SearchTarget, SortConfig, SortDirection, SortField, SummaryKind,
    TypeConfig, TypeDef, TypeEdit, WalkConfig, WalkControl, effective_binary_mode,
};
pub use counters::{Counter, TestCounters};
pub use diagnostic::{Diagnostic, ErrorSink, PROGRAM_NAME, Severity};
pub use luts::{ASCII_LOWER_LUT, BYTE_FREQ_RANK, JSON_ESCAPE_LUT, WORD_BYTE_LUT};
pub use replacement::{InterpolateContext, ReplacementSegment, ReplacementTemplate};
pub use stats::{FileStats, SearchStats, nanos_of};
pub use traits::{OutputSink, PrinterSink};
pub use types::{
    ByteOffset, CachePadded, FileId, FileOffset, LINE_FLAG_CONTINUATION, LINE_FLAG_FINAL,
    LINE_FLAG_HAS_CRLF, LineKind, LineMatchRecord, LineNumber, MatchBatchView, MatchLineView,
    MatchSpan, PatternId,
};
