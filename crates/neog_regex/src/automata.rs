//! The general engine: `regex-automata`'s meta regex, with its cache held in the scratch.

use regex_automata::Input;
use regex_automata::meta::Regex;

use crate::ops::{EngineOps, MatchRange};
use crate::scratch::SearchScratch;

/// Wraps a compiled `meta::Regex`. The regex is shared and immutable. Each worker's
/// `SearchScratch` owns the mutable cache.
#[derive(Debug, Clone)]
pub struct RegexAutomataEngine {
    regex: Regex,
}

impl RegexAutomataEngine {
    /// Wraps `regex`.
    pub fn new(regex: Regex) -> Self {
        Self { regex }
    }

    /// The compiled regex.
    pub fn regex(&self) -> &Regex {
        &self.regex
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
        let cache = scratch.cache.as_mut()?;
        let input = Input::new(haystack).span(at..haystack.len());
        let found = self.regex.search_with(cache, &input)?;
        Some(MatchRange::new(found.start(), found.end()))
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
