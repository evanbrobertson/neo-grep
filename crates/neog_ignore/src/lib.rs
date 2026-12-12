//! `neog_ignore`: ignore-file, glob, and file-type matching for the walker.
//!
//! The matcher reproduces `rg 16.0.0` and uses no glob crate. [`IgnoreRoot`] compiles the
//! command line once. [`IgnoreNode`] is an immutable, shared view of the rules that apply
//! inside one directory, so parallel workers never lock. When no rule on a chain needs a path,
//! [`IgnoreNode::match_basename`] decides from the entry name alone.
//!
//! Precedence, highest first: command-line globs and types, `.rgignore`, `.ignore`,
//! `.gitignore`, `.git/info/exclude`, the global gitignore, `--ignore-file`, hidden files. The
//! one exception to a strict order is `rg`'s own: a file type that rejects an entry beats a
//! `!` rule in an ignore file, and an ignore file never rejects what a command-line glob
//! includes.

#![forbid(unsafe_code)]

mod class;
mod decide;
mod ends;
mod error;
mod glob;
mod global;
mod hash;
mod node;
mod overrides;
mod ruleset;
mod type_table;
mod types;

pub use decide::{EntryRef, IgnoreDecision, MatchOutcome};
pub use error::{GlobError, GlobErrorKind, IgnoreError};
pub use glob::Glob;
pub use global::IgnoreEnv;
pub use node::{
    IgnoreNode, IgnoreRoot, LEVEL_CLI, LEVEL_EXCLUDE, LEVEL_EXPLICIT, LEVEL_GITIGNORE,
    LEVEL_GLOBAL, LEVEL_HIDDEN, LEVEL_IGNORE, LEVEL_RGIGNORE, SeenFlags,
};
pub use overrides::Overrides;
pub use ruleset::{Hit, RuleSet, RuleSetBuilder};
pub use types::{TypeMatcher, TypeTable, format_type_list};
