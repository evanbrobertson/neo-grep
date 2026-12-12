//! The lazily built transition table of the flat-table DFA, and its bounded cache.
//!
//! Offsets into `table` are premultiplied: a state's id is the index of its row. They fall
//! in three ranges, so the scan loop tells a plain state from everything else with one
//! comparison:
//!
//! * `[0, special_min)`: ordinary states, filled from the bottom up.
//! * `[special_min, table_len)`: in-table MATCH and ACCEL states, filled from the top down.
//! * `[table_len, ..)`: the sentinels DEAD, QUIT and UNKNOWN, which have no row.
//!
//! When the table, the key arena, or the state count fills up, the whole cache is flushed.

use crate::dfa_build::{DfaProgram, FLAG_MATCH, Work};

/// Which sentinel a table entry holds, as an offset from `table_len`.
const DEAD_OFFSET: usize = 0;
const QUIT_OFFSET: usize = 1;
const UNKNOWN_OFFSET: usize = 2;

/// The state flag for a state that jumps out to `memchr`.
pub(crate) const FLAG_ACCEL: u8 = 4;

/// A self-looping state qualifies for acceleration when at most this many bytes leave it.
const MAX_ACCEL_BYTES: usize = 3;

/// Acceleration is probed only for states with at most this many NFA states.
const MAX_ACCEL_SET_LEN: usize = 16;

/// Sizes of one cache. All memory is reserved when the cache is built.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub max_table_entries: usize,
    pub max_states: usize,
    pub arena_entries: usize,
}

/// A state's NFA set, flags and acceleration entry.
#[derive(Debug, Clone, Copy, Default)]
struct StateInfo {
    start: u32,
    len: u16,
    accel: u16,
    flags: u8,
}

/// What a state offset stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Dead,
    Quit,
    Unknown,
    Match,
    Accel([u8; 4]),
    Plain,
}

/// The table, the states it holds and the lookup structures. Never grows.
#[derive(Debug)]
pub(crate) struct DfaCache {
    pub table: Vec<u32>,
    pub table_mask: usize,
    pub table_len: usize,
    pub special_min: usize,
    next_normal: usize,
    stride_shift: u32,
    infos: Vec<StateInfo>,
    accel: Vec<[u8; 4]>,
    arena: Vec<u32>,
    arena_cap: usize,
    hash: Vec<u32>,
    states: usize,
    max_states: usize,
    starts: [u32; 2],
    /// Flushes since the current search began.
    pub flushes: u32,
}

fn mix(hash: u32, value: u32) -> u32 {
    (hash.rotate_left(5) ^ value).wrapping_mul(0x9E37_79B9)
}

fn key_hash(key: &[u32], flags: u8) -> usize {
    let mut hash = u32::from(flags).wrapping_add(0x85EB_CA6B);
    for &id in key {
        hash = mix(hash, id);
    }
    (hash ^ (hash >> 15)) as usize
}

impl DfaCache {
    /// Reserves a cache for `prog` within `limits`.
    pub fn new(prog: &DfaProgram, limits: Limits) -> Self {
        let stride = prog.stride();
        let wanted = (limits.max_states * stride).next_power_of_two();
        let table_len = wanted.min(limits.max_table_entries);
        assert!(table_len.is_power_of_two() && table_len >= stride);
        let max_states = (table_len / stride).min(limits.max_states);
        assert!(max_states >= 1);
        let hash_len = (2 * max_states).next_power_of_two();
        let mut cache = Self {
            table: vec![0; table_len],
            table_mask: table_len - 1,
            table_len,
            special_min: table_len,
            next_normal: 0,
            stride_shift: prog.stride_shift,
            infos: vec![StateInfo::default(); table_len >> prog.stride_shift],
            accel: Vec::with_capacity(max_states),
            arena: Vec::with_capacity(limits.arena_entries),
            arena_cap: limits.arena_entries,
            hash: vec![0; hash_len],
            states: 0,
            max_states,
            starts: [0; 2],
            flushes: 0,
        };
        cache.reset();
        cache
    }

    /// Bytes of heap the cache reserves.
    pub fn memory_bytes(&self) -> usize {
        self.table.len() * 4
            + self.infos.len() * size_of::<StateInfo>()
            + self.accel.capacity() * 4
            + self.arena_cap * 4
            + self.hash.len() * 4
    }

    pub fn dead(&self) -> usize {
        self.table_len + DEAD_OFFSET
    }

    pub fn quit(&self) -> usize {
        self.table_len + QUIT_OFFSET
    }

    pub fn unknown(&self) -> usize {
        self.table_len + UNKNOWN_OFFSET
    }

    /// Forgets every state. The table rows are rewritten when a state takes them.
    pub fn reset(&mut self) {
        self.special_min = self.table_len;
        self.next_normal = 0;
        self.arena.clear();
        self.accel.clear();
        self.hash.fill(0);
        self.states = 0;
        let unknown = u32::try_from(self.unknown()).unwrap_or(u32::MAX);
        self.starts = [unknown; 2];
        assert_eq!(self.table.len(), self.table_mask + 1);
    }

    /// Flushes the cache and counts it.
    #[cold]
    #[inline(never)]
    pub fn flush(&mut self) {
        self.flushes += 1;
        self.reset();
    }

    /// What the state offset `state` stands for.
    pub fn kind(&self, state: usize) -> Kind {
        assert!(state <= self.table_len + UNKNOWN_OFFSET);
        if state >= self.table_len {
            return match state - self.table_len {
                DEAD_OFFSET => Kind::Dead,
                QUIT_OFFSET => Kind::Quit,
                _ => Kind::Unknown,
            };
        }
        let info = self.infos[state >> self.stride_shift];
        if info.flags & FLAG_MATCH != 0 {
            Kind::Match
        } else if info.flags & FLAG_ACCEL != 0 {
            Kind::Accel(self.accel[usize::from(info.accel)])
        } else {
            Kind::Plain
        }
    }

    /// The NFA set and flags of the state at `state`, copied into `work.key`.
    pub fn load_key(&self, state: usize, work: &mut Work) -> u8 {
        assert!(state < self.table_len);
        assert_eq!(
            state & (self.table_len / self.infos.len() - 1),
            0,
            "rows are aligned"
        );
        let info = self.infos[state >> self.stride_shift];
        let start = info.start as usize;
        work.key.clear();
        work.key
            .extend_from_slice(&self.arena[start..start + usize::from(info.len)]);
        info.flags & !FLAG_ACCEL
    }

    fn lookup(&self, key: &[u32], flags: u8) -> Option<usize> {
        assert!(self.states < self.hash.len(), "the table keeps free slots");
        let mask = self.hash.len() - 1;
        let mut slot = key_hash(key, flags) & mask;
        loop {
            let entry = self.hash[slot] as usize;
            if entry == 0 {
                return None;
            }
            let state = entry - 1;
            let info = self.infos[state >> self.stride_shift];
            let start = info.start as usize;
            let same = info.flags & !FLAG_ACCEL == flags
                && self.arena[start..start + usize::from(info.len)] == *key;
            if same {
                return Some(state);
            }
            slot = (slot + 1) & mask;
        }
    }

    fn insert_hash(&mut self, key: &[u32], flags: u8, state: usize) {
        assert!(self.states < self.hash.len(), "the table keeps free slots");
        assert!(state < self.table_len);
        let mask = self.hash.len() - 1;
        let mut slot = key_hash(key, flags) & mask;
        while self.hash[slot] != 0 {
            slot = (slot + 1) & mask;
        }
        self.hash[slot] = u32::try_from(state + 1).unwrap_or(0);
    }

    /// Finds the state for `(key, flags)` or creates it. `None` means the cache is full.
    pub fn add_state(
        &mut self,
        prog: &DfaProgram,
        probe: &mut Work,
        key_flags: (&[u32], u8),
    ) -> Option<usize> {
        let (key, flags) = key_flags;
        assert_eq!(flags & FLAG_ACCEL, 0);
        if let Some(found) = self.lookup(key, flags) {
            return Some(found);
        }
        let accel = if flags & FLAG_MATCH == 0 && prog.accelerate {
            accel_bytes(prog, probe, key, flags)
        } else {
            None
        };
        let special = flags & FLAG_MATCH != 0 || accel.is_some();
        let stride = prog.stride();
        let fits = self.states < self.max_states
            && self.arena.len() + key.len() <= self.arena_cap
            && self.special_min - self.next_normal >= stride;
        if !fits {
            return None;
        }
        let state = if special {
            self.special_min -= stride;
            self.special_min
        } else {
            self.next_normal += stride;
            self.next_normal - stride
        };
        assert!(state + prog.class_count < self.table_len);
        let unknown = u32::try_from(self.unknown()).unwrap_or(u32::MAX);
        self.table[state..state + stride].fill(unknown);
        let accel_index = accel.map_or(0, |bytes| {
            self.accel.push(bytes);
            self.accel.len() - 1
        });
        self.infos[state >> self.stride_shift] = StateInfo {
            start: u32::try_from(self.arena.len()).unwrap_or(0),
            len: u16::try_from(key.len()).unwrap_or(0),
            accel: u16::try_from(accel_index).unwrap_or(0),
            flags: flags | if accel.is_some() { FLAG_ACCEL } else { 0 },
        };
        self.arena.extend_from_slice(key);
        self.insert_hash(key, flags, state);
        self.states += 1;
        Some(state)
    }

    /// The start state for a scan that begins after a line terminator when `behind`.
    pub fn cached_start(&self, behind: bool) -> Option<usize> {
        assert_eq!(self.starts.len(), 2);
        let entry = self.starts[usize::from(behind)] as usize;
        (entry != self.unknown()).then_some(entry)
    }

    pub fn set_start(&mut self, behind: bool, state: usize) {
        assert!(state < self.table_len, "a start state has a row");
        assert!(self.states > 0);
        self.starts[usize::from(behind)] = u32::try_from(state).unwrap_or(0);
    }

    /// Records a transition. `from` must still be a live row.
    pub fn set_transition(&mut self, from: usize, class: usize, to: usize) {
        assert!(from < self.table_len && to <= self.table_len + UNKNOWN_OFFSET);
        self.table[from + class] = u32::try_from(to).unwrap_or(0);
    }
}

/// The escape bytes of the state `(key, flags)` when it stays put on all but a few bytes.
pub(crate) fn accel_bytes(
    prog: &DfaProgram,
    probe: &mut Work,
    key: &[u32],
    flags: u8,
) -> Option<[u8; 4]> {
    if key.is_empty() || key.len() > MAX_ACCEL_SET_LEN {
        return None;
    }
    let mut leaves = [false; 256];
    let mut escapes = 0;
    for (class, leaf) in leaves.iter_mut().enumerate().take(prog.class_count) {
        probe.key.clear();
        probe.key.extend_from_slice(key);
        let target_flags = prog.next(probe, flags, class);
        if target_flags == flags && probe.out == key {
            continue;
        }
        *leaf = true;
        escapes += 1;
    }
    assert!(escapes <= prog.class_count);
    let mut bytes = [0_u8; 4];
    let mut count = 0;
    for byte in 0..=u8::MAX {
        if leaves[usize::from(prog.classes[usize::from(byte)])] {
            if count == MAX_ACCEL_BYTES {
                return None;
            }
            bytes[count] = byte;
            count += 1;
        }
    }
    bytes[3] = u8::try_from(count).unwrap_or(0);
    (count > 0).then_some(bytes)
}
