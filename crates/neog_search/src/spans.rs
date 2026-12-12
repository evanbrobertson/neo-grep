//! Match spans inside one line, found the way `grep-matcher`'s `find_iter` finds them.

use neog_common::{ByteOffset, MatchSpan};
use neog_regex::{EngineOps, MatchRange, SearchScratch};

/// Walks the matches of one haystack. After an empty match the next search starts one byte
/// later, and an empty match right after another match is skipped. An empty match at the end
/// of the haystack is dropped, because it sits past the last byte of the line.
#[derive(Debug)]
pub(crate) struct SpanIter {
    at: usize,
    last_end: Option<usize>,
    seed: Option<MatchRange>,
    crlf: bool,
}

impl SpanIter {
    /// Starts at the beginning of the haystack.
    pub fn new(crlf: bool) -> Self {
        Self {
            at: 0,
            last_end: None,
            seed: None,
            crlf,
        }
    }

    /// Starts the search at byte `at` of the haystack, which keeps the text before it as
    /// context.
    pub fn starting_at(at: usize, crlf: bool) -> Self {
        Self {
            at,
            last_end: None,
            seed: None,
            crlf,
        }
    }

    /// Starts with a match the caller already found, relative to the haystack.
    pub fn seeded(first: MatchRange, crlf: bool) -> Self {
        Self {
            at: 0,
            last_end: None,
            seed: Some(first),
            crlf,
        }
    }

    /// The next match, relative to `haystack`. With `captures`, the groups of the match are
    /// left in `scratch.group_ranges()`.
    pub fn next_match<E: EngineOps>(
        &mut self,
        engine: &E,
        scratch: &mut SearchScratch,
        haystack: &[u8],
        captures: bool,
    ) -> Option<MatchRange> {
        loop {
            let found = match self.seed.take() {
                Some(seed) => seed,
                None => self.search(engine, scratch, haystack, captures)?,
            };
            if found.is_empty() {
                self.at = found.end + 1;
                if self.last_end == Some(found.end) {
                    continue;
                }
            } else {
                self.at = found.end;
            }
            self.last_end = Some(found.end);
            if found.is_empty() && self.is_past_last_byte(haystack, found.start) {
                return None;
            }
            return Some(found);
        }
    }

    /// True for an empty match that rg does not report: one at the end of the line, or in
    /// CRLF mode one between the `\r` and the `\n` that end it.
    fn is_past_last_byte(&self, haystack: &[u8], position: usize) -> bool {
        if position >= haystack.len() {
            return true;
        }
        self.crlf && position > 0 && haystack[position - 1] == b'\r' && haystack[position] == b'\n'
    }

    fn search<E: EngineOps>(
        &self,
        engine: &E,
        scratch: &mut SearchScratch,
        haystack: &[u8],
        captures: bool,
    ) -> Option<MatchRange> {
        if self.at > haystack.len() {
            return None;
        }
        if captures {
            if !engine.find_captures(haystack, self.at, scratch) {
                return None;
            }
            return scratch.group_ranges()[0];
        }
        engine.find_next_match(haystack, self.at, scratch)
    }
}

/// A line-relative span for `range`, whose offsets already count from the line start.
pub(crate) fn to_span(range: MatchRange) -> MatchSpan {
    match (
        ByteOffset::from_usize(range.start),
        ByteOffset::from_usize(range.end),
    ) {
        (Some(start), Some(end)) => MatchSpan::new(start, end),
        _ => unreachable!("lines are bounded by MAX_LINE_BYTES, which fits in u32"),
    }
}

#[cfg(test)]
mod tests {
    use neog_common::SearchConfig;
    use neog_regex::{SearchEngine, compile_engine};

    use super::*;

    fn collect<E: EngineOps>(
        engine: &E,
        compiled: &neog_regex::CompiledEngine,
        line: &[u8],
    ) -> Vec<(usize, usize)> {
        let mut scratch = SearchScratch::new(compiled);
        let mut iter = SpanIter::new(false);
        let mut found = Vec::new();
        while let Some(range) = iter.next_match(engine, &mut scratch, line, false) {
            found.push((range.start, range.end));
        }
        found
    }

    fn spans(pattern: &str, line: &[u8]) -> Vec<(usize, usize)> {
        let cfg = SearchConfig {
            patterns: vec![pattern.to_owned()],
            ..SearchConfig::default()
        };
        let compiled = compile_engine(&cfg).unwrap();
        match compiled.engine() {
            SearchEngine::RegexAutomata(engine) => collect(&**engine, &compiled, line),
            SearchEngine::CustomFlatDfa(engine) => collect(&**engine, &compiled, line),
            SearchEngine::ShortBitap(engine) => collect(&**engine, &compiled, line),
            other => panic!("unexpected engine {}", other.kind_name()),
        }
    }

    #[test]
    fn empty_matches_advance_one_byte_and_skip_adjacent_ones() {
        assert_eq!(spans("a*", b"baac\n"), vec![(0, 0), (1, 3), (4, 4)]);
        assert_eq!(spans("", b"\xc3\xa9\n"), vec![(0, 0), (1, 1), (2, 2)]);
        assert_eq!(spans("x*", b""), Vec::<(usize, usize)>::new());
    }

    #[test]
    fn non_empty_matches_do_not_overlap() {
        assert_eq!(spans("a{2}", b"aaaaa\n"), vec![(0, 2), (2, 4)]);
        assert_eq!(spans("b|", b"b\n"), vec![(0, 1)]);
    }
}
