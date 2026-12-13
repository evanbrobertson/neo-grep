//! Engine selection: turns a `SearchConfig` into the fastest engine that is exact for it.

use neog_common::SearchConfig;
use neog_common::config::RegexEngineChoice;
use regex_automata::MatchKind;
use regex_automata::meta::{Config, Regex};
use regex_automata::nfa::thompson::WhichCaptures;
use regex_syntax::hir::{Class, Hir, HirKind};

use crate::automata::RegexAutomataEngine;
use crate::bitap::{BitapUnits, ShortBitapEngine};
use crate::dfa::FlatTableDfaEngine;
use crate::error::CompileError;
use crate::literal::{AsciiCaseInsensitiveEngine, MultiLiteralEngine, SingleLiteralEngine};
use crate::lower::{Lowered, lower};
use crate::nfa::{BoundedThompsonNfaEngine, build_thompson};
use crate::prefilter::LinePrefilter;
use crate::props::PatternProps;
use crate::word::WordLiteral;

/// The regex size limit `grep-regex` applies when `--regex-size-limit` is not given.
const DEFAULT_REGEX_SIZE_LIMIT_BYTES: usize = 100 * 1024 * 1024;

/// The lazy-DFA cache limit `grep-regex` applies when `--dfa-size-limit` is not given.
const DEFAULT_DFA_SIZE_LIMIT_BYTES: usize = 1000 * 1024 * 1024;

/// The engines. The search loop matches on this once per file and then runs a loop
/// built for the concrete engine.
#[derive(Debug, Clone)]
pub enum SearchEngine {
    /// One literal, found with `memmem`.
    SingleLiteral(SingleLiteralEngine),
    /// One ASCII needle ignoring ASCII case, found by its rarest byte.
    AsciiCaseInsensitiveLiteral(Box<AsciiCaseInsensitiveEngine>),
    /// Several literals, found with Aho-Corasick.
    MultiLiteral(Box<MultiLiteralEngine>),
    /// Everything else.
    RegexAutomata(Box<RegexAutomataEngine>),
    /// A fixed-length run of byte classes, matched with Shift-Or.
    ShortBitap(Box<ShortBitapEngine>),
    /// A lazily built flat-table DFA with accelerated states.
    CustomFlatDfa(Box<FlatTableDfaEngine>),
    /// A bounded Thompson NFA simulation.
    CustomBoundedNfa(Box<BoundedThompsonNfaEngine>),
}

impl SearchEngine {
    /// The regex behind the engine, when it has one. The case-insensitive literal engine
    /// returns its fallback.
    pub fn regex(&self) -> Option<&Regex> {
        match self {
            Self::RegexAutomata(engine) => Some(engine.regex()),
            Self::AsciiCaseInsensitiveLiteral(engine) => engine.fallback_regex(),
            Self::ShortBitap(engine) => engine.fallback_regex(),
            Self::MultiLiteral(engine) => engine.fallback_regex(),
            Self::SingleLiteral(_) | Self::CustomFlatDfa(_) | Self::CustomBoundedNfa(_) => None,
        }
    }

    /// A short name for logs and tests.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::SingleLiteral(_) => "single-literal",
            Self::AsciiCaseInsensitiveLiteral(_) => "ascii-case-insensitive-literal",
            Self::MultiLiteral(_) => "multi-literal",
            Self::RegexAutomata(_) => "regex-automata",
            Self::ShortBitap(_) => "short-bitap",
            Self::CustomFlatDfa(_) => "flat-table-dfa",
            Self::CustomBoundedNfa(_) => "bounded-thompson-nfa",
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
        _ => ci_class(hir).map(|(lower, gated)| (vec![lower], gated)),
    }
}

/// A class that is one ASCII letter in both cases, as its lowercase byte, and whether it
/// holds a non-ASCII partner of the letter.
fn ci_class(hir: &Hir) -> Option<(u8, bool)> {
    let (pairs, bytes): (Vec<(u32, u32)>, bool) = match hir.kind() {
        HirKind::Class(Class::Unicode(class)) => (
            class
                .ranges()
                .iter()
                .map(|range| (u32::from(range.start()), u32::from(range.end())))
                .collect(),
            false,
        ),
        HirKind::Class(Class::Bytes(class)) => (
            class
                .ranges()
                .iter()
                .map(|range| (u32::from(range.start()), u32::from(range.end())))
                .collect(),
            true,
        ),
        _ => return None,
    };
    let (letter, gated) = ascii_pair(&pairs)?;
    (!(bytes && gated)).then_some((letter[0], gated))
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

/// The literals a pattern is an alternation of, in the order a regex tries them.
#[derive(Debug, Default)]
struct Expansion {
    literals: Vec<Vec<u8>>,
    /// True when a letter matched in both cases was read: every letter is lowercase and the
    /// set ignores ASCII case.
    folds: bool,
    /// True when a letter that matches in one case was read.
    cased: bool,
    /// True when a letter that has a non-ASCII case partner was read.
    gated: bool,
}

/// The most literals a pattern expands to, and the longest one. A set above either goes to
/// the regex.
const MAX_EXPANDED_LITERALS: usize = neog_sys::teddy::MAX_LITERALS;
const MAX_EXPANDED_BYTES: usize = 128;

/// The literals `hir` matches, in priority order, or `None` when it matches anything else.
/// A capture group is its contents: the caller must know that nobody reads the group. A
/// concatenation expands to the product of its parts, first part slowest, which is the
/// order in which a backtracking regex would try them.
fn expand(hir: &Hir, state: &mut Expansion) -> Option<Vec<Vec<u8>>> {
    let literals = match hir.kind() {
        HirKind::Empty => vec![Vec::new()],
        HirKind::Literal(literal) => {
            state.cased |= literal.0.iter().any(u8::is_ascii_alphabetic);
            vec![literal.0.to_vec()]
        }
        HirKind::Class(_) => {
            let (lower, gated) = ci_class(hir)?;
            state.folds = true;
            state.gated |= gated;
            vec![vec![lower]]
        }
        HirKind::Concat(subs) => {
            let mut product = vec![Vec::new()];
            for sub in subs {
                let parts = expand(sub, state)?;
                product = product
                    .iter()
                    .flat_map(|head: &Vec<u8>| {
                        parts
                            .iter()
                            .map(move |tail| [head.as_slice(), tail].concat())
                    })
                    .collect();
                if product.len() > MAX_EXPANDED_LITERALS {
                    return None;
                }
            }
            product
        }
        HirKind::Alternation(subs) => {
            let mut all = Vec::new();
            for sub in subs {
                all.extend(expand(sub, state)?);
            }
            all
        }
        HirKind::Capture(capture) => expand(&capture.sub, state)?,
        _ => return None,
    };
    let fits = literals.len() <= MAX_EXPANDED_LITERALS
        && literals
            .iter()
            .all(|literal| literal.len() <= MAX_EXPANDED_BYTES);
    fits.then_some(literals)
}

/// The set `hir` is an alternation of, when a Teddy search can find it: two or more
/// non-empty literals that all ignore ASCII case.
fn expanded_set(hir: &Hir) -> Option<Expansion> {
    let mut state = Expansion::default();
    let literals = expand(hir, &mut state)?;
    let usable = state.folds && !state.cased;
    if literals.len() < 2 || literals.iter().any(Vec::is_empty) || !usable {
        return None;
    }
    state.literals = literals;
    Some(state)
}

/// The literal that `-w` wraps, when it is one case-sensitive ASCII literal that the engine
/// can find without the regex.
fn word_literal(lowered: &Lowered, props: PatternProps) -> Option<WordLiteral> {
    if !lowered.word_wrapped || props.capture_group_count != 0 || lowered.per_pattern.len() > 1 {
        return None;
    }
    let HirKind::Concat(subs) = lowered.hir.kind() else {
        return None;
    };
    let [first, inner, last] = subs.as_slice() else {
        return None;
    };
    let bounds = [first, last]
        .iter()
        .all(|hir| matches!(hir.kind(), HirKind::Look(_)));
    if !bounds {
        return None;
    }
    plain_literal(inner)
        .filter(|needle| needle.is_ascii())
        .map(WordLiteral::new)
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

/// Which custom engine `compile_forced` builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForcedEngine {
    /// `RegexAutomataEngine`, the reference the custom engines are checked against.
    RegexAutomata,
    /// `ShortBitapEngine`.
    ShortBitap,
    /// `FlatTableDfaEngine`.
    FlatDfa,
    /// `BoundedThompsonNfaEngine`.
    BoundedNfa,
}

/// Builds the custom engine `kind` for the lowered pattern, or `None` when it is not eligible.
fn custom_engine(
    lowered: &Lowered,
    props: PatternProps,
    cfg: &SearchConfig,
    kind: Option<ForcedEngine>,
) -> Result<Option<SearchEngine>, CompileError> {
    if kind == Some(ForcedEngine::RegexAutomata) {
        let regex = build_regex(&lowered.hir, cfg)?;
        let engine =
            RegexAutomataEngine::new(regex).with_line_view(&lowered.hir, cfg.line_terminator());
        return Ok(Some(SearchEngine::RegexAutomata(Box::new(engine))));
    }
    // An explicit size limit is the user tuning `regex-automata`, and it must still trip.
    let limited =
        kind.is_none() && (cfg.regex_size_limit.is_some() || cfg.dfa_size_limit.is_some());
    if props.capture_group_count != 0 || limited {
        return Ok(None);
    }
    let term = cfg.line_terminator();
    let any = kind.is_none();
    if any || kind == Some(ForcedEngine::ShortBitap) {
        if let Some(units) = BitapUnits::from_hir(&lowered.hir) {
            let fallback = if units.is_gated() {
                Some(build_regex(&lowered.hir, cfg)?)
            } else {
                None
            };
            let engine = ShortBitapEngine::new(&units, fallback);
            return Ok(Some(SearchEngine::ShortBitap(Box::new(engine))));
        }
    }
    if any || kind == Some(ForcedEngine::FlatDfa) {
        let built = FlatTableDfaEngine::build(&lowered.hir, term);
        if let Some(engine) = built.filter(|dfa| !any || dfa.has_selective_start()) {
            return Ok(Some(SearchEngine::CustomFlatDfa(Box::new(engine))));
        }
    }
    if kind == Some(ForcedEngine::BoundedNfa) {
        let nfa = build_thompson(&lowered.hir, false, term);
        let engine = nfa.map(|nfa| {
            SearchEngine::CustomBoundedNfa(Box::new(BoundedThompsonNfaEngine::new(nfa)))
        });
        return Ok(engine);
    }
    Ok(None)
}

/// The Teddy engine for a pattern that is an alternation of literals, when it suits one.
fn literal_set_engine(
    lowered: &Lowered,
    cfg: &SearchConfig,
) -> Result<Option<SearchEngine>, CompileError> {
    let Some(set) = expanded_set(&lowered.hir) else {
        return Ok(None);
    };
    let fallback = if set.gated {
        Some(build_regex(&lowered.hir, cfg)?)
    } else {
        None
    };
    let engine = MultiLiteralEngine::with_teddy(&set.literals, set.folds, fallback);
    Ok(engine.map(|engine| SearchEngine::MultiLiteral(Box::new(engine))))
}

fn choose_engine(
    lowered: &Lowered,
    props: PatternProps,
    cfg: &SearchConfig,
) -> Result<SearchEngine, CompileError> {
    let simple = !lowered.wrapped && props.capture_group_count == 0;
    // A literal engine fills group 0 only, which is all a search without a replacement reads.
    if !lowered.wrapped && (simple || !cfg.need_captures) {
        if let Some(engine) = literal_set_engine(lowered, cfg)? {
            return Ok(engine);
        }
    }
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
            return Ok(SearchEngine::AsciiCaseInsensitiveLiteral(Box::new(engine)));
        }
        if let Some(literals) = literal_set(lowered) {
            let engine = MultiLiteralEngine::new(&literals)?;
            return Ok(SearchEngine::MultiLiteral(Box::new(engine)));
        }
    }
    if let Some(engine) = custom_engine(lowered, props, cfg, None)? {
        return Ok(engine);
    }
    let regex = build_regex(&lowered.hir, cfg)?;
    if let Some(word) = word_literal(lowered, props) {
        return Ok(SearchEngine::RegexAutomata(Box::new(
            RegexAutomataEngine::with_word(regex, word)
                .with_line_view(&lowered.hir, cfg.line_terminator()),
        )));
    }
    let prefilter = if props.can_match_line_term {
        None
    } else {
        LinePrefilter::new(&lowered.hir, cfg.line_terminator())
    };
    Ok(SearchEngine::RegexAutomata(Box::new(
        RegexAutomataEngine::with_prefilter(regex, prefilter)
            .with_line_view(&lowered.hir, cfg.line_terminator()),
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

/// Compiles `cfg` into the custom engine `kind`, bypassing the selection order. Returns
/// `None` when the pattern is not eligible for it. Differential tests and benchmarks use it
/// to run one engine on patterns the selector would give to another.
pub fn compile_forced(
    cfg: &SearchConfig,
    kind: ForcedEngine,
) -> Result<Option<CompiledEngine>, CompileError> {
    if cfg.engine == RegexEngineChoice::Pcre2 || cfg.patterns.is_empty() {
        return Ok(None);
    }
    let lowered = lower(cfg)?;
    let props = PatternProps::analyze(&lowered.hir, cfg.line_terminator());
    let Some(engine) = custom_engine(&lowered, props, cfg, Some(kind))? else {
        return Ok(None);
    };
    let group_names = group_names(&engine);
    Ok(Some(CompiledEngine {
        engine,
        props,
        group_names,
    }))
}

const _: () = assert!(std::mem::size_of::<SearchEngine>() <= 16);
