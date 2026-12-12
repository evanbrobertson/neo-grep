//! A filter on how a name ends, for rejecting names that no rule can match.
//!
//! A rule that closes with a literal can only match a text that ends with that literal. Most
//! names in a tree end in a way that no rule does, so one lookup in this filter settles them
//! and no rule runs. The filter keeps a superset: it may admit a name that no rule matches,
//! never the reverse.

/// Bits of the table of two-byte endings. A power of two.
const PAIR_BITS: usize = 1024;
const PAIR_WORDS: usize = PAIR_BITS / 64;

/// Which endings some rule of a set can match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EndFilter {
    /// Some rule can end in any text, such as `foo*`.
    any: bool,
    /// Last bytes of rules that close with a one-byte literal.
    single: [u64; 4],
    /// Hashed last two bytes of rules that close with a longer literal.
    pairs: [u64; PAIR_WORDS],
}

impl Default for EndFilter {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// The bit of the table for the two bytes `previous`, `last`. The multiplier is odd, so the 16-bit
/// product is a bijection and the top ten bits spread every pair evenly over the table.
fn pair_bit(previous: u8, last: u8) -> usize {
    let pair = u16::from_le_bytes([previous, last]);
    usize::from(pair.wrapping_mul(40_503) >> 6)
}

fn set_bit(words: &mut [u64], bit: usize) {
    words[bit / 64] |= 1 << (bit % 64);
}

fn has_bit(words: &[u64], bit: usize) -> bool {
    words[bit / 64] >> (bit % 64) & 1 == 1
}

impl EndFilter {
    /// The filter of a set with no rule: it admits nothing.
    pub(crate) const EMPTY: Self = Self {
        any: false,
        single: [0; 4],
        pairs: [0; PAIR_WORDS],
    };

    /// Admits every text: some rule ends in a wildcard.
    pub(crate) fn allow_any(&mut self) {
        self.any = true;
    }

    /// Admits the texts that end with `literal`, the closing literal of a rule.
    pub(crate) fn add_tail(&mut self, literal: &[u8], case_insensitive: bool) {
        assert!(!literal.is_empty(), "a literal is never empty");
        let last = literal[literal.len() - 1];
        let lasts = fold(last, case_insensitive);
        if literal.len() == 1 {
            for byte in lasts.iter().flatten() {
                set_bit(&mut self.single, usize::from(*byte));
            }
            return;
        }
        let previous = literal[literal.len() - 2];
        for before in fold(previous, case_insensitive).iter().flatten() {
            for after in lasts.iter().flatten() {
                set_bit(&mut self.pairs, pair_bit(*before, *after));
            }
        }
    }

    /// Admits what `other` admits.
    pub(crate) fn union(&mut self, other: &Self) {
        self.any |= other.any;
        for (word, more) in self.single.iter_mut().zip(other.single) {
            *word |= more;
        }
        for (word, more) in self.pairs.iter_mut().zip(other.pairs) {
            *word |= more;
        }
    }

    /// True when a rule might match `text`. An empty text is always admitted.
    pub(crate) fn admits_end_of(&self, text: &[u8]) -> bool {
        let [.., last] = text else {
            return true;
        };
        if self.any || has_bit(&self.single, usize::from(*last)) {
            return true;
        }
        match text {
            [.., previous, last] => has_bit(&self.pairs, pair_bit(*previous, *last)),
            _ => false,
        }
    }
}

/// `byte`, and its other case when the rule ignores case.
fn fold(byte: u8, case_insensitive: bool) -> [Option<u8>; 2] {
    if case_insensitive && byte.is_ascii_alphabetic() {
        [
            Some(byte.to_ascii_lowercase()),
            Some(byte.to_ascii_uppercase()),
        ]
    } else {
        [Some(byte), None]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_literal_tail_admits_only_texts_that_end_with_it() {
        let mut filter = EndFilter::EMPTY;
        filter.add_tail(b".log", false);
        filter.add_tail(b"x", false);
        assert!(filter.admits_end_of(b"a.log") && filter.admits_end_of(b"og"));
        assert!(filter.admits_end_of(b"anything-x") && filter.admits_end_of(b"x"));
        assert!(!filter.admits_end_of(b"a.txt") && !filter.admits_end_of(b"g"));
        assert!(filter.admits_end_of(b""), "an empty text is never rejected");
    }

    #[test]
    fn case_insensitive_tails_admit_every_case() {
        let mut filter = EndFilter::EMPTY;
        filter.add_tail(b".Log", true);
        for text in [&b"a.log"[..], b"a.LOG", b"a.lOg", b"a.Log"] {
            assert!(filter.admits_end_of(text), "{text:?}");
        }
        assert!(!filter.admits_end_of(b"a.lot"));
    }

    #[test]
    fn a_wildcard_tail_admits_everything_and_union_keeps_both() {
        let mut filter = EndFilter::EMPTY;
        assert!(!filter.admits_end_of(b"ab"));
        let mut other = EndFilter::EMPTY;
        other.add_tail(b"ab", false);
        filter.union(&other);
        assert!(filter.admits_end_of(b"zab") && !filter.admits_end_of(b"zbb"));
        filter.allow_any();
        assert!(filter.admits_end_of(b"zbb"));
    }

    #[test]
    fn pair_bits_spread_over_the_table() {
        let mut seen = [0_u64; PAIR_WORDS];
        for last in 0..=255_u8 {
            for previous in 0..=255_u8 {
                set_bit(&mut seen, pair_bit(previous, last));
            }
        }
        assert!(seen.iter().all(|&word| word == u64::MAX));
    }
}
