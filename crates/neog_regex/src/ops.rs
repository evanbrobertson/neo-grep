//! The static-dispatch contract between the search loop and every match engine.

use crate::scratch::SearchScratch;

/// A half-open byte range `[start, end)` of a match, relative to the searched haystack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchRange {
    /// First byte of the match.
    pub start: usize,
    /// One past the last byte of the match.
    pub end: usize,
}

impl MatchRange {
    /// Builds a range, asserting `start <= end`.
    pub fn new(start: usize, end: usize) -> Self {
        assert!(start <= end, "a match never ends before it starts");
        Self { start, end }
    }

    /// True for a zero-width match.
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

/// What the search loop needs from an engine. The loop is generic over it, so the compiler
/// builds one copy of the loop per engine and the per-match call needs no dispatch.
pub trait EngineOps {
    /// Called once per scan window before any `find_next_match` on `haystack`. Engines that
    /// gate a fast path on window contents record the answer in `scratch`.
    fn begin_window(&self, _haystack: &[u8], _scratch: &mut SearchScratch) {}

    /// The leftmost-first match that starts at or after `at`, or `None`. Bytes before `at`
    /// stay visible as look-behind context.
    fn find_next_match(
        &self,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange>;

    /// A position on the first line at or after `at` that holds a match, as an empty range.
    /// For a caller that needs the line and not the span. `haystack` is a run of whole lines
    /// and no match holds the line terminator, so the line of any position of a match is the
    /// line of the match. An engine can answer faster than `find_next_match`, because it
    /// need not find where the match starts.
    fn find_line_hit(
        &self,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        let found = self.find_next_match(haystack, at, scratch)?;
        Some(MatchRange::new(found.start, found.start))
    }

    /// Like `find_next_match`, and also fills `scratch.group_ranges()` with every capture
    /// group of the match. Returns false when nothing matches.
    fn find_captures(&self, haystack: &[u8], at: usize, scratch: &mut SearchScratch) -> bool;
}

/// A boxed engine runs as the engine it holds, so a large engine can sit behind a pointer.
impl<E: EngineOps> EngineOps for Box<E> {
    fn begin_window(&self, haystack: &[u8], scratch: &mut SearchScratch) {
        (**self).begin_window(haystack, scratch);
    }

    fn find_next_match(
        &self,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        (**self).find_next_match(haystack, at, scratch)
    }

    fn find_line_hit(
        &self,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        (**self).find_line_hit(haystack, at, scratch)
    }

    fn find_captures(&self, haystack: &[u8], at: usize, scratch: &mut SearchScratch) -> bool {
        (**self).find_captures(haystack, at, scratch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_range_reports_emptiness() {
        assert!(MatchRange::new(3, 3).is_empty());
        assert!(!MatchRange::new(3, 4).is_empty());
    }

    #[test]
    #[should_panic(expected = "never ends before")]
    fn match_range_rejects_reversed_bounds() {
        let _ = MatchRange::new(4, 3);
    }
}
