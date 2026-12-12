//! The `-w` literal fast path: one ASCII literal between half word boundaries.
//!
//! A literal finder proposes each occurrence. The two bytes around it then decide, in two
//! table loads, whether the occurrence has word boundaries on both sides. Most occurrences
//! of a common word sit inside a longer word, so most are rejected without the regex. A
//! neighbour that is not ASCII is left to the regex, because Unicode word characters reach
//! beyond ASCII.

use neog_common::WORD_BYTE_LUT;

use crate::literal::SingleLiteralEngine;
use crate::ops::{EngineOps, MatchRange};
use crate::scratch::SearchScratch;

/// What the bytes around an occurrence say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Boundary {
    /// Both sides are boundaries: the occurrence is a match.
    Word,
    /// A side is inside a longer word: the occurrence is not a match.
    Inside,
    /// A neighbour is not ASCII: only the regex knows.
    Unsure,
}

/// A case-sensitive literal that the `-w` boundaries wrap, and the finder for its
/// occurrences. A literal that ignores case stays with the regex: finding it by its rarest
/// byte was slower than the regex on source code, where such words are common.
#[derive(Debug, Clone)]
pub(crate) struct WordLiteral {
    finder: SingleLiteralEngine,
}

impl WordLiteral {
    /// A literal matched byte for byte, which must be ASCII.
    pub(crate) fn new(needle: &[u8]) -> Self {
        assert!(
            needle.is_ascii(),
            "the byte test knows ASCII neighbours only"
        );
        Self {
            finder: SingleLiteralEngine::new(needle),
        }
    }

    /// The next occurrence of the literal at or after `at`, whatever its neighbours.
    pub(crate) fn next_occurrence(
        &self,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        self.finder.find_next_match(haystack, at, scratch)
    }
}

/// Decides the boundaries of the occurrence `found` in `haystack`. An occurrence at either
/// end of the haystack has a boundary there.
pub(crate) fn boundary_of(haystack: &[u8], found: MatchRange) -> Boundary {
    let before = found.start.checked_sub(1).map(|index| haystack[index]);
    let after = haystack.get(found.end).copied();
    if before.is_some_and(|byte| !byte.is_ascii()) || after.is_some_and(|byte| !byte.is_ascii()) {
        return Boundary::Unsure;
    }
    let before_word = before.is_some_and(|byte| WORD_BYTE_LUT[usize::from(byte)]);
    let after_word = after.is_some_and(|byte| WORD_BYTE_LUT[usize::from(byte)]);
    if before_word || after_word {
        Boundary::Inside
    } else {
        Boundary::Word
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boundary(haystack: &str, start: usize, end: usize) -> Boundary {
        boundary_of(haystack.as_bytes(), MatchRange::new(start, end))
    }

    #[test]
    fn the_ends_of_the_haystack_are_boundaries() {
        assert_eq!(boundary("data", 0, 4), Boundary::Word);
        assert_eq!(boundary("a data", 2, 6), Boundary::Word);
        assert_eq!(boundary("data b", 0, 4), Boundary::Word);
    }

    #[test]
    fn a_word_byte_on_either_side_rejects() {
        assert_eq!(boundary("metadata", 4, 8), Boundary::Inside);
        assert_eq!(boundary("database", 0, 4), Boundary::Inside);
        assert_eq!(boundary("_data", 1, 5), Boundary::Inside);
        assert_eq!(boundary("data9", 0, 4), Boundary::Inside);
        assert_eq!(boundary("-data.", 1, 5), Boundary::Word);
    }

    #[test]
    fn a_non_ascii_neighbour_is_left_to_the_regex() {
        assert_eq!(boundary("édata", 2, 6), Boundary::Unsure);
        assert_eq!(boundary("data—", 0, 4), Boundary::Unsure);
    }
}
