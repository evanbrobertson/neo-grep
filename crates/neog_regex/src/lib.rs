//! `neog_regex`: pattern compilation and match engines.
//!
//! `compile_engine` turns a `SearchConfig` into a `CompiledEngine`. The search loop
//! matches on `CompiledEngine::engine` once per file and runs a loop built for the concrete
//! engine type, so a match call never goes through dynamic dispatch.
//!
//! Lowering follows `rg 16.0.0` (`grep-regex`): patterns join as `(?:p1)|(?:p2)`, smart
//! case reads the pattern's literals, a line-oriented pattern may not match the line
//! terminator, `\A` and `\z` become line anchors, and `-w` and `-x` wrap the HIR.
//!
//! Selection order, first exact fit wins: a set of literals ignoring ASCII case, found by
//! the Teddy search of `neog_sys` (the pattern is an alternation of words, such as
//! `timeout|refused|reset` or `connection (lost|closed)` under `-i`, and no literal is
//! shorter than three bytes), one literal (`memmem`), one ASCII literal ignoring case, a
//! literal set (Aho-Corasick), a fixed-length run of byte classes
//! (`ShortBitapEngine`), a bounded pattern whose start state jumps to a rare byte
//! (`FlatTableDfaEngine`), and `regex-automata` for everything else. `compile_forced` builds
//! any custom engine on request, with `BoundedThompsonNfaEngine`, which only the DFA's
//! thrash fallback and the tests use. Every engine keeps all of its mutable state in
//! `SearchScratch`, reserved up front, so a search allocates nothing.
//!
//! A pattern that falls to `regex-automata` gets a prefilter when its matches cannot hold the
//! line terminator and every match contains a literal that does not start it, or a run of one
//! small byte class. `memmem` or a run probe finds the text, and the regex runs only on the
//! line around each hit. `EngineOps::find_line_hit` answers "which line matches" without
//! locating the match, for printers that do not show it.

#![forbid(unsafe_code)]

mod ascii;
mod automata;
mod bitap;
mod compile;
mod dfa;
mod dfa_build;
mod dfa_cache;
mod error;
mod literal;
mod lower;
mod nfa;
mod ops;
mod prefilter;
mod props;
mod scratch;
mod word;

pub use ascii::is_pure_ascii;
pub use automata::RegexAutomataEngine;
pub use bitap::ShortBitapEngine;
pub use compile::{CompiledEngine, ForcedEngine, SearchEngine, compile_engine, compile_forced};
pub use dfa::FlatTableDfaEngine;
pub use error::CompileError;
pub use literal::{AsciiCaseInsensitiveEngine, MultiLiteralEngine, SingleLiteralEngine};
pub use nfa::BoundedThompsonNfaEngine;
pub use ops::{EngineOps, MatchRange};
pub use props::PatternProps;
pub use scratch::SearchScratch;
