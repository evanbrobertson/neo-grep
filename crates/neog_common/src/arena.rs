//! Upfront per-worker memory: the I/O arena, the path scratch, and capture-group storage.
//!
//! Everything here is allocated once at startup. Between files the arena clears its buffers
//! and shrinks any that grew past `RETAIN_BUFFER_CAP_BYTES`, so one huge file never pins
//! memory for the rest of the run.

use std::path::Path;

use crate::limits::{
    CONTEXT_BUFFER_CAPACITY, LINE_RECORD_SLAB_CAPACITY, MATCH_SPAN_SLAB_CAPACITY,
    OUTPUT_BUFFER_CAPACITY, PATH_SCRATCH_CAPACITY, READ_CHUNK_BYTES, RETAIN_BUFFER_CAP_BYTES,
    SUMMARY_OUTPUT_BUFFER_CAPACITY, flush_bytes,
};
use crate::types::{LineMatchRecord, MatchSpan};

pub use crate::replacement::{InterpolateContext, ReplacementSegment, ReplacementTemplate};

/// Capture-group spans for a run of matches, line-relative.
///
/// Group `g` of match `m` lives at `slots[m * group_count + g]`. `group_count` includes
/// group 0, the whole match. In `write_match_line`, match `m` is the `m`-th span of the
/// view. In `write_batch`, match `m` is `spans[m]` of the batch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaptureSlots {
    /// Flat storage, `group_count` entries per match.
    pub slots: Vec<Option<MatchSpan>>,
    /// Capture groups per match, group 0 included.
    pub group_count: u16,
}

impl CaptureSlots {
    /// Empty storage for matches with `group_count` groups each.
    pub fn new(group_count: u16) -> Self {
        Self {
            slots: Vec::new(),
            group_count,
        }
    }

    /// Like `new`, with room for `match_capacity` matches.
    pub fn with_capacity(group_count: u16, match_capacity: usize) -> Self {
        let slot_capacity = match_capacity.saturating_mul(usize::from(group_count));
        Self {
            slots: Vec::with_capacity(slot_capacity),
            group_count,
        }
    }

    /// Drops every stored match and keeps the allocation and `group_count`.
    pub fn clear(&mut self) {
        self.slots.clear();
    }

    /// Number of matches stored.
    pub fn match_count(&self) -> usize {
        match usize::from(self.group_count) {
            0 => 0,
            group_count => self.slots.len() / group_count,
        }
    }

    /// Appends one match. `group_spans` must hold exactly `group_count` entries.
    pub fn push_match_slots(&mut self, group_spans: &[Option<MatchSpan>]) {
        assert_eq!(group_spans.len(), usize::from(self.group_count));
        assert_eq!(self.slots.len() % usize::from(self.group_count).max(1), 0);
        self.slots.extend_from_slice(group_spans);
    }

    /// Span of group `group_index` in match `match_index`, or `None` when the group did not
    /// participate or either index is out of range.
    pub fn get(&self, match_index: usize, group_index: u16) -> Option<MatchSpan> {
        if group_index >= self.group_count {
            return None;
        }
        let flat_index = match_index
            .checked_mul(usize::from(self.group_count))?
            .checked_add(usize::from(group_index))?;
        self.slots.get(flat_index).copied().flatten()
    }
}

/// Which optional buffers an `IoArena` allocates up front.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IoArenaConfig {
    /// `-A`, `-B`, `-C`, or `--passthru` is active.
    pub needs_context: bool,
    /// `-r` references capture groups.
    pub needs_captures: bool,
    /// `-U` is active.
    pub needs_multiline: bool,
    /// `-l`, `-c`, `--count-matches`, `-q`, or `--files-without-match`: a file writes a line
    /// or two, so the output buffer is small.
    pub is_summary: bool,
    /// The printer reads match spans: colour, `-o`, `--vimgrep`, `--column`, `-r`, `--stats`,
    /// `--json`, or `--count-matches`. Without it the span slab is not allocated up front.
    pub needs_spans: bool,
}

/// Capacities an arena returns to between files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct InitialCapacities {
    read_buffer: usize,
    transcode_buffer: usize,
    match_spans: usize,
    line_records: usize,
    capture_slots: usize,
    context_ring: usize,
    output_buffer: usize,
}

impl InitialCapacities {
    fn for_config(config: IoArenaConfig) -> Self {
        let needs_records = config.needs_context || config.needs_multiline;
        Self {
            read_buffer: READ_CHUNK_BYTES,
            transcode_buffer: 0,
            match_spans: if config.needs_spans || config.needs_captures {
                MATCH_SPAN_SLAB_CAPACITY
            } else {
                0
            },
            line_records: if needs_records {
                LINE_RECORD_SLAB_CAPACITY
            } else {
                0
            },
            capture_slots: if config.needs_captures {
                MATCH_SPAN_SLAB_CAPACITY
            } else {
                0
            },
            context_ring: if config.needs_context {
                CONTEXT_BUFFER_CAPACITY
            } else {
                0
            },
            output_buffer: if config.is_summary {
                SUMMARY_OUTPUT_BUFFER_CAPACITY
            } else {
                OUTPUT_BUFFER_CAPACITY
            },
        }
    }
}

/// Every buffer one worker needs to read, search, and format one file.
#[derive(Debug)]
pub struct IoArena {
    /// Zero-initialised to `READ_CHUNK_BYTES` so safe `Read::read` can fill it. Callers
    /// track the valid length themselves.
    pub read_buffer: Vec<u8>,
    /// Decoded UTF-16 or `-E` output. Allocated on first use.
    pub transcode_buffer: Vec<u8>,
    /// Secondary match-span slab.
    pub match_spans: Vec<MatchSpan>,
    /// Context and `-U` line records. Empty unless context or multiline is active.
    pub line_records: Vec<LineMatchRecord>,
    /// Capture groups for `-r`. Empty unless captures are needed.
    pub capture_slots: CaptureSlots,
    /// Contiguous before-context bytes. Empty unless context is active.
    pub context_ring: Vec<u8>,
    /// Formatted output waiting to be flushed.
    pub output_buffer: Vec<u8>,
    /// Bytes of pending output at which the search flushes `output_buffer`. Fixed at
    /// three quarters of its initial capacity, so a search that writes less than a quarter
    /// of that between flush checks never grows the buffer.
    pub flush_threshold_bytes: usize,
    initial: InitialCapacities,
}

impl IoArena {
    /// Allocates every buffer the `config` needs.
    pub fn new(config: IoArenaConfig) -> Self {
        let initial = InitialCapacities::for_config(config);
        assert!(initial.read_buffer >= READ_CHUNK_BYTES);
        assert!(initial.output_buffer >= SUMMARY_OUTPUT_BUFFER_CAPACITY);
        assert!(initial.output_buffer <= OUTPUT_BUFFER_CAPACITY);
        Self {
            read_buffer: vec![0; initial.read_buffer],
            transcode_buffer: Vec::with_capacity(initial.transcode_buffer),
            match_spans: Vec::with_capacity(initial.match_spans),
            line_records: Vec::with_capacity(initial.line_records),
            capture_slots: CaptureSlots {
                slots: Vec::with_capacity(initial.capture_slots),
                group_count: 0,
            },
            context_ring: Vec::with_capacity(initial.context_ring),
            output_buffer: Vec::with_capacity(initial.output_buffer),
            flush_threshold_bytes: flush_bytes(initial.output_buffer),
            initial,
        }
    }

    /// Clears every buffer and shrinks any whose allocation exceeds
    /// `RETAIN_BUFFER_CAP_BYTES` back to its initial capacity. Call it between files, never
    /// in the hot loop. It allocates nothing.
    pub fn reset_for_next_file(&mut self) {
        shrink_back(
            &mut self.read_buffer,
            self.initial.read_buffer,
            self.initial.read_buffer,
        );
        shrink_back(&mut self.transcode_buffer, 0, self.initial.transcode_buffer);
        shrink_back(&mut self.match_spans, 0, self.initial.match_spans);
        shrink_back(&mut self.line_records, 0, self.initial.line_records);
        shrink_back(&mut self.capture_slots.slots, 0, self.initial.capture_slots);
        shrink_back(&mut self.context_ring, 0, self.initial.context_ring);
        shrink_back(&mut self.output_buffer, 0, self.initial.output_buffer);
        self.capture_slots.clear();
        assert_eq!(self.output_buffer.len(), 0);
        assert_eq!(self.match_spans.len(), 0);
    }

    /// Bytes currently reserved across every buffer.
    pub fn reserved_bytes(&self) -> usize {
        fn bytes_of<T>(vec: &Vec<T>) -> usize {
            vec.capacity().saturating_mul(std::mem::size_of::<T>())
        }
        bytes_of(&self.read_buffer)
            + bytes_of(&self.transcode_buffer)
            + bytes_of(&self.match_spans)
            + bytes_of(&self.line_records)
            + bytes_of(&self.capture_slots.slots)
            + bytes_of(&self.context_ring)
            + bytes_of(&self.output_buffer)
    }
}

/// Truncates `vec` to `keep_len` and, when its allocation is over the retain cap, shrinks it
/// to `initial_capacity`.
fn shrink_back<T>(vec: &mut Vec<T>, keep_len: usize, initial_capacity: usize) {
    assert!(keep_len <= initial_capacity.max(keep_len));
    let reserved_bytes = vec.capacity().saturating_mul(std::mem::size_of::<T>());
    vec.truncate(keep_len);
    if reserved_bytes > RETAIN_BUFFER_CAP_BYTES {
        vec.shrink_to(initial_capacity);
        assert!(vec.capacity() <= reserved_bytes);
    }
}

/// The path of the entry being visited, built in place with no allocation per entry.
///
/// On Unix the path is raw bytes; on other platforms it is a `PathBuf`.
#[derive(Debug)]
pub struct PathScratch {
    #[cfg(unix)]
    buf: Vec<u8>,
    #[cfg(not(unix))]
    buf: std::path::PathBuf,
}

impl Default for PathScratch {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(unix)]
impl PathScratch {
    /// Allocates `PATH_SCRATCH_CAPACITY` bytes.
    pub fn new() -> Self {
        Self {
            buf: Vec::with_capacity(PATH_SCRATCH_CAPACITY),
        }
    }

    /// Replaces the whole path with `path`.
    pub fn set_root(&mut self, path: &Path) {
        use std::os::unix::ffi::OsStrExt;
        self.buf.clear();
        self.buf.extend_from_slice(path.as_os_str().as_bytes());
    }

    /// Appends `name` as a new component and returns the length to pass to `pop_to`.
    pub fn push_component(&mut self, name: &[u8]) -> usize {
        assert!(!name.contains(&b'/'), "a component never holds a separator");
        let saved_len = self.buf.len();
        if saved_len > 0 && self.buf[saved_len - 1] != b'/' {
            self.buf.push(b'/');
        }
        self.buf.extend_from_slice(name);
        saved_len
    }

    /// Truncates back to a length returned by `push_component`.
    pub fn pop_to(&mut self, saved_len: usize) {
        assert!(saved_len <= self.buf.len());
        self.buf.truncate(saved_len);
    }

    /// The current path.
    pub fn as_path(&self) -> &Path {
        use std::os::unix::ffi::OsStrExt;
        Path::new(std::ffi::OsStr::from_bytes(&self.buf))
    }

    /// The current path as raw bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf
    }

    /// Bytes allocated for the path.
    pub fn capacity_bytes(&self) -> usize {
        self.buf.capacity()
    }
}

#[cfg(not(unix))]
impl PathScratch {
    /// Allocates `PATH_SCRATCH_CAPACITY` bytes.
    pub fn new() -> Self {
        Self {
            buf: std::path::PathBuf::with_capacity(PATH_SCRATCH_CAPACITY),
        }
    }

    /// Replaces the whole path with `path`.
    pub fn set_root(&mut self, path: &Path) {
        self.buf.clear();
        self.buf.push(path);
    }

    /// Appends `name` as a new component and returns the length to pass to `pop_to`.
    pub fn push_component(&mut self, name: &[u8]) -> usize {
        let saved_len = self.buf.as_os_str().len();
        self.buf.push(String::from_utf8_lossy(name).as_ref());
        saved_len
    }

    /// Pops components until the path is no longer than `saved_len`.
    pub fn pop_to(&mut self, saved_len: usize) {
        assert!(saved_len <= self.buf.as_os_str().len());
        while self.buf.as_os_str().len() > saved_len {
            if !self.buf.pop() {
                break;
            }
        }
    }

    /// The current path.
    pub fn as_path(&self) -> &Path {
        &self.buf
    }

    /// The current path as raw bytes.
    pub fn as_bytes(&self) -> &[u8] {
        self.buf.as_os_str().as_encoded_bytes()
    }

    /// Bytes allocated for the path.
    pub fn capacity_bytes(&self) -> usize {
        self.buf.capacity()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ByteOffset;

    fn span(start: u32, end: u32) -> MatchSpan {
        MatchSpan::new(ByteOffset(start), ByteOffset(end))
    }

    #[test]
    fn capture_slots_index_by_match_and_group() {
        let mut slots = CaptureSlots::new(3);
        slots.push_match_slots(&[Some(span(0, 5)), Some(span(0, 2)), None]);
        slots.push_match_slots(&[Some(span(6, 9)), None, Some(span(7, 9))]);
        assert_eq!(slots.match_count(), 2);
        assert_eq!(slots.get(0, 1), Some(span(0, 2)));
        assert_eq!(slots.get(0, 2), None);
        assert_eq!(slots.get(1, 2), Some(span(7, 9)));
        assert_eq!(slots.get(2, 0), None);
        assert_eq!(slots.get(0, 3), None);
        assert_eq!(slots.get(usize::MAX, 1), None);
        slots.clear();
        assert_eq!(slots.match_count(), 0);
        assert_eq!(slots.group_count, 3);
    }

    #[test]
    fn capture_slots_with_zero_groups_is_empty() {
        let slots = CaptureSlots::new(0);
        assert_eq!(slots.match_count(), 0);
        assert_eq!(slots.get(0, 0), None);
    }

    #[test]
    #[should_panic(expected = "assertion")]
    fn capture_slots_reject_wrong_group_count() {
        let mut slots = CaptureSlots::new(2);
        slots.push_match_slots(&[None]);
    }

    #[test]
    fn arena_preallocates_what_the_config_asks_for() {
        let plain = IoArena::new(IoArenaConfig::default());
        assert_eq!(plain.read_buffer.len(), READ_CHUNK_BYTES);
        assert_eq!(plain.match_spans.capacity(), 0);
        assert!(plain.output_buffer.capacity() >= OUTPUT_BUFFER_CAPACITY);
        assert_eq!(
            plain.flush_threshold_bytes,
            flush_bytes(OUTPUT_BUFFER_CAPACITY)
        );
        let spans = IoArena::new(IoArenaConfig {
            needs_spans: true,
            ..IoArenaConfig::default()
        });
        assert!(spans.match_spans.capacity() >= MATCH_SPAN_SLAB_CAPACITY);
        let summary = IoArena::new(IoArenaConfig {
            is_summary: true,
            ..IoArenaConfig::default()
        });
        assert_eq!(
            summary.output_buffer.capacity(),
            SUMMARY_OUTPUT_BUFFER_CAPACITY
        );
        assert_eq!(
            summary.flush_threshold_bytes,
            flush_bytes(SUMMARY_OUTPUT_BUFFER_CAPACITY)
        );
        assert_eq!(plain.context_ring.capacity(), 0);
        assert_eq!(plain.line_records.capacity(), 0);
        let full = IoArena::new(IoArenaConfig {
            needs_context: true,
            needs_captures: true,
            needs_multiline: true,
            ..IoArenaConfig::default()
        });
        assert!(full.context_ring.capacity() >= CONTEXT_BUFFER_CAPACITY);
        assert!(full.line_records.capacity() >= LINE_RECORD_SLAB_CAPACITY);
        assert!(full.capture_slots.slots.capacity() >= MATCH_SPAN_SLAB_CAPACITY);
        assert!(full.reserved_bytes() > plain.reserved_bytes());
    }

    #[test]
    fn reset_clears_and_keeps_allocations_under_the_cap() {
        let mut arena = IoArena::new(IoArenaConfig::default());
        let reserved_bytes = arena.reserved_bytes();
        arena.output_buffer.extend_from_slice(b"pending");
        arena.match_spans.push(span(0, 1));
        arena.transcode_buffer.extend_from_slice(&[1; 1024]);
        arena.reset_for_next_file();
        assert!(arena.output_buffer.is_empty());
        assert!(arena.match_spans.is_empty());
        assert!(arena.transcode_buffer.is_empty());
        assert!(arena.reserved_bytes() >= reserved_bytes);
    }

    #[test]
    fn reset_shrinks_oversized_buffers_back_to_initial() {
        let mut arena = IoArena::new(IoArenaConfig::default());
        let grown_bytes = RETAIN_BUFFER_CAP_BYTES + 1;
        arena.read_buffer.resize(grown_bytes, 0);
        arena.output_buffer.resize(grown_bytes, 0);
        arena.transcode_buffer.resize(grown_bytes, 0);
        arena.reset_for_next_file();
        assert_eq!(arena.read_buffer.len(), READ_CHUNK_BYTES);
        assert!(arena.read_buffer.capacity() < RETAIN_BUFFER_CAP_BYTES);
        assert!(arena.output_buffer.capacity() < RETAIN_BUFFER_CAP_BYTES);
        assert!(arena.output_buffer.capacity() >= OUTPUT_BUFFER_CAPACITY);
        assert!(arena.transcode_buffer.capacity() < RETAIN_BUFFER_CAP_BYTES);
        assert!(arena.reserved_bytes() < 2 * RETAIN_BUFFER_CAP_BYTES);
    }

    #[test]
    fn reset_keeps_a_buffer_that_is_exactly_at_the_cap() {
        let mut arena = IoArena::new(IoArenaConfig::default());
        arena.output_buffer = Vec::with_capacity(RETAIN_BUFFER_CAP_BYTES);
        let capacity = arena.output_buffer.capacity();
        assert!(capacity >= RETAIN_BUFFER_CAP_BYTES);
        arena.output_buffer.push(1);
        arena.reset_for_next_file();
        let shrinks = capacity > RETAIN_BUFFER_CAP_BYTES;
        assert_eq!(arena.output_buffer.capacity() == capacity, !shrinks);
    }

    #[cfg(unix)]
    #[test]
    fn path_scratch_pushes_and_pops_components() {
        let mut scratch = PathScratch::new();
        assert!(scratch.capacity_bytes() >= PATH_SCRATCH_CAPACITY);
        scratch.set_root(Path::new("root"));
        let after_root = scratch.push_component(b"dir");
        let after_dir = scratch.push_component(b"file.txt");
        assert_eq!(scratch.as_bytes(), b"root/dir/file.txt");
        assert_eq!(scratch.as_path(), Path::new("root/dir/file.txt"));
        scratch.pop_to(after_dir);
        assert_eq!(scratch.as_bytes(), b"root/dir");
        scratch.pop_to(after_root);
        assert_eq!(scratch.as_bytes(), b"root");
    }

    #[cfg(unix)]
    #[test]
    fn path_scratch_handles_root_slash_and_empty_root() {
        let mut scratch = PathScratch::new();
        scratch.set_root(Path::new("/"));
        scratch.push_component(b"etc");
        assert_eq!(scratch.as_bytes(), b"/etc");
        scratch.set_root(Path::new(""));
        scratch.push_component(b"a");
        assert_eq!(scratch.as_bytes(), b"a");
        scratch.set_root(Path::new("dir/"));
        scratch.push_component(b"a");
        assert_eq!(scratch.as_bytes(), b"dir/a");
    }

    #[cfg(unix)]
    #[test]
    fn path_scratch_preserves_invalid_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let mut scratch = PathScratch::new();
        scratch.set_root(Path::new("d"));
        scratch.push_component(&[0xFF, 0xFE]);
        assert_eq!(scratch.as_path().as_os_str().as_bytes(), b"d/\xFF\xFE");
    }

    #[cfg(unix)]
    #[test]
    #[should_panic(expected = "assertion")]
    fn path_scratch_rejects_pop_beyond_length() {
        let mut scratch = PathScratch::new();
        scratch.pop_to(1);
    }
}
