//! The general engine: `regex-automata`'s meta regex, with its cache held in the scratch.

use regex_automata::meta::{Cache, Regex};
use regex_automata::{Anchored, Input};
use regex_syntax::hir::Hir;
use regex_syntax::hir::literal::{ExtractKind, Extractor};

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
    /// Set when a Unicode word boundary in the pattern can see across a line terminator.
    line_view: Option<LineView>,
}

/// How `rg` shows a line to a pattern with a Unicode word boundary. It confirms a line that
/// holds a literal of the pattern by searching that line alone. A pattern without a literal
/// is searched on the buffer from the line after the last match.
#[derive(Debug, Clone, Copy)]
struct LineView {
    term: u8,
    candidate: bool,
}

/// True when `rg` would find the lines of `hir` by a literal first: the literals a match
/// starts with are few, and none is empty.
fn has_candidate_literals(hir: &Hir) -> bool {
    let seq = Extractor::new().kind(ExtractKind::Prefix).extract(hir);
    let (Some(min), Some(count)) = (seq.min_literal_len(), seq.len()) else {
        return false;
    };
    if min == 0 {
        return false;
    }
    if min == 1 { count <= 3 } else { count <= 64 }
}

impl RegexAutomataEngine {
    /// Wraps `regex`.
    pub fn new(regex: Regex) -> Self {
        Self {
            regex,
            prefilter: None,
            word: None,
            line_view: None,
        }
    }

    /// Makes the engine decide a Unicode word boundary at the start of a line the way `rg`
    /// does, when `hir` has one. `term` ends a line.
    pub(crate) fn with_line_view(mut self, hir: &Hir, term: u8) -> Self {
        let words = hir.properties().look_set().contains_word_unicode();
        let candidate =
            self.prefilter.is_some() || self.word.is_some() || has_candidate_literals(hir);
        self.line_view = words.then_some(LineView { term, candidate });
        self
    }

    /// Wraps `regex`, which is one literal between `-w` boundaries. The literal finder and a
    /// test of the neighbouring bytes answer for ASCII text, and the regex for the rest.
    pub(crate) fn with_word(regex: Regex, word: WordLiteral) -> Self {
        Self {
            regex,
            prefilter: None,
            word: Some(word),
            line_view: None,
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
            line_view: None,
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
            if let Some(found) = self.search_line(cache, haystack, start..end) {
                return Some(found);
            }
            from = end + 1;
        }
        None
    }

    /// True when `at` is where a line starts.
    fn starts_line(haystack: &[u8], at: usize, term: u8) -> bool {
        at == 0 || haystack[at - 1] == term
    }

    /// Where the line that holds `start` begins, when the regex must not see the bytes before
    /// it. A Unicode word boundary looks at the character before `start`, and the regex finds
    /// it by stepping back over continuation bytes to a leading byte. On a line that begins
    /// with continuation bytes it steps over the line terminator and reads the end of the
    /// line before, while a search of the line by itself finds an invalid character.
    fn hidden_line_start(&self, haystack: &[u8], start: usize) -> Option<usize> {
        let term = self.line_view?.term;
        let mut first = start;
        while start - first < 3 && first > 0 && (0x80..0xC0).contains(&haystack[first - 1]) {
            first -= 1;
        }
        (first < start && first > 0 && haystack[first - 1] == term).then_some(first)
    }

    /// The match that starts at `start`, if any, in `haystack[start..end]`, seeing the line
    /// that holds `start` and nothing before it.
    fn match_at(
        &self,
        cache: &mut Cache,
        haystack: &[u8],
        start: usize,
        end: usize,
    ) -> Option<MatchRange> {
        let line = self.hidden_line_start(haystack, start).unwrap_or(0);
        let input = Input::new(&haystack[line..end])
            .span(start - line..end - line)
            .anchored(Anchored::Yes);
        let found = self.regex.search_with(cache, &input)?;
        Some(MatchRange::new(line + found.start(), line + found.end()))
    }

    /// The search input for the line `haystack[span]`, and the offset its haystack starts at.
    /// `rg` confirms a line a prefilter found by searching that line alone, so a word
    /// boundary at its start has nothing before it.
    fn line_input<'h>(
        &self,
        haystack: &'h [u8],
        span: std::ops::Range<usize>,
    ) -> (Input<'h>, usize) {
        let alone = self
            .line_view
            .is_some_and(|view| Self::starts_line(haystack, span.start, view.term));
        let base = if alone { span.start } else { 0 };
        let input = Input::new(&haystack[base..span.end]).span(span.start - base..span.end - base);
        (input, base)
    }

    /// The first match in the line `haystack[span]`, seen the way `line_input` shows it.
    fn search_line(
        &self,
        cache: &mut Cache,
        haystack: &[u8],
        span: std::ops::Range<usize>,
    ) -> Option<MatchRange> {
        let (input, base) = self.line_input(haystack, span);
        let found = self.regex.search_with(cache, &input)?;
        Some(MatchRange::new(base + found.start(), base + found.end()))
    }

    /// True when the line `haystack[span]` holds a match, seen the way `line_input` shows it.
    fn line_matches(
        &self,
        cache: &mut Cache,
        haystack: &[u8],
        span: std::ops::Range<usize>,
    ) -> bool {
        let (input, _) = self.line_input(haystack, span);
        self.regex.is_match_with(cache, &input)
    }

    /// The leftmost match at or after `at` whose first line `rg` confirms by itself: when the
    /// match starts on a line that begins with continuation bytes, the line is searched alone.
    fn search_confirmed(
        &self,
        cache: &mut Cache,
        haystack: &[u8],
        at: usize,
    ) -> Option<MatchRange> {
        let mut from = at;
        while from <= haystack.len() {
            let input = Input::new(haystack).span(from..haystack.len());
            let found = self.regex.search_with(cache, &input)?;
            let Some(line) = self.hidden_line_start(haystack, found.start()) else {
                return Some(MatchRange::new(found.start(), found.end()));
            };
            let term = self.line_view?.term;
            let end = memchr::memchr(term, &haystack[found.start()..])
                .map_or(haystack.len(), |index| found.start() + index);
            if let Some(alone) = self.search_line(cache, haystack, line..end) {
                return Some(alone);
            }
            from = end + 1;
        }
        None
    }

    /// The match `find_next_match` answers when a Unicode word boundary is in the pattern.
    fn search_viewed(
        &self,
        cache: &mut Cache,
        haystack: &[u8],
        at: usize,
        view: LineView,
    ) -> Option<MatchRange> {
        if view.candidate {
            self.search_confirmed(cache, haystack, at)
        } else {
            self.search_buffer(cache, haystack, at)
        }
    }

    /// The end of the first match at or after `at`, found as `search_viewed` would, without
    /// looking for where it starts.
    fn hit_viewed(
        &self,
        cache: &mut Cache,
        haystack: &[u8],
        at: usize,
        view: LineView,
    ) -> Option<usize> {
        let fresh = !view.candidate && Self::starts_line(haystack, at, view.term);
        let base = if fresh { at } else { 0 };
        let input = Input::new(&haystack[base..])
            .span(at - base..haystack.len() - base)
            .earliest(true);
        let end = base + self.regex.search_half_with(cache, &input)?.offset();
        if !view.candidate {
            return Some(end);
        }
        // The regex saw the line before this one. A line that begins with continuation bytes
        // is confirmed by itself.
        let line = memchr::memrchr(view.term, &haystack[..end]).map_or(0, |index| index + 1);
        if line < haystack.len() && (0x80..0xC0).contains(&haystack[line]) {
            return self
                .search_confirmed(cache, haystack, line)
                .map(|found| found.end);
        }
        Some(end)
    }

    /// The leftmost match at or after `at`. `rg` searches the lines after a matching line as
    /// a buffer that starts at the next line, so a search from a line start does not see the
    /// line before it.
    fn search_buffer(&self, cache: &mut Cache, haystack: &[u8], at: usize) -> Option<MatchRange> {
        let fresh = self
            .line_view
            .is_some_and(|view| Self::starts_line(haystack, at, view.term));
        let base = if fresh { at } else { 0 };
        let input = Input::new(&haystack[base..]).span(at - base..haystack.len() - base);
        let found = self.regex.search_with(cache, &input)?;
        Some(MatchRange::new(base + found.start(), base + found.end()))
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
                    let cache = scratch.cache.as_mut()?;
                    self.match_at(cache, haystack, found.start, haystack.len())
                        .is_some()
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
        if let Some(view) = self.line_view {
            return self.search_viewed(cache, haystack, at, view);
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
            if let Some(view) = self.line_view {
                let end = self.hit_viewed(cache, haystack, at, view)?;
                return Some(MatchRange::new(end, end));
            }
            let input = Input::new(haystack).span(at..haystack.len()).earliest(true);
            let found = self.regex.search_half_with(cache, &input)?;
            return Some(MatchRange::new(found.offset(), found.offset()));
        };
        let mut from = at;
        while from <= haystack.len() {
            let (start, end) = prefilter.next_line(haystack, at, from)?;
            if self.line_view.is_some() {
                if self.line_matches(cache, haystack, start..end) {
                    return Some(MatchRange::new(start, start));
                }
            } else if self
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

#[cfg(test)]
mod tests {
    use neog_common::SearchConfig;

    use super::*;
    use crate::compile::{SearchEngine, compile_engine};

    /// The line, counted from 0, of the hit of `-w pattern` on `haystack`.
    fn word_hit(pattern: &str, haystack: &[u8]) -> Option<usize> {
        let cfg = SearchConfig {
            patterns: vec![pattern.to_owned()],
            word_regexp: true,
            ..SearchConfig::default()
        };
        let compiled = compile_engine(&cfg).unwrap();
        let SearchEngine::RegexAutomata(engine) = compiled.engine() else {
            panic!("a regex engine is expected for -w");
        };
        let mut scratch = SearchScratch::new(&compiled);
        let found = engine.find_line_hit(haystack, 0, &mut scratch)?;
        Some(memchr::memchr_iter(b'\n', &haystack[..found.start]).count())
    }

    #[test]
    fn a_line_that_starts_with_a_continuation_byte_does_not_start_a_word() {
        // `rg` searches the line alone, where the byte before `data` is not a character.
        for pattern in ["data", "da\\w+", "d.ta", "(data|ok)"] {
            assert_eq!(word_hit(pattern, b"data\n\x80data"), Some(0), "{pattern}");
            assert_eq!(word_hit(pattern, b"x\n\x80data"), None, "{pattern}");
            assert_eq!(word_hit(pattern, b"x\n\x80\x80data"), None, "{pattern}");
            assert_eq!(word_hit(pattern, b"x\n\x80\xc3data"), None, "{pattern}");
        }
    }

    #[test]
    fn a_continuation_byte_inside_a_line_is_read_as_before() {
        for pattern in ["data", "da\\w+"] {
            assert_eq!(word_hit(pattern, b"x\ny \x80data"), Some(1), "{pattern}");
            assert_eq!(word_hit(pattern, b"x\n\xe2\x80data data"), Some(1));
        }
    }

    #[test]
    fn a_pattern_without_a_literal_is_searched_from_the_line_after_the_last_match() {
        assert_eq!(word_hit("\\w+", b"a\n\x80x"), Some(0));
        let cfg = SearchConfig {
            patterns: vec!["\\w+".to_owned()],
            word_regexp: true,
            ..SearchConfig::default()
        };
        let compiled = compile_engine(&cfg).unwrap();
        let SearchEngine::RegexAutomata(engine) = compiled.engine() else {
            panic!("a regex engine is expected");
        };
        let mut scratch = SearchScratch::new(&compiled);
        let haystack = b"a\n\x80x";
        assert_eq!(engine.find_line_hit(haystack, 2, &mut scratch), None);
        assert!(engine.find_line_hit(haystack, 0, &mut scratch).is_some());
    }
}
