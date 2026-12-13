//! A Teddy-style search for a small set of literals, with optional ASCII case folding.
//!
//! Teddy keeps one bit per bucket in a pair of 16-entry nibble tables for each byte of a
//! short fingerprint, and a `pshufb` looks a whole vector of input bytes up at once. A start
//! position survives when every fingerprint byte finds a common bucket bit. A survivor is a
//! candidate: it may be a false positive, and a position where a literal starts is never
//! left out.
//!
//! Case folding costs nothing at run time. Both cases of a letter go into the tables as two
//! entries of the same bucket, and a pair `{A, a}` is a product of one low nibble and two
//! high nibbles, so no other byte slips in. A set of literals that differ only in case needs
//! one bucket, where a search that lists every case permutation needs one per permutation.
//!
//! `Teddy::find` returns the leftmost match, and among the literals that start there the one
//! given first: the rule of a regex alternation. `Teddy::next_candidate` exposes the scan
//! before the verification, for tests.
//!
//! The vector paths use AVX2 or SSSE3, chosen when the searcher is built. `Teddy::new`
//! returns `None` on a machine with neither, and on other architectures, so the caller keeps
//! its own search for those.

use neog_common::{ASCII_LOWER_LUT, BYTE_FREQ_RANK};

/// Most literals one searcher takes. More fill the buckets and the candidates stop being rare.
pub const MAX_LITERALS: usize = 16;

/// Bits in a bucket mask, one per bucket.
const BUCKETS: usize = 8;

/// The longest fingerprint, in bytes.
const MAX_FINGERPRINT: usize = 3;

/// Bytes of a table: the 16 entries twice, so a 256-bit shuffle reads the same table in both
/// lanes.
const TABLE_BYTES: usize = 32;

/// The vector instruction set a searcher runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Isa {
    #[cfg(target_arch = "x86_64")]
    Avx2,
    #[cfg(target_arch = "x86_64")]
    Ssse3,
}

impl Isa {
    #[cfg(target_arch = "x86_64")]
    fn detect() -> Option<Self> {
        if is_x86_feature_detected!("avx2") {
            Some(Self::Avx2)
        } else if is_x86_feature_detected!("ssse3") {
            Some(Self::Ssse3)
        } else {
            None
        }
    }

    #[cfg(not(target_arch = "x86_64"))]
    fn detect() -> Option<Self> {
        None
    }
}

/// A match of one literal of the set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TeddyMatch {
    /// Offset of the first byte.
    pub start: usize,
    /// Offset one past the last byte.
    pub end: usize,
    /// Index of the literal in the order the caller gave them.
    pub literal: usize,
}

/// A compiled set of literals.
#[derive(Debug, Clone)]
pub struct Teddy {
    /// The literals in priority order, lowercased when `fold` is set.
    literals: Box<[Box<[u8]>]>,
    fold: bool,
    isa: Isa,
    #[cfg(target_arch = "x86_64")]
    min_len: usize,
    /// Where in each literal the fingerprint starts.
    offset: usize,
    /// Bytes in the fingerprint, 1 to `MAX_FINGERPRINT`.
    fingerprint: usize,
    lo: [[u8; TABLE_BYTES]; MAX_FINGERPRINT],
    hi: [[u8; TABLE_BYTES]; MAX_FINGERPRINT],
}

/// The fingerprint position with the rarest bytes: the one where the literals, summed, hold
/// the lowest frequency ranks.
fn pick_offset(literals: &[Box<[u8]>], min_len: usize, fingerprint: usize) -> usize {
    let cost = |offset: usize| -> usize {
        literals
            .iter()
            .flat_map(|literal| &literal[offset..offset + fingerprint])
            .map(|&byte| usize::from(BYTE_FREQ_RANK[usize::from(byte)]))
            .sum()
    };
    (0..=min_len - fingerprint)
        .min_by_key(|&offset| (cost(offset), offset))
        .unwrap_or(0)
}

impl Teddy {
    /// Builds a searcher for `literals`, in priority order. With `fold_ascii`, `A-Z` match
    /// `a-z` and every other byte matches itself. Returns `None` when the set is empty, has
    /// more than `MAX_LITERALS` literals or has an empty one, and when the machine has no
    /// vector instructions the search needs.
    pub fn new<L: AsRef<[u8]>>(literals: &[L], fold_ascii: bool) -> Option<Self> {
        if literals.is_empty() || literals.len() > MAX_LITERALS {
            return None;
        }
        let literals: Vec<Box<[u8]>> = literals
            .iter()
            .map(|literal| {
                let bytes = literal.as_ref();
                let lowered = if fold_ascii {
                    bytes.to_ascii_lowercase()
                } else {
                    bytes.to_vec()
                };
                lowered.into_boxed_slice()
            })
            .collect();
        let min_len = literals.iter().map(|literal| literal.len()).min()?;
        if min_len == 0 {
            return None;
        }
        let isa = Isa::detect()?;
        let fingerprint = min_len.min(MAX_FINGERPRINT);
        let offset = pick_offset(&literals, min_len, fingerprint);
        let mut teddy = Self {
            literals: literals.into_boxed_slice(),
            fold: fold_ascii,
            isa,
            #[cfg(target_arch = "x86_64")]
            min_len,
            offset,
            fingerprint,
            lo: [[0; TABLE_BYTES]; MAX_FINGERPRINT],
            hi: [[0; TABLE_BYTES]; MAX_FINGERPRINT],
        };
        teddy.fill_tables();
        Some(teddy)
    }

    /// Gives each distinct fingerprint a bucket, and puts every byte it can start with in the
    /// nibble tables of its position.
    fn fill_tables(&mut self) {
        let mut seen: Vec<&[u8]> = Vec::new();
        let mut entries: Vec<(usize, &[u8])> = Vec::new();
        for literal in &self.literals {
            let print = &literal[self.offset..self.offset + self.fingerprint];
            let group = seen
                .iter()
                .position(|&other| other == print)
                .unwrap_or_else(|| {
                    seen.push(print);
                    seen.len() - 1
                });
            entries.push((group % BUCKETS, print));
        }
        let mut lo = [[0_u8; TABLE_BYTES]; MAX_FINGERPRINT];
        let mut hi = [[0_u8; TABLE_BYTES]; MAX_FINGERPRINT];
        for (bucket, print) in entries {
            let bit = 1_u8 << bucket;
            for (position, &byte) in print.iter().enumerate() {
                let upper = byte.to_ascii_uppercase();
                let cases = if self.fold && upper != byte {
                    [byte, upper]
                } else {
                    [byte, byte]
                };
                for case in cases {
                    lo[position][usize::from(case & 0x0F)] |= bit;
                    hi[position][usize::from(case >> 4)] |= bit;
                }
            }
        }
        for position in 0..MAX_FINGERPRINT {
            for index in 0..16 {
                lo[position][index + 16] = lo[position][index];
                hi[position][index + 16] = hi[position][index];
            }
        }
        self.lo = lo;
        self.hi = hi;
    }

    /// How many literals the set holds.
    pub fn literal_count(&self) -> usize {
        self.literals.len()
    }

    /// The leftmost match at or after `at`. Among the literals that start at that offset,
    /// the first one given wins. `None` when `at` is past the end.
    pub fn find(&self, haystack: &[u8], at: usize) -> Option<TeddyMatch> {
        self.scan(haystack, at, &mut |start| self.verify(haystack, start))
    }

    /// The first offset at or after `from` that passes the fingerprint test. A literal that
    /// starts at an offset makes it pass, so this is never later than the next match.
    pub fn next_candidate(&self, haystack: &[u8], from: usize) -> Option<usize> {
        self.scan(haystack, from, &mut Some)
    }

    /// The literal that matches at `start`, the first in priority order.
    fn verify(&self, haystack: &[u8], start: usize) -> Option<TeddyMatch> {
        let rest = haystack.get(start..)?;
        self.literals
            .iter()
            .enumerate()
            .find_map(|(index, literal)| {
                let text = rest.get(..literal.len())?;
                let equal = if self.fold {
                    text.iter()
                        .zip(literal.iter())
                        .all(|(&byte, &want)| ASCII_LOWER_LUT[usize::from(byte)] == want)
                } else {
                    text == &**literal
                };
                equal.then_some(TeddyMatch {
                    start,
                    end: start + literal.len(),
                    literal: index,
                })
            })
    }

    /// True when the bytes at `start` hold a bucket bit for every fingerprint position.
    #[cfg(target_arch = "x86_64")]
    fn passes(&self, haystack: &[u8], start: usize) -> bool {
        let print = &haystack[start + self.offset..start + self.offset + self.fingerprint];
        let mut bits = 0xFF_u8;
        for (position, &byte) in print.iter().enumerate() {
            bits &= self.lo[position][usize::from(byte & 0x0F)]
                & self.hi[position][usize::from(byte >> 4)];
        }
        bits != 0
    }

    /// Calls `visit` with each candidate start at or after `from`, in order, until it
    /// returns `Some`.
    #[cfg(not(target_arch = "x86_64"))]
    fn scan<R>(
        &self,
        _haystack: &[u8],
        _from: usize,
        _visit: &mut impl FnMut(usize) -> Option<R>,
    ) -> Option<R> {
        // No instruction set exists here, so `new` never builds a searcher.
        match self.isa {}
    }

    /// Calls `visit` with each candidate start at or after `from`, in order, until it
    /// returns `Some`.
    #[cfg(target_arch = "x86_64")]
    fn scan<R>(
        &self,
        haystack: &[u8],
        from: usize,
        visit: &mut impl FnMut(usize) -> Option<R>,
    ) -> Option<R> {
        let last_start = haystack.len().checked_sub(self.min_len)?;
        if from > last_start {
            return None;
        }
        match self.isa {
            Isa::Avx2 => {
                assert!(is_x86_feature_detected!("avx2"));
                match self.fingerprint {
                    1 => x86::scan_avx2::<1, R>(self, haystack, from, visit),
                    2 => x86::scan_avx2::<2, R>(self, haystack, from, visit),
                    _ => x86::scan_avx2::<3, R>(self, haystack, from, visit),
                }
            }
            Isa::Ssse3 => {
                assert!(is_x86_feature_detected!("ssse3"));
                match self.fingerprint {
                    1 => x86::scan_ssse3::<1, R>(self, haystack, from, visit),
                    2 => x86::scan_ssse3::<2, R>(self, haystack, from, visit),
                    _ => x86::scan_ssse3::<3, R>(self, haystack, from, visit),
                }
            }
        }
    }

    /// The scan for a haystack too short for one vector: tests each start by itself.
    #[cfg(target_arch = "x86_64")]
    fn scan_short<R>(
        &self,
        haystack: &[u8],
        from: usize,
        last_start: usize,
        visit: &mut impl FnMut(usize) -> Option<R>,
    ) -> Option<R> {
        (from..=last_start).find_map(|start| {
            if self.passes(haystack, start) {
                visit(start)
            } else {
                None
            }
        })
    }
}

/// Walks the candidate bits of a block that starts at `base`, lowest first.
#[cfg(target_arch = "x86_64")]
#[inline]
fn visit_bits<R>(
    base: usize,
    mut bits: u32,
    visit: &mut impl FnMut(usize) -> Option<R>,
) -> Option<R> {
    while bits != 0 {
        let start = base + bits.trailing_zeros() as usize;
        if let Some(found) = visit(start) {
            return Some(found);
        }
        bits &= bits - 1;
    }
    None
}

/// The searcher, the text and the offset a scan starts at.
#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
struct Span<'a> {
    teddy: &'a Teddy,
    haystack: &'a [u8],
    from: usize,
}

/// The block loop both vector widths share. `bits(i)` gives a bit per start in `i..i + WIDTH`.
/// `any_in_two(i)` says whether `bits(i)` or `bits(i + WIDTH)` holds a bit, without building
/// them: the hot loop calls it, and holds the tables in registers because nothing in it calls
/// out. Both read the bytes up to `i + 2 * WIDTH + reach - 1`.
#[cfg(target_arch = "x86_64")]
#[inline]
fn drive<const WIDTH: usize, R>(
    span: Span<'_>,
    mut any_in_two: impl FnMut(usize) -> bool,
    mut bits: impl FnMut(usize) -> u32,
    visit: &mut impl FnMut(usize) -> Option<R>,
) -> Option<R> {
    let Span {
        teddy,
        haystack,
        from,
    } = span;
    let reach = teddy.offset + teddy.fingerprint - 1;
    assert!(reach < teddy.min_len && WIDTH <= 32);
    let last_start = haystack.len().checked_sub(teddy.min_len)?;
    assert!(from <= last_start);
    let Some(limit) = haystack.len().checked_sub(WIDTH + reach) else {
        return teddy.scan_short(haystack, from, last_start, visit);
    };
    let mut index = from;
    while index <= limit {
        while index + WIDTH <= limit && !any_in_two(index) {
            index += 2 * WIDTH;
        }
        if index > limit {
            break;
        }
        if let Some(found) = visit_bits(index, bits(index), visit) {
            return Some(found);
        }
        index += WIDTH;
        if index > last_start {
            return None;
        }
    }
    // The tail: one more block that ends at the last byte the loads may reach and overlaps
    // the one before, so the scan needs no scalar loop. The starts below `index` are done.
    if index > last_start {
        return None;
    }
    let shift = index - limit;
    assert!(
        shift < WIDTH,
        "a start past the last block is past the last start"
    );
    visit_bits(limit, bits(limit) & (u32::MAX << shift), visit)
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use std::arch::x86_64::{
        __m128i, __m256i, _mm_and_si128, _mm_cmpeq_epi8, _mm_loadu_si128, _mm_movemask_epi8,
        _mm_or_si128, _mm_set1_epi8, _mm_shuffle_epi8, _mm_srli_epi16, _mm256_and_si256,
        _mm256_cmpeq_epi8, _mm256_loadu_si256, _mm256_movemask_epi8, _mm256_or_si256,
        _mm256_set1_epi8, _mm256_shuffle_epi8, _mm256_srli_epi16, _mm256_testz_si256,
    };

    use super::{MAX_FINGERPRINT, Span, TABLE_BYTES, Teddy, drive};

    /// The bit mask of a movemask result.
    fn bits_of(mask: i32) -> u32 {
        u32::from_ne_bytes(mask.to_ne_bytes())
    }

    #[target_feature(enable = "avx2")]
    fn load_avx2(bytes: &[u8]) -> __m256i {
        assert!(bytes.len() >= 32);
        // SAFETY: `bytes` holds at least 32 readable bytes, and `loadu` has no alignment need.
        unsafe { _mm256_loadu_si256(bytes.as_ptr().cast()) }
    }

    #[target_feature(enable = "avx2")]
    fn tables_avx2(tables: &[[u8; TABLE_BYTES]; MAX_FINGERPRINT]) -> [__m256i; MAX_FINGERPRINT] {
        [
            load_avx2(&tables[0]),
            load_avx2(&tables[1]),
            load_avx2(&tables[2]),
        ]
    }

    /// Scans with 32-byte blocks.
    pub(super) fn scan_avx2<const N: usize, R>(
        teddy: &Teddy,
        haystack: &[u8],
        from: usize,
        visit: &mut impl FnMut(usize) -> Option<R>,
    ) -> Option<R> {
        assert!(is_x86_feature_detected!("avx2"));
        assert_eq!(N, teddy.fingerprint);
        // SAFETY: the assertion above checked that the CPU has AVX2, which `scan_avx2_inner`
        // needs.
        unsafe { scan_avx2_inner::<N, R>(teddy, haystack, from, visit) }
    }

    #[target_feature(enable = "avx2")]
    fn scan_avx2_inner<const N: usize, R>(
        teddy: &Teddy,
        haystack: &[u8],
        from: usize,
        visit: &mut impl FnMut(usize) -> Option<R>,
    ) -> Option<R> {
        let lo = tables_avx2(&teddy.lo);
        let hi = tables_avx2(&teddy.hi);
        let nibble = _mm256_set1_epi8(0x0F);
        let zero = _mm256_set1_epi8(0);
        // A byte per start, not zero where a bucket bit survives every fingerprint byte.
        let survivors = |index: usize| -> __m256i {
            let first = index + teddy.offset;
            let window = &haystack[first..first + 32 + N - 1];
            let mut found = _mm256_set1_epi8(-1);
            for position in 0..N {
                let chunk = load_avx2(&window[position..position + 32]);
                let low = _mm256_shuffle_epi8(lo[position], _mm256_and_si256(chunk, nibble));
                let shifted = _mm256_and_si256(_mm256_srli_epi16::<4>(chunk), nibble);
                let high = _mm256_shuffle_epi8(hi[position], shifted);
                found = _mm256_and_si256(found, _mm256_and_si256(low, high));
            }
            found
        };
        let any_in_two = |index: usize| -> bool {
            let both = _mm256_or_si256(survivors(index), survivors(index + 32));
            _mm256_testz_si256(both, both) == 0
        };
        let bits = |index: usize| -> u32 {
            !bits_of(_mm256_movemask_epi8(_mm256_cmpeq_epi8(
                survivors(index),
                zero,
            )))
        };
        drive::<32, R>(
            Span {
                teddy,
                haystack,
                from,
            },
            any_in_two,
            bits,
            visit,
        )
    }

    #[target_feature(enable = "ssse3")]
    fn load_ssse3(bytes: &[u8]) -> __m128i {
        assert!(bytes.len() >= 16);
        // SAFETY: `bytes` holds at least 16 readable bytes, and `loadu` has no alignment need.
        unsafe { _mm_loadu_si128(bytes.as_ptr().cast()) }
    }

    #[target_feature(enable = "ssse3")]
    fn tables_ssse3(tables: &[[u8; TABLE_BYTES]; MAX_FINGERPRINT]) -> [__m128i; MAX_FINGERPRINT] {
        [
            load_ssse3(&tables[0]),
            load_ssse3(&tables[1]),
            load_ssse3(&tables[2]),
        ]
    }

    /// Scans with 16-byte blocks.
    pub(super) fn scan_ssse3<const N: usize, R>(
        teddy: &Teddy,
        haystack: &[u8],
        from: usize,
        visit: &mut impl FnMut(usize) -> Option<R>,
    ) -> Option<R> {
        assert!(is_x86_feature_detected!("ssse3"));
        assert_eq!(N, teddy.fingerprint);
        // SAFETY: the assertion above checked that the CPU has SSSE3, which
        // `scan_ssse3_inner` needs.
        unsafe { scan_ssse3_inner::<N, R>(teddy, haystack, from, visit) }
    }

    #[target_feature(enable = "ssse3")]
    fn scan_ssse3_inner<const N: usize, R>(
        teddy: &Teddy,
        haystack: &[u8],
        from: usize,
        visit: &mut impl FnMut(usize) -> Option<R>,
    ) -> Option<R> {
        let lo = tables_ssse3(&teddy.lo);
        let hi = tables_ssse3(&teddy.hi);
        let nibble = _mm_set1_epi8(0x0F);
        let zero = _mm_set1_epi8(0);
        let survivors = |index: usize| -> __m128i {
            let first = index + teddy.offset;
            let window = &haystack[first..first + 16 + N - 1];
            let mut found = _mm_set1_epi8(-1);
            for position in 0..N {
                let chunk = load_ssse3(&window[position..position + 16]);
                let low = _mm_shuffle_epi8(lo[position], _mm_and_si128(chunk, nibble));
                let shifted = _mm_and_si128(_mm_srli_epi16::<4>(chunk), nibble);
                let high = _mm_shuffle_epi8(hi[position], shifted);
                found = _mm_and_si128(found, _mm_and_si128(low, high));
            }
            found
        };
        let any_in_two = |index: usize| -> bool {
            let both = _mm_or_si128(survivors(index), survivors(index + 16));
            bits_of(_mm_movemask_epi8(_mm_cmpeq_epi8(both, zero))) != 0xFFFF
        };
        let bits = |index: usize| -> u32 {
            !bits_of(_mm_movemask_epi8(_mm_cmpeq_epi8(survivors(index), zero))) & 0xFFFF
        };
        drive::<16, R>(
            Span {
                teddy,
                haystack,
                from,
            },
            any_in_two,
            bits,
            visit,
        )
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;

    /// A small deterministic generator, so a failure repeats.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, bound: usize) -> usize {
            usize::try_from(self.next() % bound as u64).unwrap_or(0)
        }
    }

    /// The leftmost match with the first literal, by trying every start.
    fn naive_find(
        literals: &[Vec<u8>],
        fold: bool,
        haystack: &[u8],
        at: usize,
    ) -> Option<TeddyMatch> {
        (at..=haystack.len()).find_map(|start| {
            literals.iter().enumerate().find_map(|(index, literal)| {
                let text = haystack.get(start..start + literal.len())?;
                let equal = if fold {
                    text.eq_ignore_ascii_case(literal)
                } else {
                    text == literal.as_slice()
                };
                equal.then_some(TeddyMatch {
                    start,
                    end: start + literal.len(),
                    literal: index,
                })
            })
        })
    }

    fn build_from<L: AsRef<[u8]>>(literals: &[L], fold: bool) -> Teddy {
        match Teddy::new(literals, fold) {
            Some(teddy) => teddy,
            None => panic!("this machine has neither AVX2 nor SSSE3"),
        }
    }

    fn build(literals: &[&str], fold: bool) -> Teddy {
        build_from(literals, fold)
    }

    /// The searcher once for each instruction set this machine runs.
    #[cfg(target_arch = "x86_64")]
    fn on_each_isa(teddy: &Teddy) -> Vec<Teddy> {
        let mut isas = vec![Isa::Ssse3];
        if is_x86_feature_detected!("avx2") {
            isas.push(Isa::Avx2);
        }
        isas.into_iter()
            .map(|isa| Teddy {
                isa,
                ..teddy.clone()
            })
            .collect()
    }

    #[test]
    fn rejects_sets_it_cannot_search() {
        assert!(Teddy::new::<&str>(&[], false).is_none());
        assert!(Teddy::new(&["ab", ""], false).is_none());
        assert!(Teddy::new(&["x"; MAX_LITERALS + 1], false).is_none());
        assert!(Teddy::new(&["x"; MAX_LITERALS], false).is_some());
    }

    #[test]
    fn finds_every_case_of_each_literal() {
        let teddy = build(&["timeout", "refused", "reset"], true);
        for text in ["TIMEOUT", "Timeout", "tImEoUt", "REFUSED", "rEsEt", "reset"] {
            let hay = format!("xx {text} yy");
            let found = teddy.find(hay.as_bytes(), 0).unwrap();
            assert_eq!((found.start, found.end), (3, 3 + text.len()), "{text}");
        }
        assert_eq!(teddy.find(b"time out refuse reseT", 0).unwrap().start, 16);
        assert_eq!(teddy.find(b"no match here at all", 0), None);
    }

    #[test]
    fn a_case_sensitive_set_keeps_case() {
        let teddy = build(&["error", "warn"], false);
        assert_eq!(teddy.find(b"ERROR Warn error", 0).unwrap().start, 11);
        assert_eq!(teddy.find(b"ERROR Warn", 0), None);
    }

    #[test]
    fn the_first_literal_wins_at_one_start_and_the_leftmost_start_wins() {
        let teddy = build(&["ab", "abc", "bcd"], true);
        let found = teddy.find(b"xABCD", 0).unwrap();
        assert_eq!((found.start, found.end, found.literal), (1, 3, 0));
        let teddy = build(&["abc", "ab"], true);
        let found = teddy.find(b"xAbC", 0).unwrap();
        assert_eq!((found.start, found.end, found.literal), (1, 4, 0));
        let teddy = build(&["cd", "abcd"], false);
        assert_eq!(teddy.find(b"zabcd", 0).unwrap().literal, 1);
    }

    #[test]
    fn non_letters_are_not_folded() {
        let teddy = build(&["a-b", "a@b"], true);
        assert_eq!(teddy.find(b"A`B A[B A-B", 0).unwrap().start, 8);
        assert_eq!(teddy.find(b"A`B A[B A\x0DB", 0), None);
        let teddy = build(&["caf\u{e9}"], true);
        assert!(teddy.find("CAF\u{e9}".as_bytes(), 0).is_some());
        assert!(teddy.find("CAF\u{c9}".as_bytes(), 0).is_none());
    }

    #[test]
    fn every_length_and_start_around_a_vector_matches_the_naive_search() {
        let literals: Vec<Vec<u8>> = ["needle", "needs", "ned"]
            .map(|s| s.as_bytes().to_vec())
            .to_vec();
        for teddy in on_each_isa(&build(&["needle", "NEEDS", "ned"], true)) {
            for len in 0..140 {
                for place in 0..len {
                    let mut hay = vec![b'.'; len];
                    for (slot, byte) in hay[place..].iter_mut().zip(b"nEeDlE") {
                        *slot = *byte;
                    }
                    for at in [0, place.saturating_sub(1), place, place + 1, len] {
                        let at = at.min(len);
                        assert_eq!(
                            teddy.find(&hay, at),
                            naive_find(&literals, true, &hay, at),
                            "{:?} len {len} place {place} at {at}",
                            teddy.isa
                        );
                    }
                }
            }
        }
    }

    /// A random literal over a small alphabet, so literals overlap and candidates are dense.
    fn random_literal(rng: &mut Rng, alphabet: &[u8], max_len: usize) -> Vec<u8> {
        let len = 1 + rng.below(max_len);
        (0..len)
            .map(|_| alphabet[rng.below(alphabet.len())])
            .collect()
    }

    #[test]
    fn random_sets_agree_with_the_naive_search_and_candidates_never_miss() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let alphabet = b"abcABC-_x\x80\xc3";
        for round in 0..1500 {
            let fold = round % 2 == 0;
            let count = 1 + rng.below(MAX_LITERALS);
            let max_len = 1 + rng.below(9);
            let literals: Vec<Vec<u8>> = (0..count)
                .map(|_| random_literal(&mut rng, alphabet, max_len))
                .collect();
            let teddy = build_from(&literals, fold);
            for teddy in on_each_isa(&teddy) {
                for _ in 0..6 {
                    let len = rng.below(220);
                    let hay: Vec<u8> = (0..len)
                        .map(|_| alphabet[rng.below(alphabet.len())])
                        .collect();
                    for _ in 0..8 {
                        let at = rng.below(len + 1);
                        let want = naive_find(&literals, fold, &hay, at);
                        assert_eq!(
                            teddy.find(&hay, at),
                            want,
                            "{literals:?} fold {fold} at {at} {hay:?}"
                        );
                        if let Some(want) = want {
                            let candidate = teddy.next_candidate(&hay, at);
                            assert!(
                                candidate.is_some_and(|c| (at..=want.start).contains(&c)),
                                "{literals:?} at {at} candidate {candidate:?} match {want:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_match_at_every_offset_of_a_long_haystack_is_found_with_every_isa_width() {
        for teddy in on_each_isa(&build(&["Timeout", "reset"], true)) {
            for len in [31, 32, 33, 47, 48, 63, 64, 65, 95, 96, 97, 4096] {
                let mut hay = vec![b'q'; len];
                for place in 0..len.saturating_sub(4) {
                    let mut at_place = hay.clone();
                    let word = if place % 2 == 0 {
                        b"RESET".as_slice()
                    } else {
                        b"reset"
                    };
                    at_place[place..place + 5].copy_from_slice(word);
                    let found = teddy.find(&at_place, 0).unwrap();
                    assert_eq!((found.start, found.literal), (place, 1), "len {len}");
                    assert_eq!(teddy.find(&at_place, place + 1), None, "len {len}");
                }
                hay[len - 1] = b'T';
                assert_eq!(teddy.find(&hay, 0), None);
            }
        }
    }

    #[test]
    fn the_fingerprint_picks_rare_bytes_when_the_literal_starts_with_common_ones() {
        let teddy = build(&["the quick", "the zebra"], true);
        assert!(teddy.offset > 0);
        assert_eq!(teddy.find(b"all the zebra here", 0).unwrap().start, 4);
    }
}
