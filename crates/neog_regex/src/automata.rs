//! The general engine: `regex-automata`'s meta regex, with its cache held in the scratch.

use regex_automata::meta::{Cache, Regex};
use regex_automata::{Anchored, Input};

use crate::ops::{EngineOps, MatchRange};
use crate::prefilter::LinePrefilter;
use crate::scratch::SearchScratch;
use crate::word::{Boundary, WordLiteral, boundary_of};

/// Wraps a compiled `meta::Regex`. The regex is shared and immutable. Each worker's
/// `SearchScratch` owns the mutable cache.
#[derive(Debug, Clone)]
pub struct RegexAutomataEngine {
    regex: Regex,
    prefilter: Option<LinePrefilter>,
    word: Option<WordLiteral>,
}

impl RegexAutomataEngine {
    /// Wraps `regex`.
    pub fn new(regex: Regex) -> Self {
        Self {
            regex,
            prefilter: None,
            word: None,
        }
    }

    /// Wraps `regex`, which is one literal between `-w` boundaries. The literal finder and a
    /// test of the neighbouring bytes answer for ASCII text, and the regex for the rest.
    pub(crate) fn with_word(regex: Regex, word: WordLiteral) -> Self {
        Self {
            regex,
            prefilter: None,
            word: Some(word),
        }
    }

    /// True when the engine finds a `-w` literal itself and asks the regex only about
    /// occurrences with a non-ASCII neighbour.
    pub fn is_word_literal(&self) -> bool {
        self.word.is_some()
    }

    /// The run length of the byte class the engine looks for before it runs the regex.
    pub fn prefilter_run(&self) -> Option<usize> {
        self.prefilter.as_ref().and_then(LinePrefilter::run_len)
    }

    /// Wraps `regex` and runs it only on the lines that hold what `prefilter` looks for.
    pub(crate) fn with_prefilter(regex: Regex, prefilter: Option<LinePrefilter>) -> Self {
        Self {
            regex,
            prefilter,
            word: None,
        }
    }

    /// The literal the engine looks for before it runs the regex, when it has one.
    pub fn prefilter_literal(&self) -> Option<&[u8]> {
        self.prefilter.as_ref().and_then(LinePrefilter::needle)
    }

    /// The leftmost match at or after `at` on the first line that holds the literal and
    /// matches. Lines without the literal cannot match.
    fn find_by_line(
        &self,
        prefilter: &LinePrefilter,
        haystack: &[u8],
        at: usize,
        cache: &mut Cache,
    ) -> Option<MatchRange> {
        let mut from = at;
        while from <= haystack.len() {
            let (start, end) = prefilter.next_line(haystack, at, from)?;
            let input = Input::new(haystack).span(start..end);
            if let Some(found) = self.regex.search_with(cache, &input) {
                return Some(MatchRange::new(found.start(), found.end()));
            }
            from = end + 1;
        }
        None
    }

    /// The compiled regex.
    pub fn regex(&self) -> &Regex {
        &self.regex
    }

    /// The first occurrence of the `-w` literal at or after `at` that stands between word
    /// boundaries. An occurrence with a non-ASCII neighbour goes to the regex, anchored.
    fn find_word(
        &self,
        word: &WordLiteral,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        let mut from = at;
        while let Some(found) = word.next_occurrence(haystack, from, scratch) {
            let accepted = match boundary_of(haystack, found) {
                Boundary::Word => true,
                Boundary::Inside => false,
                Boundary::Unsure => {
                    let input = Input::new(haystack)
                        .span(found.start..haystack.len())
                        .anchored(Anchored::Yes);
                    let cache = scratch.cache.as_mut()?;
                    self.regex.search_with(cache, &input).is_some()
                }
            };
            if accepted {
                return Some(found);
            }
            from = found.start + 1;
        }
        None
    }
}

impl EngineOps for RegexAutomataEngine {
    fn find_next_match(
        &self,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        if at > haystack.len() {
            return None;
        }
        if let Some(word) = &self.word {
            return self.find_word(word, haystack, at, scratch);
        }
        let cache = scratch.cache.as_mut()?;
        if let Some(prefilter) = &self.prefilter {
            return self.find_by_line(prefilter, haystack, at, cache);
        }
        let input = Input::new(haystack).span(at..haystack.len());
        let found = self.regex.search_with(cache, &input)?;
        Some(MatchRange::new(found.start(), found.end()))
    }

    fn find_line_hit(
        &self,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        if at > haystack.len() {
            return None;
        }
        if let Some(word) = &self.word {
            let found = self.find_word(word, haystack, at, scratch)?;
            return Some(MatchRange::new(found.start, found.start));
        }
        let cache = scratch.cache.as_mut()?;
        let Some(prefilter) = &self.prefilter else {
            let input = Input::new(haystack).span(at..haystack.len()).earliest(true);
            let found = self.regex.search_half_with(cache, &input)?;
            return Some(MatchRange::new(found.offset(), found.offset()));
        };
        let mut from = at;
        while from <= haystack.len() {
            let (start, end) = prefilter.next_line(haystack, at, from)?;
            if self
                .regex
                .is_match_with(cache, &Input::new(haystack).span(start..end))
            {
                return Some(MatchRange::new(start, start));
            }
            from = end + 1;
        }
        None
    }

    fn find_captures(&self, haystack: &[u8], at: usize, scratch: &mut SearchScratch) -> bool {
        scratch.groups.fill(None);
        if at > haystack.len() {
            return false;
        }
        let (Some(cache), Some(captures)) = (scratch.cache.as_mut(), scratch.captures.as_mut())
        else {
            return false;
        };
        let input = Input::new(haystack).span(at..haystack.len());
        self.regex.search_captures_with(cache, &input, captures);
        if !captures.is_match() {
            return false;
        }
        let slots = scratch.groups.len().min(captures.group_len());
        for (index, slot) in scratch.groups.iter_mut().enumerate().take(slots) {
            *slot = captures
                .get_group(index)
                .map(|span| MatchRange::new(span.start, span.end));
        }
        true
    }
}
