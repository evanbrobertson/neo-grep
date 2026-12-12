//! Subset construction for the flat-table DFA: the program (an NFA with byte classes) and the
//! steps that turn one DFA state into the next.
//!
//! A DFA state is an ordered list of NFA states plus two flags. The order is the priority
//! order of leftmost-first matching. `FLAG_MATCH` says the previous position ended a match:
//! the delayed-match protocol, which lets a `$` look at the byte that follows it.

use regex_automata::nfa::thompson::{NFA, State};
use regex_automata::util::look::{Look, LookSet};
use regex_automata::util::primitives::StateID;

use crate::nfa::{MAX_NFA_STATES, byte_target};

/// The previous byte was the line terminator, or the scan began at a line start.
pub(crate) const FLAG_BEHIND: u8 = 1;

/// A match ended just before the byte that led into this state.
pub(crate) const FLAG_MATCH: u8 = 2;

/// An ordered set of NFA state ids that never allocates after construction.
#[derive(Debug)]
pub(crate) struct SparseSet {
    dense: Vec<u32>,
    sparse: Vec<u32>,
    len: usize,
}

impl SparseSet {
    fn new(capacity: usize) -> Self {
        assert!(capacity > 0 && capacity <= MAX_NFA_STATES);
        Self {
            dense: vec![0; capacity],
            sparse: vec![0; capacity],
            len: 0,
        }
    }

    /// Adds `id`. Returns false when it was already there.
    fn insert(&mut self, id: u32) -> bool {
        assert!((id as usize) < self.sparse.len());
        let slot = self.sparse[id as usize] as usize;
        if slot < self.len && self.dense[slot] == id {
            return false;
        }
        assert!(self.len < self.dense.len(), "a set holds each state once");
        self.dense[self.len] = id;
        self.sparse[id as usize] = u32::try_from(self.len).unwrap_or(0);
        self.len += 1;
        true
    }

    fn clear(&mut self) {
        self.len = 0;
    }
}

/// What the look-around assertions at one position can see.
#[derive(Clone, Copy)]
pub(crate) struct Context {
    /// The previous byte is the line terminator (or the scan starts a line).
    pub behind: bool,
    /// The next byte is the line terminator or the end of input. `None` means unknown yet.
    pub ahead: Option<bool>,
}

/// Scratch lists for one determinization. All are sized by the NFA and never grow.
#[derive(Debug)]
pub(crate) struct Work {
    visited: SparseSet,
    stack: Vec<u32>,
    resolved: Vec<u32>,
    /// The NFA states of the state a step produced, in priority order.
    pub out: Vec<u32>,
    /// The NFA states of the state a step starts from.
    pub key: Vec<u32>,
}

impl Work {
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
            visited: SparseSet::new(states),
            stack: Vec::with_capacity(edges + 1),
            resolved: Vec::with_capacity(states),
            out: Vec::with_capacity(states),
            key: Vec::with_capacity(states),
        }
    }
}

/// An NFA prepared for subset construction.
#[derive(Debug, Clone)]
pub(crate) struct DfaProgram {
    pub nfa: NFA,
    /// The byte class of each byte.
    pub classes: [u8; 256],
    reps: Box<[u8]>,
    /// Classes of bytes, not counting the end-of-input column.
    pub class_count: usize,
    /// log2 of the row stride. A row holds `class_count + 1` entries, the last for end of
    /// input, padded to a power of two.
    pub stride_shift: u32,
    pub line_term: u8,
    pub has_looks: bool,
    pub leftmost_first: bool,
    pub accelerate: bool,
    pub start: StateID,
}

impl DfaProgram {
    /// Prepares `nfa`. Returns `None` for a look-around the DFA cannot track or a line
    /// terminator that shares a byte class with another byte.
    pub fn new(nfa: NFA, mode: (bool, bool), line_term: u8, start: StateID) -> Option<Self> {
        let (leftmost_first, accelerate) = mode;
        let allowed = LookSet::empty().insert(Look::StartLF).insert(Look::EndLF);
        let looks = nfa.look_set_any();
        if !looks.subtract(allowed).is_empty() {
            return None;
        }
        let classes_of = nfa.byte_classes();
        let class_count = classes_of.alphabet_len() - 1;
        let mut classes = [0_u8; 256];
        let mut reps = vec![None; class_count];
        for byte in 0..=u8::MAX {
            let class = classes_of.get(byte);
            classes[usize::from(byte)] = class;
            reps[usize::from(class)].get_or_insert(byte);
        }
        let reps: Option<Vec<u8>> = reps.into_iter().collect();
        let terminator_class = classes[usize::from(line_term)];
        let shared = bytecount_class(&classes, terminator_class);
        if !looks.is_empty() && shared != 1 {
            return None;
        }
        let stride_shift = (class_count + 1).next_power_of_two().trailing_zeros();
        Some(Self {
            nfa,
            classes,
            reps: reps?.into_boxed_slice(),
            class_count,
            stride_shift,
            line_term,
            has_looks: !looks.is_empty(),
            leftmost_first,
            accelerate,
            start,
        })
    }

    /// Entries per row.
    pub fn stride(&self) -> usize {
        1 << self.stride_shift
    }

    /// The column for end of input.
    pub fn eoi(&self) -> usize {
        self.class_count
    }

    /// The closure of `root`: every state reachable without a byte, in priority order.
    fn closure(&self, work: &mut Work, root: u32, ctx: Context, into_out: bool) {
        assert!((root as usize) < self.nfa.states().len());
        assert!(self.has_looks || (!ctx.behind && ctx.ahead.is_none()));
        let Work {
            visited,
            stack,
            resolved,
            out,
            ..
        } = work;
        let leaves = if into_out { out } else { resolved };
        stack.clear();
        stack.push(root);
        while let Some(id) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            match self.nfa.state(StateID::new_unchecked(id as usize)) {
                State::ByteRange { .. }
                | State::Sparse(_)
                | State::Dense(_)
                | State::Match { .. } => leaves.push(id),
                State::Look { look, next } => match (look, ctx.ahead) {
                    (Look::StartLF, _) if ctx.behind => stack.push(next.as_u32()),
                    (Look::EndLF, None) => leaves.push(id),
                    (Look::EndLF, Some(true)) => stack.push(next.as_u32()),
                    _ => {}
                },
                State::Union { alternates } => {
                    stack.extend(alternates.iter().rev().map(StateID::as_u32));
                }
                State::BinaryUnion { alt1, alt2 } => {
                    stack.push(alt2.as_u32());
                    stack.push(alt1.as_u32());
                }
                State::Capture { next, .. } => stack.push(next.as_u32()),
                State::Fail => {}
            }
        }
    }

    /// Fills `work.out` with the start state set for a scan that begins at `behind`.
    pub fn start_set(&self, work: &mut Work, behind: bool) {
        assert!(
            behind <= self.has_looks,
            "only a look-around tracks the line start"
        );
        work.visited.clear();
        work.out.clear();
        let ctx = Context {
            behind,
            ahead: None,
        };
        self.closure(work, self.start.as_u32(), ctx, true);
    }

    /// Resolves the look-aheads of `work.key` against the next input unit.
    fn resolve(&self, work: &mut Work, flags: u8, ahead: bool) {
        assert!(self.has_looks, "only line anchors need resolving");
        assert!(flags <= FLAG_BEHIND | FLAG_MATCH, "only two flags exist");
        work.visited.clear();
        work.resolved.clear();
        let ctx = Context {
            behind: flags & FLAG_BEHIND != 0,
            ahead: Some(ahead),
        };
        for index in 0..work.key.len() {
            let id = work.key[index];
            self.closure(work, id, ctx, false);
        }
    }

    /// The transition of the state `(work.key, flags)` on `class`. Fills `work.out` and
    /// returns the flags of the target. For the end-of-input class the target set is empty.
    pub fn next(&self, work: &mut Work, flags: u8, class: usize) -> u8 {
        assert!(flags <= FLAG_BEHIND | FLAG_MATCH, "only two flags exist");
        assert!(class <= self.class_count);
        let byte = self.reps.get(class).copied();
        if self.has_looks {
            let ahead = byte.is_none_or(|byte| byte == self.line_term);
            self.resolve(work, flags, ahead);
        } else {
            work.resolved.clear();
            let Work { resolved, key, .. } = &mut *work;
            resolved.extend_from_slice(key);
        }
        work.visited.clear();
        work.out.clear();
        let behind = byte == Some(self.line_term) && self.has_looks;
        let ctx = Context {
            behind,
            ahead: None,
        };
        let mut matched = false;
        for index in 0..work.resolved.len() {
            let id = work.resolved[index];
            let state = self.nfa.state(StateID::new_unchecked(id as usize));
            if let State::Match { .. } = state {
                matched = true;
                if self.leftmost_first {
                    break;
                }
                continue;
            }
            let target = byte.and_then(|byte| byte_target(state, byte));
            if let Some(target) = target {
                self.closure(work, target, ctx, true);
            }
        }
        (u8::from(behind) * FLAG_BEHIND) | (u8::from(matched) * FLAG_MATCH)
    }
}

/// How many bytes belong to `class`.
fn bytecount_class(classes: &[u8; 256], class: u8) -> usize {
    classes.iter().map(|&c| usize::from(c == class)).sum()
}
