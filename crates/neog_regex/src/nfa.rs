//! `BoundedThompsonNfaEngine`: a Thompson NFA simulation whose work is `O(states * bytes)`.
//!
//! The NFA comes from `regex-automata`'s compiler and is capped at `MAX_NFA_STATES`. The
//! simulation keeps one ordered thread list per haystack position, so the first thread to
//! reach the match state is the leftmost-first match. Every list is sized when the
//! `SearchScratch` is built, so a search allocates nothing.

use regex_automata::nfa::thompson::{self, NFA, State, WhichCaptures};
use regex_automata::util::look::LookMatcher;
use regex_automata::util::primitives::StateID;
use regex_syntax::hir::Hir;

use crate::ops::{EngineOps, MatchRange};
use crate::scratch::SearchScratch;

/// Most NFA states an engine accepts. A larger pattern goes to `regex-automata`.
pub const MAX_NFA_STATES: usize = 1024;

/// Heap bytes the NFA compiler may use for one program.
const NFA_SIZE_LIMIT_BYTES: usize = 256 * 1024;

/// Compiles `hir` into a Thompson NFA with no capture states, or `None` when it is too big.
pub(crate) fn build_thompson(hir: &Hir, reverse: bool, line_term: u8) -> Option<NFA> {
    let mut looks = LookMatcher::new();
    looks.set_line_terminator(line_term);
    let config = thompson::Config::new()
        .utf8(false)
        .reverse(reverse)
        .which_captures(WhichCaptures::None)
        .look_matcher(looks)
        .nfa_size_limit(Some(NFA_SIZE_LIMIT_BYTES));
    let nfa = thompson::Compiler::new()
        .configure(config)
        .build_from_hir(hir)
        .ok()?;
    assert!(!nfa.has_capture(), "no capture states were requested");
    (nfa.states().len() <= MAX_NFA_STATES).then_some(nfa)
}

/// An ordered set of NFA states with the haystack offset each thread started at.
#[derive(Debug)]
struct ThreadList {
    dense: Vec<u32>,
    starts: Vec<usize>,
    sparse: Vec<u32>,
    len: usize,
}

impl ThreadList {
    fn new(capacity: usize) -> Self {
        assert!(capacity > 0 && capacity <= MAX_NFA_STATES);
        Self {
            dense: vec![0; capacity],
            starts: vec![0; capacity],
            sparse: vec![0; capacity],
            len: 0,
        }
    }

    fn contains(&self, id: u32) -> bool {
        assert!((id as usize) < self.sparse.len());
        let slot = self.sparse[id as usize] as usize;
        slot < self.len && self.dense[slot] == id
    }

    fn insert(&mut self, id: u32, start: usize) {
        assert!(self.len < self.dense.len(), "a list holds each state once");
        self.dense[self.len] = id;
        self.starts[self.len] = start;
        self.sparse[id as usize] = u32::try_from(self.len).unwrap_or(0);
        self.len += 1;
    }

    fn clear(&mut self) {
        assert!(self.len <= self.dense.len());
        self.len = 0;
    }
}

/// The lists one NFA search reuses.
#[derive(Debug)]
pub(crate) struct NfaScratch {
    current: ThreadList,
    next: ThreadList,
    stack: Vec<u32>,
}

impl NfaScratch {
    /// Sizes every list for `nfa`.
    pub fn new(nfa: &NFA) -> Self {
        let states = nfa.states().len();
        let edges: usize = nfa
            .states()
            .iter()
            .map(|state| match state {
                State::Union { alternates } => alternates.len(),
                _ => 2,
            })
            .sum();
        Self {
            current: ThreadList::new(states),
            next: ThreadList::new(states),
            stack: Vec::with_capacity(edges + 1),
        }
    }
}

/// The state a byte leads to from `state`, if the byte is in one of its ranges.
pub(crate) fn byte_target(state: &State, byte: u8) -> Option<u32> {
    let target = match state {
        State::ByteRange { trans } => trans.matches_byte(byte).then_some(trans.next),
        State::Sparse(sparse) => sparse.matches_byte(byte),
        State::Dense(dense) => dense.matches_byte(byte),
        _ => None,
    };
    target.map(|id| id.as_u32())
}

/// Where a closure runs: the haystack and the offset the look-around assertions see.
#[derive(Clone, Copy)]
struct Site<'a> {
    haystack: &'a [u8],
    pos: usize,
}

/// A bounded Thompson NFA simulator with leftmost-first semantics.
#[derive(Debug, Clone)]
pub struct BoundedThompsonNfaEngine {
    nfa: NFA,
}

impl BoundedThompsonNfaEngine {
    /// Wraps an NFA built by `build_thompson`.
    pub(crate) fn new(nfa: NFA) -> Self {
        assert!(!nfa.is_reverse(), "the simulator runs forward");
        assert!(nfa.states().len() <= MAX_NFA_STATES);
        Self { nfa }
    }

    /// The NFA the engine simulates.
    pub(crate) fn nfa(&self) -> &NFA {
        &self.nfa
    }

    /// Adds the closure of `id` to `list`, the states a thread reaches without a byte.
    fn add_thread(
        &self,
        list: &mut ThreadList,
        stack: &mut Vec<u32>,
        from: (u32, usize),
        site: Site<'_>,
    ) {
        let (root, start) = from;
        assert!(start <= site.pos && site.pos <= site.haystack.len());
        assert!((root as usize) < self.nfa.states().len());
        stack.clear();
        stack.push(root);
        while let Some(id) = stack.pop() {
            if list.contains(id) {
                continue;
            }
            list.insert(id, start);
            match self.nfa.state(StateID::new_unchecked(id as usize)) {
                State::Look { look, next } => {
                    let looks = self.nfa.look_matcher();
                    if looks.matches(*look, site.haystack, site.pos) {
                        stack.push(next.as_u32());
                    }
                }
                State::Union { alternates } => {
                    stack.extend(alternates.iter().rev().map(StateID::as_u32));
                }
                State::BinaryUnion { alt1, alt2 } => {
                    stack.push(alt2.as_u32());
                    stack.push(alt1.as_u32());
                }
                State::Capture { next, .. } => stack.push(next.as_u32()),
                State::ByteRange { .. }
                | State::Sparse(_)
                | State::Dense(_)
                | State::Fail
                | State::Match { .. } => {}
            }
        }
    }

    /// Steps every thread of `scratch.current` over the byte at `pos` into `scratch.next`.
    /// Returns the match a thread reached at `pos`, which cuts every lower-priority thread.
    fn step(&self, scratch: &mut NfaScratch, site: Site<'_>) -> Option<(usize, usize)> {
        assert!(site.pos <= site.haystack.len());
        assert!(scratch.current.len <= MAX_NFA_STATES);
        let NfaScratch {
            current,
            next,
            stack,
        } = scratch;
        let byte = site.haystack.get(site.pos).copied();
        let ahead = Site {
            pos: site.pos + 1,
            ..site
        };
        let mut found = None;
        for index in 0..current.len {
            let id = current.dense[index];
            let start = current.starts[index];
            let state = self.nfa.state(StateID::new_unchecked(id as usize));
            if let State::Match { .. } = state {
                found = Some((start, site.pos));
                break;
            }
            let target = byte.and_then(|byte| byte_target(state, byte));
            if let Some(target) = target {
                self.add_thread(next, stack, (target, start), ahead);
            }
        }
        found
    }

    /// The leftmost-first match at or after `at`.
    pub(crate) fn search(
        &self,
        scratch: &mut NfaScratch,
        haystack: &[u8],
        at: usize,
    ) -> Option<MatchRange> {
        assert!(at <= haystack.len());
        scratch.current.clear();
        scratch.next.clear();
        let root = self.nfa.start_anchored().as_u32();
        let mut best = None;
        let mut pos = at;
        loop {
            let site = Site { haystack, pos };
            if best.is_none() {
                let NfaScratch { current, stack, .. } = &mut *scratch;
                self.add_thread(current, stack, (root, pos), site);
            }
            if let Some(found) = self.step(scratch, site) {
                best = Some(found);
            }
            if pos >= haystack.len() || (best.is_some() && scratch.next.len == 0) {
                break;
            }
            std::mem::swap(&mut scratch.current, &mut scratch.next);
            scratch.next.clear();
            pos += 1;
        }
        best.map(|(start, end)| MatchRange::new(start, end))
    }
}

impl EngineOps for BoundedThompsonNfaEngine {
    fn find_next_match(
        &self,
        haystack: &[u8],
        at: usize,
        scratch: &mut SearchScratch,
    ) -> Option<MatchRange> {
        if at > haystack.len() {
            return None;
        }
        let state = scratch.nfa.as_mut()?;
        self.search(state, haystack, at)
    }

    fn find_captures(&self, haystack: &[u8], at: usize, scratch: &mut SearchScratch) -> bool {
        let found = self.find_next_match(haystack, at, scratch);
        scratch.groups.fill(None);
        scratch.groups[0] = found;
        found.is_some()
    }
}
