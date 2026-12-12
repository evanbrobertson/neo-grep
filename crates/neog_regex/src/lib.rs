//! `neog_regex`: pattern compilation and match engines.
//!
//! `compile_engine` turns a `SearchConfig` into a `CompiledEngine`. The search loop
//! matches on `CompiledEngine::engine` once per file and runs a loop built for the concrete
//! engine type, so a match call never goes through dynamic dispatch.
//!
//! Lowering follows `rg 16.0.0` (`grep-regex`): patterns join as `(?:p1)|(?:p2)`, smart
//! case reads the pattern's literals, a line-oriented pattern may not match the line
//! terminator, `\A` and `\z` become line anchors, and `-w` and `-x` wrap the HIR.

#![deny(unsafe_code)]

mod automata;
mod compile;
mod error;
mod literal;
mod lower;
mod ops;
mod props;
mod scratch;

pub use automata::RegexAutomataEngine;
pub use compile::{CompiledEngine, SearchEngine, compile_engine};
pub use error::CompileError;
pub use literal::{
    AsciiCaseInsensitiveEngine, MultiLiteralEngine, SingleLiteralEngine, is_pure_ascii,
};
pub use ops::{EngineOps, MatchRange};
pub use props::PatternProps;
pub use scratch::SearchScratch;
