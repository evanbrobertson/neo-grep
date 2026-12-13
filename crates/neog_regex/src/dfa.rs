//! `FlatTableDfaEngine`: a lazily built DFA over one flat `u32` table.
//!
//! A forward scan finds where the leftmost-first match ends. A reverse scan from that end
//! finds where it starts, unless every match has the same length. States that stay put on
//! all but a few bytes jump out to `memchr`. A cache that keeps overflowing makes the engine
//! hand the search to the bounded NFA, which is exact and never builds a table.
//!
//! A byte transition reaches the state *after* the byte, and the match flag of that state
//! says the match ended *before* the byte: the one-byte delay lets a `$` see its follower.
//! End of input is one more column in every row.

use memchr::{memchr, memchr2, memchr3};
use neog_common::BYTE_FREQ_RANK;
use neog_common::limits::MAX_DFA_CACHE_BYTES;
use regex_automata::nfa::thompson::NFA;
use regex_syntax::hir::Hir;

use crate::dfa_build::{DfaProgram, FLAG_BEHIND, FLAG_MATCH, Work};
use crate::dfa_cache::{DfaCache, Kind, Limits, accel_bytes};
use crate::nfa::{BoundedThompsonNfaEngine, NfaScratch, build_thompson};
use crate::ops::{EngineOps, MatchRange};
use crate::scratch::SearchScratch;

/// Limits of the forward cache and the reverse cache. Together with their key arenas and
/// lookup tables they stay under `MAX_DFA_CACHE_BYTES`.
const FORWARD_LIMITS: Limits = Limits {
    max_table_entries: 1 << 18,
    max_states: 8192,
    arena_entries: 1 << 16,
};
const REVERSE_LIMITS: Limits = Limits {
    max_table_entries: 1 << 16,
    max_states: 2048,
    arena_entries: 1 << 14,
};

/// Flushes one search may cause before the DFA gives up and the NFA takes over.
const MAX_FLUSHES_PER_SEARCH: u32 = 4;

const _: () = assert!(
    (FORWARD_LIMITS.max_table_entries + REVERSE_LIMITS.max_table_entries) * 4
        + (FORWARD_LIMITS.arena_entries + REVERSE_LIMITS.arena_entries) * 4
        + (FORWARD_LIMITS.max_states + REVERSE_LIMITS.max_states) * 40
        <= MAX_DFA_CACHE_BYTES
);

/// One direction's cache and working lists.
#[derive(Debug)]
pub(crate) struct DfaPart {
    cache: DfaCache,
    work: Work,
    probe: Work,
}

impl DfaPart {
    fn new(prog: &DfaProgram, limits: Limits) -> Self {
        Self {
            cache: DfaCache::new(prog, limits),
            work: Work::new(&prog.nfa),
            probe: Work::new(&prog.nfa),
        }
    }

    /// The start state for a scan that begins at a line start when `behind`. Returns the
    /// QUIT offset when even an empty cache cannot hold it.
    fn start_state(&mut self, prog: &DfaProgram, behind: bool) -> usize {
        assert!(behind <= prog.has_looks);
        assert_eq!(self.cache.table.len(), self.cache.table_mask + 1);
        if let Some(state) = self.cache.cached_start(behind) {
            return state;
        }
        self.build_start(prog, behind)
    }

    #[cold]
    #[inline(never)]
    fn build_start(&mut self, prog: &DfaProgram, behind: bool) -> usize {
        let flags = if behind { FLAG_BEHIND } else { 0 };
        for _ in 0..2 {
            prog.start_set(&mut self.work, behind);
            let key = (&self.work.out[..], flags);
            if let Some(state) = self.cache.add_state(prog, &mut self.probe, key) {
                self.cache.set_start(behind, state);
                return state;
            }
            self.cache.flush();
        }
        self.cache.quit()
    }

    /// Computes the transition of `from` on `class`, stores it, and returns the target.
    #[cold]
    #[inline(never)]
    fn miss(&mut self, prog: &DfaProgram, from: usize, class: usize) -> usize {
        assert!(class <= prog.eoi());
        let flags = self.cache.load_key(from, &mut self.work);
        let target_flags = prog.next(&mut self.work, flags, class);
        if self.work.out.is_empty() && target_flags & FLAG_MATCH == 0 {
            self.cache.set_transition(from, class, self.cache.dead());
            return self.cache.dead();
        }
        let before = self.cache.flushes;
        let mut added = self.add_target(prog, target_flags);
        if added.is_none() {
            self.cache.flush();
            added = self.add_target(prog, target_flags);
        }
        let Some(target) = added else {
            return self.cache.quit();
        };
        if self.cache.flushes > MAX_FLUSHES_PER_SEARCH {
            return self.cache.quit();
        }
        if self.cache.flushes == before {
            self.cache.set_transition(from, class, target);
        }
        target
    }

    fn add_target(&mut self, prog: &DfaProgram, flags: u8) -> Option<usize> {
        assert!(self.work.out.len() <= prog.nfa.states().len());
        assert!(flags <= FLAG_BEHIND | FLAG_MATCH);
        let key = (&self.work.out[..], flags);
        self.cache.add_state(prog, &mut self.probe, key)
    }
}

/// Both directions' state for one worker, plus the fallback simulator's lists.
#[derive(Debug)]
pub(crate) struct DfaScratch {
    forward: DfaPart,
    reverse: Option<DfaPart>,
    pub nfa: NfaScratch,
    pub thrashed: bool,
}

impl DfaScratch {
    /// Heap bytes the two caches reserve.
    pub fn memory_bytes(&self) -> usize {
        self.forward.cache.memory_bytes()
            + self
                .reverse
                .as_ref()
                .map_or(0, |part| part.cache.memory_bytes())
    }
}

/// How a scan ended.
enum Scan {
    Done(Option<usize>),
    /// The cache thrashed.
    Bail,
}

/// Index of the byte at `pos` in a transition row.
fn column(prog: &DfaProgram, byte: u8) -> usize {
    usize::from(prog.classes[usize::from(byte)])
}

/// Finds the first of up to three bytes in `haystack`.
fn find_escape(bytes: [u8; 4], haystack: &[u8]) -> Option<usize> {
    match bytes[3] {
        1 => memchr(bytes[0], haystack),
        2 => memchr2(bytes[0], bytes[1], haystack),
        _ => memchr3(bytes[0], bytes[1], bytes[2], haystack),
    }
}

/// Watches how far the `memchr` jumps of one scan skip. A scan whose jumps are too short
/// stops jumping, because the call costs more than the table steps it saves.
#[derive(Debug, Default)]
struct AccelGauge {
    jumps: usize,
    skipped: usize,
}

impl AccelGauge {
    /// Jumps probed before the average skip is judged.
    const PROBATION_JUMPS: usize = 64;
    /// Bytes a jump must skip on average to stay worth its call.
    const MIN_AVERAGE_SKIP: usize = 12;

    /// The position of the next escape byte at or after `pos`, or the end of `hay`. Once
    /// the gauge gives up it returns `pos` and the table walks on byte by byte.
    fn jump(&mut self, bytes: [u8; 4], hay: &[u8], pos: usize) -> usize {
        let gave_up = self.jumps >= Self::PROBATION_JUMPS
            && self.skipped < self.jumps * Self::MIN_AVERAGE_SKIP;
        if gave_up {
            return pos;
        }
        let next = find_escape(bytes, &hay[pos..]).map_or(hay.len(), |n| pos + n);
        self.jumps += 1;
        self.skipped += next - pos;
        next
    }
}

/// Runs the forward program over `hay` from `at` and returns where the leftmost-first match
/// ends.
fn scan_forward(prog: &DfaProgram, part: &mut DfaPart, hay: &[u8], at: usize) -> Scan {
    assert!(at <= hay.len());
    part.cache.flushes = 0;
    let behind = prog.has_looks && (at == 0 || hay[at - 1] == prog.line_term);
    let mut state = part.start_state(prog, behind);
    let (mut pos, mut prev, mut last) = (at, state, None);
    let mut gauge = AccelGauge::default();
    loop {
        let special_min = part.cache.special_min;
        let table = &part.cache.table[..];
        let mask = part.cache.table_mask;
        assert_eq!(table.len(), mask + 1);
        while state < special_min && pos < hay.len() {
            prev = state;
            state = table[(state + column(prog, hay[pos])) & mask] as usize;
            pos += 1;
        }
        if state < special_min {
            break;
        }
        match part.cache.kind(state) {
            Kind::Dead => return Scan::Done(last),
            Kind::Quit => return Scan::Bail,
            Kind::Unknown => {
                state = part.miss(prog, prev, column(prog, hay[pos - 1]));
                continue;
            }
            Kind::Match => last = Some(pos - 1),
            Kind::Accel(bytes) => pos = gauge.jump(bytes, hay, pos),
            Kind::Plain => unreachable!("a plain state is below special_min"),
        }
        if pos >= hay.len() {
            break;
        }
        prev = state;
        state = part.cache.table[(state + column(prog, hay[pos])) & mask] as usize;
        pos += 1;
    }
    finish_forward(prog, part, state, hay.len(), last)
}

/// The end-of-input step of a forward scan that stopped in `state`.
fn finish_forward(
    prog: &DfaProgram,
    part: &mut DfaPart,
    state: usize,
    len: usize,
    last: Option<usize>,
) -> Scan {
    assert!(
        state < part.cache.table_len,
        "only a live row reaches the end"
    );
    let mut next = part.cache.table[state + prog.eoi()] as usize;
    if next == part.cache.unknown() {
        next = part.miss(prog, state, prog.eoi());
    }
    match part.cache.kind(next) {
        Kind::Quit => Scan::Bail,
        Kind::Match => Scan::Done(Some(len)),
        _ => Scan::Done(last),
    }
}

/// Runs the reverse program from `end` down to `at` and returns the leftmost start of a
/// match that ends at `end`.
fn scan_reverse(prog: &DfaProgram, part: &mut DfaPart, hay: &[u8], bounds: (usize, usize)) -> Scan {
    let (at, end) = bounds;
    assert!(at <= end && end <= hay.len());
    part.cache.flushes = 0;
    let behind = prog.has_looks && (end == hay.len() || hay[end] == prog.line_term);
    let mut state = part.start_state(prog, behind);
    let (mut pos, mut prev, mut last) = (end, state, None);
    loop {
        let special_min = part.cache.special_min;
        let table = &part.cache.table[..];
        let mask = part.cache.table_mask;
        assert_eq!(table.len(), mask + 1);
        while state < special_min && pos > at {
            prev = state;
            state = table[(state + column(prog, hay[pos - 1])) & mask] as usize;
            pos -= 1;
        }
        if state < special_min {
            break;
        }
        match part.cache.kind(state) {
            Kind::Dead => return Scan::Done(last),
            Kind::Quit => return Scan::Bail,
            Kind::Unknown => {
                state = part.miss(prog, prev, column(prog, hay[pos]));
                continue;
            }
            Kind::Match => last = Some(pos + 1),
            Kind::Accel(_) | Kind::Plain => {}
        }
        if pos <= at {
            break;
        }
        prev = state;
        state = part.cache.table[(state + column(prog, hay[pos - 1])) & mask] as usize;
        pos -= 1;
    }
    finish_reverse(prog, part, state, (at, hay), last)
}

/// The step past `at` of a reverse scan: it only resolves look-arounds and the match flag.
fn finish_reverse(
    prog: &DfaProgram,
    part: &mut DfaPart,
    state: usize,
    context: (usize, &[u8]),
    last: Option<usize>,
) -> Scan {
    let (at, hay) = context;
    assert!(
        state < part.cache.table_len,
        "only a live row reaches the end"
    );
    let class = if at == 0 {
        prog.eoi()
    } else {
        column(prog, hay[at - 1])
    };
    let mut next = part.cache.table[state + class] as usize;
    if next == part.cache.unknown() {
        next = part.miss(prog, state, class);
    }
    match part.cache.kind(next) {
        Kind::Quit => Scan::Bail,
        Kind::Match => Scan::Done(Some(at)),
        _ => Scan::Done(last),
    }
}

/// Bytes at or above this rank are too common for a jump out of the start state to pay.
const MAX_SELECTIVE_RANK: u8 = 200;

/// True when the start state of `prog` leaves only on one to three rare bytes. A pattern
/// with an unbounded repetition is judged by `build`: its hits cost too much to jump to.
fn has_selective_start(prog: &DfaProgram) -> bool {
    let mut work = Work::new(&prog.nfa);
    let mut probe = Work::new(&prog.nfa);
    prog.start_set(&mut work, false);
    let Some(bytes) = accel_bytes(prog, &mut probe, &work.out, 0) else {
        return false;
    };
    // A scan that tracks line starts also leaves the start state on the line terminator.
    let escapes = &bytes[..usize::from(bytes[3])];
    let rare = escapes
        .iter()
        .filter(|&&byte| !(prog.has_looks && byte == prog.line_term));
    let (count, all_rare) = rare.fold((0, true), |(count, all_rare), &byte| {
        let rare = BYTE_FREQ_RANK[usize::from(byte)] < MAX_SELECTIVE_RANK;
        (count + 1, all_rare && rare)
    });
    count > 0 && all_rare
}

/// A DFA search engine for patterns whose NFA stays within `MAX_NFA_STATES`.
#[derive(Debug, Clone)]
pub struct FlatTableDfaEngine {
    forward: DfaProgram,
    reverse: Option<DfaProgram>,
    fixed_len: Option<usize>,
    selective_start: bool,
    fallback: BoundedThompsonNfaEngine,
}

impl FlatTableDfaEngine {
    /// Builds the engine for `hir`, or `None` when it needs a look-around other than a line
    /// anchor or is too large.
    pub(crate) fn build(hir: &Hir, line_term: u8) -> Option<Self> {
        let nfa = build_thompson(hir, false, line_term)?;
        let forward =
            DfaProgram::new(nfa.clone(), (true, true), line_term, nfa.start_unanchored())?;
        let props = hir.properties();
        let fixed_len = props
            .minimum_len()
            .filter(|&len| Some(len) == props.maximum_len());
        let reverse = match fixed_len {
            Some(_) => None,
            None => Some(Self::reverse_program(hir, line_term)?),
        };
        assert!(fixed_len.is_some() || reverse.is_some());
        let selective_start = props.maximum_len().is_some() && has_selective_start(&forward);
        Some(Self {
            selective_start,
            forward,
            reverse,
            fixed_len,
            fallback: BoundedThompsonNfaEngine::new(nfa),
        })
    }

    fn reverse_program(hir: &Hir, line_term: u8) -> Option<DfaProgram> {
        let nfa: NFA = build_thompson(hir, true, line_term)?;
        let start = nfa.start_anchored();
        DfaProgram::new(nfa, (false, false), line_term, start)
    }

    /// True when the start state jumps with `memchr` to a rare byte, the case where a table
    /// DFA beats the general engine. Other patterns are left to `regex-automata`.
    pub fn has_selective_start(&self) -> bool {
        self.selective_start
    }

    /// Allocates the caches and lists a worker needs.
    pub(crate) fn new_scratch(&self) -> DfaScratch {
        DfaScratch {
            forward: DfaPart::new(&self.forward, FORWARD_LIMITS),
            reverse: self
                .reverse
                .as_ref()
                .map(|prog| DfaPart::new(prog, REVERSE_LIMITS)),
            nfa: NfaScratch::new(self.fallback.nfa()),
            thrashed: false,
        }
    }

    /// Where the leftmost-first match from `at` ends, without finding its start.
    pub fn find_end(
        &self,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<usize> {
        let state = scratch.dfa.as_mut()?;
        if !state.thrashed {
            match scan_forward(&self.forward, &mut state.forward, haystack, at) {
                Scan::Done(end) => return end,
                Scan::Bail => state.thrashed = true,
            }
        }
        self.fallback
            .search(&mut state.nfa, haystack, at)
            .map(|found| found.end)
    }

    /// Where the match that ends at `bounds.1` starts. `None` means the cache thrashed.
    fn find_start(
        &self,
        state: &mut DfaScratch,
        haystack: &[u8],
        bounds: (usize, usize),
    ) -> Option<usize> {
        let (at, end) = bounds;
        if let Some(len) = self.fixed_len {
            let start = end.checked_sub(len)?;
            assert!(start >= at, "a match starts at or after the search start");
            return Some(start);
        }
        let (prog, part) = (self.reverse.as_ref()?, state.reverse.as_mut()?);
        match scan_reverse(prog, part, haystack, bounds) {
            Scan::Done(start) => {
                assert!(start.is_some(), "a forward match end has a reverse start");
                start
            }
            Scan::Bail => {
                state.thrashed = true;
                None
            }
        }
    }
}

impl EngineOps for FlatTableDfaEngine {
    fn find_next_match(
        &self,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        if at > haystack.len() {
            return None;
        }
        let state = scratch.dfa.as_mut()?;
        if !state.thrashed {
            match scan_forward(&self.forward, &mut state.forward, haystack, at) {
                Scan::Done(None) => return None,
                Scan::Done(Some(end)) => {
                    if let Some(start) = self.find_start(state, haystack, (at, end)) {
                        return Some(MatchRange::new(start, end));
                    }
                }
                Scan::Bail => state.thrashed = true,
            }
        }
        self.fallback.search(&mut state.nfa, haystack, at)
    }

    /// The end of the first match, which is on the line of the match: no match holds the
    /// line terminator. The reverse scan for the start is skipped.
    fn find_line_hit(
        &self,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        if at > haystack.len() {
            return None;
        }
        let end = self.find_end(haystack, at, scratch)?;
        Some(MatchRange::new(end, end))
    }

    fn find_captures(&self, haystack: &[u8], at: usize, scratch: &mut SearchScratch) -> bool {
        let found = self.find_next_match(haystack, at, scratch);
        scratch.groups.fill(None);
        scratch.groups[0] = found;
        found.is_some()
    }
}
