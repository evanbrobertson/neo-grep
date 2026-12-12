//! `ShortBitapEngine`: Shift-Or matching of a fixed-length run of byte classes.
//!
//! A pattern like `ERR[0-9]{3}` or `[A-Z]{2}-[0-9]{4}` always matches the same number of
//! bytes. One `u64` holds a bit per position, and `masks[byte]` says which positions accept
//! the byte. The first byte after which the accept bit is clear ends the leftmost match.

use memchr::{memchr, memchr2, memchr3, memmem};
use neog_common::BYTE_FREQ_RANK;
use regex_automata::Input;
use regex_automata::meta::Regex;
use regex_syntax::hir::{Class, Hir, HirKind};

use crate::ascii::is_pure_ascii;
use crate::ops::{EngineOps, MatchRange};
use crate::scratch::SearchScratch;

/// Longest pattern, in bytes, one `u64` state can track.
pub const MAX_BITAP_LEN: usize = 64;

/// The bytes one position of the pattern accepts.
type ByteSet = [bool; 256];

/// The positions of a fixed-length pattern, and whether a non-ASCII window needs the regex.
#[derive(Debug)]
pub(crate) struct BitapUnits {
    sets: Vec<ByteSet>,
    gated: bool,
}

/// Unicode case folding adds U+212A to `k` and U+017F to `s`. A window with no byte above
/// 0x7F cannot match either, so the byte classes stay exact there.
fn is_folding_partner(code: u32) -> bool {
    code == 0x212A || code == 0x17F
}

fn unicode_unit(class: &regex_syntax::hir::ClassUnicode) -> Option<(ByteSet, bool)> {
    assert!(is_folding_partner(0x212A) && !is_folding_partner(0x41));
    let mut set = [false; 256];
    let mut gated = false;
    for range in class.ranges() {
        let (start, end) = (u32::from(range.start()), u32::from(range.end()));
        if start == end && is_folding_partner(start) {
            gated = true;
            continue;
        }
        if end > 0x7F {
            return None;
        }
        for code in start..=end {
            set[usize::try_from(code).ok()?] = true;
        }
    }
    set.iter().any(|&member| member).then_some((set, gated))
}

fn bytes_unit(class: &regex_syntax::hir::ClassBytes) -> Option<ByteSet> {
    let mut set = [false; 256];
    for range in class.ranges() {
        for byte in range.start()..=range.end() {
            set[usize::from(byte)] = true;
        }
    }
    set.iter().any(|&member| member).then_some(set)
}

impl BitapUnits {
    /// Reads `hir` as a fixed-length concatenation of single-byte positions, 1 to 64 of them.
    pub fn from_hir(hir: &Hir) -> Option<Self> {
        let mut units = Self {
            sets: Vec::new(),
            gated: false,
        };
        units.push_hir(hir)?;
        let len = units.sets.len();
        assert!(units.sets.iter().all(|set| set.iter().any(|&b| b)));
        (1..=MAX_BITAP_LEN).contains(&len).then_some(units)
    }

    fn push_hir(&mut self, hir: &Hir) -> Option<()> {
        assert!(self.sets.len() <= 2 * MAX_BITAP_LEN * MAX_BITAP_LEN);
        if self.sets.len() > MAX_BITAP_LEN {
            return None;
        }
        match hir.kind() {
            HirKind::Empty => {}
            HirKind::Literal(literal) => {
                for &byte in &*literal.0 {
                    let mut set = [false; 256];
                    set[usize::from(byte)] = true;
                    self.sets.push(set);
                }
            }
            HirKind::Class(Class::Unicode(class)) => {
                let (set, gated) = unicode_unit(class)?;
                self.gated |= gated;
                self.sets.push(set);
            }
            HirKind::Class(Class::Bytes(class)) => self.sets.push(bytes_unit(class)?),
            HirKind::Concat(subs) => {
                for sub in subs {
                    self.push_hir(sub)?;
                }
            }
            HirKind::Repetition(rep) if Some(rep.min) == rep.max && rep.min >= 1 => {
                let first = self.sets.len();
                self.push_hir(&rep.sub)?;
                let unit = self.sets[first..].to_vec();
                for _ in 1..rep.min {
                    self.sets.extend_from_slice(&unit);
                    if self.sets.len() > MAX_BITAP_LEN {
                        return None;
                    }
                }
            }
            _ => return None,
        }
        Some(())
    }

    /// True when a non-ASCII window must go through the full regex.
    pub fn is_gated(&self) -> bool {
        self.gated
    }

    /// How many bytes every match spans.
    pub fn len(&self) -> usize {
        self.sets.len()
    }
}

/// Failed windows an anchored scan tolerates before it checks how dense they are.
const PROBATION_MISSES: usize = 64;

/// An anchored scan with a failed window more often than once per this many bytes falls
/// back to the plain Shift-Or loop.
const MAX_MISS_PERIOD: usize = 16;

/// A position's bytes cost this much when the sum of their weights exceeds it: the anchor
/// would hit too often to beat the plain Shift-Or loop.
const MAX_ANCHOR_WEIGHT: u32 = 20;

/// How a candidate window is found before the masks verify it.
#[derive(Debug, Clone)]
enum Finder {
    /// One to three bytes found with `memchr`.
    Bytes([u8; 3], usize),
    /// A run of exact bytes found with `memmem`.
    Run(Box<memmem::Finder<'static>>),
}

/// A pattern position the scan jumps to before it verifies the whole window.
#[derive(Debug, Clone)]
struct Anchor {
    offset: usize,
    finder: Finder,
}

impl Anchor {
    /// The index of the first anchor hit in `tail`.
    fn find(&self, tail: &[u8]) -> Option<usize> {
        match &self.finder {
            Finder::Bytes([first, second, third], count) => match count {
                1 => memchr(*first, tail),
                2 => memchr2(*first, *second, tail),
                _ => memchr3(*first, *second, *third, tail),
            },
            Finder::Run(finder) => finder.find(tail),
        }
    }
}

/// A rough cost of hitting `byte`: doubles for every 48 ranks of commonness.
fn byte_weight(byte: u8) -> u32 {
    assert!(
        BYTE_FREQ_RANK[usize::from(byte)] / 48 < 6,
        "ranks stay below 256"
    );
    1 << (BYTE_FREQ_RANK[usize::from(byte)] / 48)
}

/// The longest run of positions that each accept exactly one byte, at least two long.
fn longest_exact_run(sets: &[ByteSet]) -> Option<Anchor> {
    assert!(sets.len() <= MAX_BITAP_LEN);
    let exact: Vec<Option<u8>> = sets
        .iter()
        .map(|set| {
            let mut members = (0..=u8::MAX).filter(|&b| set[usize::from(b)]);
            let first = members.next()?;
            members.next().is_none().then_some(first)
        })
        .collect();
    let (mut best, mut start) = ((0, 0), 0);
    for end in 0..=exact.len() {
        if end == exact.len() || exact[end].is_none() {
            if end - start > best.1 - best.0 {
                best = (start, end);
            }
            start = end + 1;
        }
    }
    let (first, last) = best;
    if last - first < 2 {
        return None;
    }
    let needle: Vec<u8> = exact[first..last].iter().flatten().copied().collect();
    Some(Anchor {
        offset: first,
        finder: Finder::Run(Box::new(memmem::Finder::new(&needle).into_owned())),
    })
}

/// The cheapest position of `sets` that accepts at most three bytes.
fn pick_byte_anchor(sets: &[ByteSet]) -> Option<Anchor> {
    assert!(sets.len() <= MAX_BITAP_LEN);
    let mut best: Option<(u32, Anchor)> = None;
    for (offset, set) in sets.iter().enumerate() {
        let members: Vec<u8> = (0..=u8::MAX).filter(|&b| set[usize::from(b)]).collect();
        if members.is_empty() || members.len() > 3 {
            continue;
        }
        let weight: u32 = members.iter().map(|&b| byte_weight(b)).sum();
        if weight > MAX_ANCHOR_WEIGHT || best.as_ref().is_some_and(|(low, _)| weight >= *low) {
            continue;
        }
        let mut bytes = [members[0]; 3];
        bytes[..members.len()].copy_from_slice(&members);
        let finder = Finder::Bytes(bytes, members.len());
        best = Some((weight, Anchor { offset, finder }));
    }
    best.map(|(_, anchor)| anchor)
}

/// The prefilter for `sets`: an exact run if there is one, else the rarest byte position.
fn pick_anchor(sets: &[ByteSet]) -> Option<Anchor> {
    assert!(!sets.is_empty() && sets.len() <= MAX_BITAP_LEN);
    longest_exact_run(sets).or_else(|| pick_byte_anchor(sets))
}

/// Shift-Or matcher for a fixed-length pattern of byte classes.
#[derive(Debug, Clone)]
pub struct ShortBitapEngine {
    masks: Box<[u64; 256]>,
    accept_mask: u64,
    len: u8,
    anchor: Option<Anchor>,
    fallback: Option<Regex>,
}

impl ShortBitapEngine {
    /// Builds the masks for `units`. `fallback` is the full regex, required when the units
    /// are gated on pure-ASCII windows.
    pub(crate) fn new(units: &BitapUnits, fallback: Option<Regex>) -> Self {
        let len = units.len();
        assert!((1..=MAX_BITAP_LEN).contains(&len));
        assert_eq!(units.is_gated(), fallback.is_some());
        let mut masks = Box::new([!0_u64; 256]);
        for (position, set) in units.sets.iter().enumerate() {
            for (byte, &member) in set.iter().enumerate() {
                if member {
                    masks[byte] &= !(1_u64 << position);
                }
            }
        }
        Self {
            masks,
            accept_mask: 1_u64 << (len - 1),
            len: u8::try_from(len).unwrap_or(u8::MAX),
            anchor: pick_anchor(&units.sets),
            fallback,
        }
    }

    /// The fixed number of bytes of every match.
    pub fn match_len(&self) -> usize {
        usize::from(self.len)
    }

    /// True when non-ASCII windows go through the fallback regex.
    pub fn is_gated(&self) -> bool {
        self.fallback.is_some()
    }

    /// The regex used on non-ASCII windows, when the engine is gated.
    pub fn fallback_regex(&self) -> Option<&Regex> {
        self.fallback.as_ref()
    }

    /// Whether the `len` bytes at `start` match every position.
    fn window_matches(&self, window: &[u8]) -> bool {
        assert_eq!(window.len(), self.match_len());
        window
            .iter()
            .enumerate()
            .all(|(position, &byte)| (self.masks[usize::from(byte)] >> position) & 1 == 0)
    }

    /// The leftmost match at or after `at`, found by scanning for the anchor and then
    /// checking the window around each hit.
    fn find_anchored(&self, anchor: &Anchor, haystack: &[u8], at: usize) -> Option<MatchRange> {
        let len = self.match_len();
        assert!(
            anchor.offset < len,
            "the anchor is a position of the pattern"
        );
        assert!(at <= haystack.len());
        let mut from = at.checked_add(anchor.offset)?;
        let mut misses = 0_usize;
        while from < haystack.len() {
            let hit = anchor.find(&haystack[from..])?;
            let start = from + hit - anchor.offset;
            let window = haystack.get(start..start + len)?;
            if self.window_matches(window) {
                return Some(MatchRange::new(start, start + len));
            }
            from += hit + 1;
            misses += 1;
            if misses >= PROBATION_MISSES && misses * MAX_MISS_PERIOD > from - at {
                // The anchor hits too often. Every start before `start + 1` is ruled out.
                return self.find_shift_or(haystack, start + 1);
            }
        }
        None
    }

    /// The leftmost match starting at or after `at`. Every call starts from `state = !0`, so
    /// a match never overlaps the bytes of the previous one.
    fn find_shift_or(&self, haystack: &[u8], at: usize) -> Option<MatchRange> {
        assert_ne!(self.accept_mask, 0);
        let tail = haystack.get(at..)?;
        let masks = &*self.masks;
        let mut state = !0_u64;
        for (offset, &byte) in tail.iter().enumerate() {
            state = (state << 1) | masks[usize::from(byte)];
            if state & self.accept_mask == 0 {
                let end = at + offset + 1;
                assert!(end >= self.match_len());
                return Some(MatchRange::new(end - self.match_len(), end));
            }
        }
        None
    }

    #[cold]
    #[inline(never)]
    fn find_fallback(
        regex: &Regex,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        let cache = scratch.cache.as_mut()?;
        let input = Input::new(haystack).span(at..haystack.len());
        let found = regex.search_with(cache, &input)?;
        Some(MatchRange::new(found.start(), found.end()))
    }
}

impl EngineOps for ShortBitapEngine {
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
        match &self.anchor {
            Some(anchor) => self.find_anchored(anchor, haystack, at),
            None => self.find_shift_or(haystack, at),
        }
    }

    fn find_captures(&self, haystack: &[u8], at: usize, scratch: &mut SearchScratch) -> bool {
        let found = self.find_next_match(haystack, at, scratch);
        scratch.groups.fill(None);
        scratch.groups[0] = found;
        found.is_some()
    }
}
