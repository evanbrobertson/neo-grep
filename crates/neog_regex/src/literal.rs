//! The literal engines: one needle, one ASCII-case-insensitive needle, or a literal set.

use aho_corasick::{AhoCorasick, MatchKind};
use memchr::{memchr2, memmem};
use neog_common::{ASCII_LOWER_LUT, BYTE_FREQ_RANK};
use regex_automata::Input;
use regex_automata::meta::Regex;

use crate::error::CompileError;
use crate::ops::{EngineOps, MatchRange};
use crate::scratch::SearchScratch;

/// Searches for one literal with `memchr::memmem`.
#[derive(Debug, Clone)]
pub struct SingleLiteralEngine {
    finder: Box<memmem::Finder<'static>>,
}

impl SingleLiteralEngine {
    /// Builds an engine for `needle`, which must not be empty.
    pub fn new(needle: &[u8]) -> Self {
        assert!(
            !needle.is_empty(),
            "an empty needle is a regex, not a literal"
        );
        Self {
            finder: Box::new(memmem::Finder::new(needle).into_owned()),
        }
    }

    /// The literal this engine finds.
    pub fn needle(&self) -> &[u8] {
        self.finder.needle()
    }
}

impl EngineOps for SingleLiteralEngine {
    fn find_next_match(
        &self,
        haystack: &[u8],
        at: usize,
        _scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        let tail = haystack.get(at..)?;
        let offset = self.finder.find(tail)?;
        let start = at + offset;
        Some(MatchRange::new(start, start + self.finder.needle().len()))
    }

    fn find_captures(&self, haystack: &[u8], at: usize, scratch: &mut SearchScratch) -> bool {
        let found = self.find_next_match(haystack, at, scratch);
        scratch.groups.fill(None);
        scratch.groups[0] = found;
        found.is_some()
    }
}

/// A byte of the needle picked as a `memchr2` anchor, with both of its cases.
#[derive(Debug, Clone, Copy)]
struct RareByte {
    offset: usize,
    lower: u8,
    upper: u8,
}

/// Searches for an ASCII needle ignoring ASCII case, scanning for its rarest byte.
///
/// A needle with `k` or `s` also matches the Kelvin sign and the long s under Unicode case
/// folding. Such a needle runs only on windows that are pure ASCII. Other windows use
/// `fallback`, the full regex.
#[derive(Debug, Clone)]
pub struct AsciiCaseInsensitiveEngine {
    needle: Box<[u8]>,
    first: RareByte,
    second: Option<RareByte>,
    fallback: Option<Regex>,
}

fn rare_byte(needle: &[u8], offset: usize) -> RareByte {
    assert!(offset < needle.len());
    let lower = needle[offset];
    RareByte {
        offset,
        lower,
        upper: lower.to_ascii_uppercase(),
    }
}

/// Picks the rarest byte of `needle` and, when there is one, the next rarest.
fn pick_rare_bytes(needle: &[u8]) -> (RareByte, Option<RareByte>) {
    assert!(!needle.is_empty());
    let mut order: Vec<usize> = (0..needle.len()).collect();
    order.sort_by_key(|&index| (BYTE_FREQ_RANK[usize::from(needle[index])], index));
    let first = rare_byte(needle, order[0]);
    let second = order.get(1).map(|&index| rare_byte(needle, index));
    (first, second)
}

/// True when every byte of `haystack` is below 0x80. Written as an OR reduction so the
/// compiler vectorizes it.
pub fn is_pure_ascii(haystack: &[u8]) -> bool {
    let (chunks, remainder) = haystack.as_chunks::<32>();
    let mut accumulator = 0_u8;
    for chunk in chunks {
        let mut lane = 0_u8;
        for &byte in chunk {
            lane |= byte;
        }
        accumulator |= lane;
    }
    for &byte in remainder {
        accumulator |= byte;
    }
    accumulator & 0x80 == 0
}

impl AsciiCaseInsensitiveEngine {
    /// Builds an engine for the lowercase ASCII `needle`. `fallback` is the full regex and
    /// is required when the needle holds `k` or `s` under Unicode folding.
    pub fn new(needle: &[u8], fallback: Option<Regex>) -> Self {
        assert!(!needle.is_empty());
        assert!(needle.is_ascii(), "the fast path is ASCII only");
        let lowered: Vec<u8> = needle
            .iter()
            .map(|&b| ASCII_LOWER_LUT[usize::from(b)])
            .collect();
        let (first, second) = pick_rare_bytes(&lowered);
        Self {
            needle: lowered.into_boxed_slice(),
            first,
            second,
            fallback,
        }
    }

    /// True when non-ASCII windows must go through the fallback regex.
    pub fn is_gated(&self) -> bool {
        self.fallback.is_some()
    }

    /// The lowercase needle.
    pub fn needle(&self) -> &[u8] {
        &self.needle
    }

    /// The regex used on non-ASCII windows, when the needle is gated.
    pub fn fallback_regex(&self) -> Option<&Regex> {
        self.fallback.as_ref()
    }

    fn matches_at(&self, haystack: &[u8], start: usize) -> bool {
        let Some(window) = haystack.get(start..start + self.needle.len()) else {
            return false;
        };
        window
            .iter()
            .zip(self.needle.iter())
            .all(|(&byte, &want)| ASCII_LOWER_LUT[usize::from(byte)] == want)
    }

    fn find_ascii(&self, haystack: &[u8], at: usize) -> Option<MatchRange> {
        let len = self.needle.len();
        let first = self.first;
        let mut from = at.checked_add(first.offset)?;
        while from < haystack.len() {
            let found = from + memchr2(first.lower, first.upper, &haystack[from..])?;
            let start = found - first.offset;
            if start + len > haystack.len() {
                return None;
            }
            if self.second_matches(haystack, start) && self.matches_at(haystack, start) {
                return Some(MatchRange::new(start, start + len));
            }
            from = found + 1;
        }
        None
    }

    fn second_matches(&self, haystack: &[u8], start: usize) -> bool {
        match self.second {
            None => true,
            Some(second) => {
                let byte = haystack[start + second.offset];
                byte == second.lower || byte == second.upper
            }
        }
    }

    fn find_fallback(
        regex: &Regex,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        let cache = scratch.cache.as_mut()?;
        let input = Input::new(haystack).span(at..haystack.len());
        regex
            .search_with(cache, &input)
            .map(|found| MatchRange::new(found.start(), found.end()))
    }
}

impl EngineOps for AsciiCaseInsensitiveEngine {
    fn begin_window(&self, haystack: &[u8], scratch: &mut SearchScratch) {
        if self.fallback.is_some() {
            scratch.window_is_ascii = is_pure_ascii(haystack);
        }
    }

    fn find_next_match(
        &self,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        if at > haystack.len() {
            return None;
        }
        if let Some(regex) = &self.fallback {
            if !scratch.window_is_ascii {
                return Self::find_fallback(regex, haystack, at, scratch);
            }
        }
        self.find_ascii(haystack, at)
    }

    fn find_captures(&self, haystack: &[u8], at: usize, scratch: &mut SearchScratch) -> bool {
        let found = self.find_next_match(haystack, at, scratch);
        scratch.groups.fill(None);
        scratch.groups[0] = found;
        found.is_some()
    }
}

/// Searches for any of several literals with Aho-Corasick, leftmost-first like a regex
/// alternation.
#[derive(Debug, Clone)]
pub struct MultiLiteralEngine {
    automaton: AhoCorasick,
    literal_count: usize,
}

impl MultiLiteralEngine {
    /// Builds an engine for `literals`, none of them empty.
    pub fn new(literals: &[Vec<u8>]) -> Result<Self, CompileError> {
        assert!(literals.len() >= 2, "a single literal has its own engine");
        assert!(literals.iter().all(|literal| !literal.is_empty()));
        let automaton = AhoCorasick::builder()
            .match_kind(MatchKind::LeftmostFirst)
            .build(literals)
            .map_err(|error| CompileError::Build(error.to_string()))?;
        Ok(Self {
            automaton,
            literal_count: literals.len(),
        })
    }

    /// How many literals the engine searches for.
    pub fn literal_count(&self) -> usize {
        self.literal_count
    }
}

impl EngineOps for MultiLiteralEngine {
    fn find_next_match(
        &self,
        haystack: &[u8],
        at: usize,
        _scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        if at > haystack.len() {
            return None;
        }
        let input = aho_corasick::Input::new(haystack).span(at..haystack.len());
        let found = self.automaton.find(input)?;
        Some(MatchRange::new(found.start(), found.end()))
    }

    fn find_captures(&self, haystack: &[u8], at: usize, scratch: &mut SearchScratch) -> bool {
        let found = self.find_next_match(haystack, at, scratch);
        scratch.groups.fill(None);
        scratch.groups[0] = found;
        found.is_some()
    }
}
