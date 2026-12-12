//! `neog_flags`: table-driven command-line parsing with `rg 16.0.0` semantics.
//!
//! `parse_args` takes the arguments after the program name, a `CliEnv` describing the
//! process, and an `ErrorSink` for warnings. It reads `RIPGREP_CONFIG_PATH`, applies every
//! flag in order so the last one wins, and returns the frozen `WalkConfig`, `SearchConfig`,
//! and `PrinterConfig` with every default, negation, and implication resolved.
//!
//! Every flag is one row in a static table (`flags::FLAGS`); no function here grows with the
//! number of flags.
//!
//! # What the configs promise
//!
//! - `PrinterConfig::color_choice` is never `Auto`: `--color=auto` is already `Always` (a
//!   terminal that allows colour) or `Never`. `NO_COLOR` counts when set, even to an empty
//!   string, as `rg` does.
//! - `PrinterConfig::color_specs` holds one complete style for each scope that differs from
//!   the default, with the defaults already merged in.
//! - `WalkConfig::globs` lists the `-g` and `-G` globs first and the `--iglob` globs after
//!   them, because `rg` builds its override set in that order.
//! - `WalkConfig::search_stdin` is set for an explicit `-` and for an implicit stdin search.
//!   `paths` never holds `-`. Entries of `--in` lists follow `paths`; the walker expands the
//!   lists.
//! - A `--type-add 'name:include:a,b'` is kept as one `include:a,b` glob, because expanding it
//!   needs the type table. The type names given to `-t` and `-T` are not checked here.
//! - `SearchConfig::fast_path` reflects the command line only. The searcher still checks the
//!   regex-dependent rules and falls back to the general loop.
//! - `-q` with `--files-without-match` becomes `SummaryKind::Quiet`, and
//!   `ParsedArgs::files_without_match` tells the binary that the exit status follows the files
//!   without a match.

#![forbid(unsafe_code)]

mod colors;
mod config_file;
mod encoding;
mod env;
mod error;
mod flags;
mod hyperlink;
mod inputs;
mod lexer;
mod low;
mod resolve;
mod setters;
mod table;
mod values;

use std::ffi::OsString;

use neog_common::{ErrorSink, PrinterConfig, SearchConfig, WalkConfig};

pub use env::CliEnv;
pub use error::ParseError;

/// What the program should do after parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    /// Search for the patterns.
    Search,
    /// `--files`: list the files that would be searched.
    Files,
    /// `--type-list`: print the file type table.
    TypeList,
    /// `-h`: short help.
    HelpShort,
    /// `--help`: long help.
    HelpLong,
    /// `-V` and `--version`.
    Version,
    /// `--pcre2-version`.
    Pcre2Version,
}

/// The result of parsing: a mode and the configs for it.
///
/// For `HelpShort`, `HelpLong`, `Version`, and `Pcre2Version` the configs are defaults. For
/// `TypeList` only `walk.types` is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedArgs {
    /// What to do.
    pub mode: RunMode,
    /// Walker settings.
    pub walk: WalkConfig,
    /// Searcher and regex settings.
    pub search: SearchConfig,
    /// Printer settings.
    pub printer: PrinterConfig,
    /// `--debug` or `--trace`.
    pub debug: bool,
    /// `--trace`.
    pub trace: bool,
    /// `--files-without-match` is the last listing mode, even under `-q`, which prints
    /// nothing. The exit status then follows the files without a match.
    pub files_without_match: bool,
    /// Stdout is a terminal. A run that writes to a terminal flushes each file as it finishes.
    pub is_stdout_tty: bool,
}

/// Reads `RIPGREP_CONFIG_PATH` unless `--no-config` appears before `--`, and returns the
/// config arguments to put in front of the command line.
fn config_args(cli_tokens: &[lexer::Token], env: &CliEnv, error_sink: &ErrorSink) -> Vec<OsString> {
    let no_config = cli_tokens
        .iter()
        .any(|token| matches!(token, lexer::Token::Flag { spec, .. } if table::is_no_config(spec)));
    let args = match &env.ripgrep_config_path {
        Some(path) if !no_config && !path.is_empty() => {
            config_file::read_config_args(path, error_sink)
        }
        _ => Vec::new(),
    };
    assert!(
        !no_config || args.is_empty(),
        "--no-config means no config arguments"
    );
    assert!(
        args.iter().all(|arg| !arg.is_empty()),
        "an empty line is never an argument"
    );
    args
}

/// Parses `raw_args`, which exclude `argv[0]`.
///
/// Config-file arguments come first, so a flag on the command line overrides the same flag
/// in the file. An unreadable config file is a warning on `error_sink`, never an error.
pub fn parse_args(
    raw_args: &[OsString],
    env: &CliEnv,
    error_sink: &ErrorSink,
) -> Result<ParsedArgs, ParseError> {
    let cli_tokens = lexer::tokenize(raw_args)?;
    let prefix = config_args(&cli_tokens, env, error_sink);
    let tokens = if prefix.is_empty() {
        cli_tokens
    } else {
        let combined: Vec<OsString> = prefix.into_iter().chain(raw_args.iter().cloned()).collect();
        lexer::tokenize(&combined)?
    };
    let mut state = low::LowArgs::new();
    for token in tokens {
        apply_token(&mut state, token)?;
    }
    let parsed = resolve::resolve(state, env)?;
    assert!(!parsed.trace || parsed.debug, "--trace implies --debug");
    assert_eq!(parsed.mode == RunMode::Files, parsed.walk.files_only);
    assert!(parsed.walk.threads >= 1, "at least one worker");
    Ok(parsed)
}

/// Applies one token to the parse state.
fn apply_token(state: &mut low::LowArgs, token: lexer::Token) -> Result<(), ParseError> {
    if let lexer::Token::Flag { spelled, .. } = &token {
        assert!(
            spelled.starts_with('-'),
            "a spelled flag starts with a dash"
        );
    }
    let positionals = state.positional.len();
    let applied = match token {
        lexer::Token::Positional(argument) => {
            state.positional.push(argument);
            Ok(())
        }
        lexer::Token::Flag {
            spec,
            value,
            spelled,
        } => match (spec.handler, value) {
            (table::Handler::Switch(apply), None) => {
                apply(state);
                Ok(())
            }
            (table::Handler::TrySwitch(apply), None) => {
                apply(state).map_err(|detail| ParseError::bad_value(&spelled, &detail))
            }
            (table::Handler::Text(apply), Some(value)) => {
                apply(state, &value);
                Ok(())
            }
            (table::Handler::Value(apply), Some(value)) => {
                apply(state, &value).map_err(|detail| ParseError::bad_value(&spelled, &detail))
            }
            _ => Err(ParseError::new(format!("internal error parsing {spelled}"))),
        },
    };
    assert!(
        state.positional.len() <= positionals + 1,
        "a token adds at most one positional"
    );
    applied
}

/// Parses the process arguments and environment.
pub fn parse_from_env(error_sink: &ErrorSink) -> Result<ParsedArgs, ParseError> {
    let raw_args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let env = CliEnv::from_process();
    assert!(env.available_parallelism >= 1);
    parse_args(&raw_args, &env, error_sink)
}
