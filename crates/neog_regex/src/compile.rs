//! Engine selection: turns a `SearchConfig` into the fastest engine that is exact for it.

use neog_common::SearchConfig;
use neog_common::config::RegexEngineChoice;
use regex_automata::MatchKind;
use regex_automata::meta::{Config, Regex};
use regex_automata::nfa::thompson::WhichCaptures;
use regex_syntax::hir::{Class, Hir, HirKind};

use crate::automata::RegexAutomataEngine;
use crate::error::CompileError;
use crate::literal::{AsciiCaseInsensitiveEngine, MultiLiteralEngine, SingleLiteralEngine};
use crate::lower::{Lowered, lower};
use crate::props::PatternProps;

/// The regex size limit `grep-regex` applies when `--regex-size-limit` is not given.
const DEFAULT_REGEX_SIZE_LIMIT_BYTES: usize = 100 * 1024 * 1024;

/// The lazy-DFA cache limit `grep-regex` applies when `--dfa-size-limit` is not given.
const DEFAULT_DFA_SIZE_LIMIT_BYTES: usize = 1000 * 1024 * 1024;

/// The Phase 1 engines. The search loop matches on this once per file and then runs a loop
/// built for the concrete engine.
#[derive(Debug, Clone)]
pub enum SearchEngine {
    /// One literal, found with `memmem`.
    SingleLiteral(SingleLiteralEngine),
    /// One ASCII needle ignoring ASCII case, found by its rarest byte.
    AsciiCaseInsensitiveLiteral(AsciiCaseInsensitiveEngine),
    /// Several literals, found with Aho-Corasick.
    MultiLiteral(Box<MultiLiteralEngine>),
    /// Everything else.
    RegexAutomata(Box<RegexAutomataEngine>),
}

impl SearchEngine {
    /// The regex behind the engine, when it has one. The case-insensitive literal engine
    /// returns its fallback.
    pub fn regex(&self) -> Option<&Regex> {
        match self {
            Self::RegexAutomata(engine) => Some(engine.regex()),
            Self::AsciiCaseInsensitiveLiteral(engine) => engine.fallback_regex(),
            Self::SingleLiteral(_) | Self::MultiLiteral(_) => None,
        }
    }

    /// A short name for logs and tests.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::SingleLiteral(_) => "single-literal",
            Self::AsciiCaseInsensitiveLiteral(_) => "ascii-case-insensitive-literal",
            Self::MultiLiteral(_) => "multi-literal",
            Self::RegexAutomata(_) => "regex-automata",
        }
    }
}

/// A compiled pattern set: the engine, its properties, and the capture-group names.
#[derive(Debug, Clone)]
pub struct CompiledEngine {
    engine: SearchEngine,
    props: PatternProps,
    group_names: Vec<Option<String>>,
}

impl CompiledEngine {
    /// The engine to dispatch on.
    pub fn engine(&self) -> &SearchEngine {
        &self.engine
    }

    /// What the pattern can match.
    pub fn props(&self) -> &PatternProps {
        &self.props
    }

    /// The index of the named capture group, for `ReplacementTemplate::resolve_capture_names`.
    pub fn capture_name_index(&self, name: &str) -> Option<u16> {
        let position = self
            .group_names
            .iter()
            .position(|candidate| candidate.as_deref() == Some(name))?;
        u16::try_from(position).ok()
    }
}

fn build_regex(hir: &Hir, cfg: &SearchConfig) -> Result<Regex, CompileError> {
    let which_captures = if cfg.need_captures {
        WhichCaptures::All
    } else {
        WhichCaptures::Implicit
    };
    let config = Config::new()
        .match_kind(MatchKind::LeftmostFirst)
        .utf8_empty(false)
        .nfa_size_limit(Some(
            cfg.regex_size_limit
                .unwrap_or(DEFAULT_REGEX_SIZE_LIMIT_BYTES),
        ))
        .hybrid_cache_capacity(cfg.dfa_size_limit.unwrap_or(DEFAULT_DFA_SIZE_LIMIT_BYTES))
        .which_captures(which_captures)
        .line_terminator(cfg.line_terminator());
    Regex::builder()
        .configure(config)
        .build_from_hir(hir)
        .map_err(|error| match error.size_limit() {
            Some(limit) => {
                CompileError::Build(format!("compiled regex exceeds size limit of {limit}"))
            }
            None => CompileError::Build(error.to_string()),
        })
}

/// The literal bytes of `hir` when it is exactly one non-empty literal.
fn plain_literal(hir: &Hir) -> Option<&[u8]> {
    match hir.kind() {
        HirKind::Literal(literal) if !literal.0.is_empty() => Some(&literal.0),
        _ => None,
    }
}

/// One case-insensitive ASCII letter or one plain byte of a needle.
fn ci_unit(hir: &Hir) -> Option<(Vec<u8>, bool)> {
    match hir.kind() {
        HirKind::Literal(literal) => {
            let plain = literal.0.is_ascii() && !literal.0.iter().any(u8::is_ascii_alphabetic);
            plain.then(|| (literal.0.to_vec(), false))
        }
        HirKind::Class(Class::Unicode(class)) => {
            let pairs: Vec<(u32, u32)> = class
                .ranges()
                .iter()
                .map(|range| (u32::from(range.start()), u32::from(range.end())))
                .collect();
            ascii_pair(&pairs)
        }
        HirKind::Class(Class::Bytes(class)) => {
            let pairs: Vec<(u32, u32)> = class
                .ranges()
                .iter()
                .map(|range| (u32::from(range.start()), u32::from(range.end())))
                .collect();
            ascii_pair(&pairs).filter(|(_, gated)| !gated)
        }
        _ => None,
    }
}

/// Recognizes `[Kk]`, and `[Kk\u{212A}]` or `[Ss\u{17F}]`. The flag says a non-ASCII
/// partner exists, so the needle must be gated on pure-ASCII windows.
fn ascii_pair(ranges: &[(u32, u32)]) -> Option<(Vec<u8>, bool)> {
    let singletons = ranges.iter().all(|&(start, end)| start == end);
    if !singletons || ranges.len() < 2 || ranges.len() > 3 {
        return None;
    }
    let upper = u8::try_from(ranges[0].0)
        .ok()
        .filter(u8::is_ascii_uppercase)?;
    let lower = u8::try_from(ranges[1].0).ok()?;
    if lower != upper.to_ascii_lowercase() {
        return None;
    }
    let gated = match (ranges.get(2), lower) {
        (None, _) => false,
        (Some(&(0x212A, _)), b'k') | (Some(&(0x17F, _)), b's') => true,
        _ => return None,
    };
    Some((vec![lower], gated))
}

/// Reads `hir` as an ASCII needle that ignores case. Returns the lowercase needle and
/// whether it needs the ASCII gate.
fn ascii_case_insensitive_needle(hir: &Hir) -> Option<(Vec<u8>, bool)> {
    let units: Vec<&Hir> = match hir.kind() {
        HirKind::Concat(subs) => subs.iter().collect(),
        _ => vec![hir],
    };
    let mut needle = Vec::new();
    let mut gated = false;
    let mut cased = false;
    for unit in units {
        let (bytes, unit_gated) = ci_unit(unit)?;
        cased |= bytes.len() == 1 && bytes[0].is_ascii_alphabetic();
        gated |= unit_gated;
        needle.extend_from_slice(&bytes);
    }
    (cased && !needle.is_empty()).then_some((needle, gated))
}

/// Every pattern's literal bytes when the set is two or more plain literals.
fn literal_set(lowered: &Lowered) -> Option<Vec<Vec<u8>>> {
    if lowered.per_pattern.len() < 2 || lowered.case_insensitive || lowered.wrapped {
        return None;
    }
    lowered
        .per_pattern
        .iter()
        .map(|hir| plain_literal(hir).map(<[u8]>::to_vec))
        .collect()
}

fn choose_engine(
    lowered: &Lowered,
    props: PatternProps,
    cfg: &SearchConfig,
) -> Result<SearchEngine, CompileError> {
    let simple = !lowered.wrapped && props.capture_group_count == 0;
    if simple {
        if let Some(needle) = plain_literal(&lowered.hir) {
            return Ok(SearchEngine::SingleLiteral(SingleLiteralEngine::new(
                needle,
            )));
        }
        if let Some((needle, gated)) = ascii_case_insensitive_needle(&lowered.hir) {
            let fallback = if gated {
                Some(build_regex(&lowered.hir, cfg)?)
            } else {
                None
            };
            let engine = AsciiCaseInsensitiveEngine::new(&needle, fallback);
            return Ok(SearchEngine::AsciiCaseInsensitiveLiteral(engine));
        }
        if let Some(literals) = literal_set(lowered) {
            let engine = MultiLiteralEngine::new(&literals)?;
            return Ok(SearchEngine::MultiLiteral(Box::new(engine)));
        }
    }
    let regex = build_regex(&lowered.hir, cfg)?;
    Ok(SearchEngine::RegexAutomata(Box::new(
        RegexAutomataEngine::new(regex),
    )))
}

fn group_names(engine: &SearchEngine) -> Vec<Option<String>> {
    let Some(regex) = engine.regex() else {
        return vec![None];
    };
    let info = regex.group_info();
    let mut names = Vec::new();
    for name in info.pattern_names(regex_automata::PatternID::ZERO) {
        names.push(name.map(str::to_owned));
    }
    assert!(!names.is_empty(), "group 0 is always present");
    names
}

/// Compiles the pattern set of `cfg` into an engine.
pub fn compile_engine(cfg: &SearchConfig) -> Result<CompiledEngine, CompileError> {
    if cfg.engine == RegexEngineChoice::Pcre2 {
        return Err(CompileError::Unsupported(
            "PCRE2 is not available in this build",
        ));
    }
    let lowered = lower(cfg)?;
    let props = PatternProps::analyze(&lowered.hir, cfg.line_terminator());
    let engine = choose_engine(&lowered, props, cfg)?;
    let group_names = group_names(&engine);
    assert!(!group_names.is_empty());
    Ok(CompiledEngine {
        engine,
        props,
        group_names,
    })
}
