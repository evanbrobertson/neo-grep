//! Named upper bounds for every buffer, queue, and loop in the workspace.
//!
//! Each constant has one meaning and one unit. The compile-time assertions at the bottom
//! pin the relationships that the search and walk crates rely on.

/// Bytes requested per `read()` call and the size of `IoArena::read_buffer` (256 KiB).
pub const READ_CHUNK_BYTES: usize = 256 * 1024;

/// L1d-resident sub-window that the scan loops process at a time (32 KiB).
pub const SCAN_SUBWINDOW_BYTES: usize = 32 * 1024;

/// Exact upstream binary-detection boundary, NUL-sniffed as one unit (64 KiB).
pub const BINARY_SNIFF_WINDOW_BYTES: usize = 64 * 1024;

/// Free space below which the read buffer compacts its unconsumed tail (64 KiB).
pub const COMPACT_THRESHOLD_BYTES: usize = 64 * 1024;

/// Size of the walker-owned `getdents64` buffer (32 KiB).
pub const GETDENTS_BUFFER_BYTES: usize = 32 * 1024;

/// Hard bound on a single line that has no terminator (256 MiB).
pub const MAX_LINE_BYTES: usize = 256 * 1024 * 1024;

/// Hard bound on the full-file buffer used by `-U` (1 GiB).
pub const MAX_MULTILINE_FILE_BYTES: usize = 1024 * 1024 * 1024;

/// Capacity above which a buffer shrinks back between files (4 MiB).
pub const RETAIN_BUFFER_CAP_BYTES: usize = 4 * 1024 * 1024;

/// Entries in the secondary match-span slab (64 KiB of `MatchSpan`).
pub const MATCH_SPAN_SLAB_CAPACITY: usize = 8_192;

/// Entries in the context and `-U` line-record slab (64 KiB of `LineMatchRecord`).
pub const LINE_RECORD_SLAB_CAPACITY: usize = 2_048;

/// Bytes in the contiguous before-context buffer (64 KiB).
pub const CONTEXT_BUFFER_CAPACITY: usize = 64 * 1024;

/// Bytes in a worker's output buffer for line output (1 MiB). The search flushes it at three
/// quarters (`flush_bytes`), so it never grows. Smaller buffers cost one `write` per 48 KiB (64
/// KiB buffer) or 192 KiB (256 KiB buffer) on a walk with tens of megabytes of output, and a
/// 125 MB walk ran 6% to 25% slower; the pages of an unused buffer are never touched.
pub const OUTPUT_BUFFER_CAPACITY: usize = 1024 * 1024;

/// Bytes in a worker's output buffer for `-l`, `-c`, `--count-matches`, `-q`, and
/// `--files-without-match`, which write about one short line per file (16 KiB).
pub const SUMMARY_OUTPUT_BUFFER_CAPACITY: usize = 16 * 1024;

/// Bytes of output a batching stdout sink collects from small files before it takes the lock
/// and writes (16 KiB).
pub const SINK_BATCH_BYTES: usize = 16 * 1024;

/// Milliseconds a batching stdout sink keeps a small file's output before it writes it, when
/// the batch has not filled up. It bounds how long a consumer such as `head` or `fzf` waits for
/// the first lines, and how long a run goes on after the consumer has closed the pipe, while
/// a contended run still writes in blocks.
pub const SINK_BATCH_MAX_AGE_MS: u64 = 10;

/// Bytes of one file's output that a batching stdout sink keeps in memory, without the stdout
/// lock, while the file is searched (4 MiB). A larger file takes the lock and streams from then
/// on. Each worker may hold this much, so it bounds the memory the sink adds. 0 turns holding
/// off: every file with more output than one buffer then takes the lock at its first chunk.
pub const SINK_HOLD_BYTES: usize = 4 * 1024 * 1024;

/// Capacity above which a sink gives its held buffer back once the file is written (1 MiB).
pub const SINK_HOLD_RETAIN_BYTES: usize = 1024 * 1024;

/// Bytes of pending output at which a worker flushes a buffer of `capacity_bytes`: three
/// quarters, so one more line or batch fits without growing the buffer.
pub const fn flush_bytes(capacity_bytes: usize) -> usize {
    capacity_bytes / 4 * 3
}

/// Bytes pre-allocated for the walker's path scratch (4 KiB).
pub const PATH_SCRATCH_CAPACITY: usize = 4 * 1024;

/// Bytes in the fixed per-worker DFA state slab (2 MiB).
pub const MAX_DFA_CACHE_BYTES: usize = 2 * 1024 * 1024;

/// Deepest directory nesting the walker follows.
pub const MAX_WALK_DEPTH: usize = 4_096;

/// Hard cap on `-j` and `RIPGREP_THREADS`.
pub const MAX_WORKERS: usize = 256;

/// Items in one worker's local work-stealing deque before it falls back to in-thread DFS.
pub const LOCAL_DEQUE_MAX_ITEMS: usize = 1_024;

const _: () = assert!(READ_CHUNK_BYTES.is_power_of_two());
const _: () = assert!(SCAN_SUBWINDOW_BYTES.is_power_of_two());
const _: () = assert!(BINARY_SNIFF_WINDOW_BYTES == 2 * SCAN_SUBWINDOW_BYTES);
const _: () = assert!(READ_CHUNK_BYTES.is_multiple_of(BINARY_SNIFF_WINDOW_BYTES));
const _: () = assert!(READ_CHUNK_BYTES.is_multiple_of(SCAN_SUBWINDOW_BYTES));
const _: () = assert!(COMPACT_THRESHOLD_BYTES <= READ_CHUNK_BYTES);
const _: () = assert!(COMPACT_THRESHOLD_BYTES >= BINARY_SNIFF_WINDOW_BYTES);
const _: () = assert!(GETDENTS_BUFFER_BYTES >= 4 * 1024);
const _: () = assert!(MAX_LINE_BYTES < u32::MAX as usize);
const _: () = assert!(MAX_LINE_BYTES >= READ_CHUNK_BYTES);
const _: () = assert!(MAX_MULTILINE_FILE_BYTES < u32::MAX as usize);
const _: () = assert!(MAX_MULTILINE_FILE_BYTES >= MAX_LINE_BYTES);
const _: () = assert!(RETAIN_BUFFER_CAP_BYTES >= READ_CHUNK_BYTES);
const _: () = assert!(RETAIN_BUFFER_CAP_BYTES >= OUTPUT_BUFFER_CAPACITY);
const _: () = assert!(MATCH_SPAN_SLAB_CAPACITY * 8 == 64 * 1024);
const _: () = assert!(LINE_RECORD_SLAB_CAPACITY * 32 == 64 * 1024);
const _: () = assert!(CONTEXT_BUFFER_CAPACITY <= RETAIN_BUFFER_CAP_BYTES);
const _: () = assert!(OUTPUT_BUFFER_CAPACITY >= 2 * READ_CHUNK_BYTES);
const _: () = assert!(SUMMARY_OUTPUT_BUFFER_CAPACITY < OUTPUT_BUFFER_CAPACITY);
const _: () = assert!(SINK_BATCH_BYTES < OUTPUT_BUFFER_CAPACITY);
const _: () = assert!(SINK_HOLD_BYTES == 0 || SINK_HOLD_BYTES >= OUTPUT_BUFFER_CAPACITY);
const _: () = assert!(SINK_HOLD_RETAIN_BYTES <= SINK_HOLD_BYTES);
const _: () = assert!(OUTPUT_BUFFER_CAPACITY.is_multiple_of(4));
const _: () = assert!(SUMMARY_OUTPUT_BUFFER_CAPACITY.is_multiple_of(4));
const _: () = assert!(PATH_SCRATCH_CAPACITY >= 256);
const _: () = assert!(MAX_DFA_CACHE_BYTES >= 1024 * 1024);
const _: () = assert!(MAX_WALK_DEPTH > 0);
const _: () = assert!(MAX_WORKERS > 0);
const _: () = assert!(MAX_WORKERS <= u16::MAX as usize);
const _: () = assert!(LOCAL_DEQUE_MAX_ITEMS.is_power_of_two());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_values_match() {
        assert_eq!(READ_CHUNK_BYTES, 262_144);
        assert_eq!(SCAN_SUBWINDOW_BYTES, 32_768);
        assert_eq!(BINARY_SNIFF_WINDOW_BYTES, 65_536);
        assert_eq!(OUTPUT_BUFFER_CAPACITY, 1_048_576);
        assert_eq!(SUMMARY_OUTPUT_BUFFER_CAPACITY, 16_384);
        assert_eq!(MAX_LINE_BYTES, 268_435_456);
        assert_eq!(MAX_MULTILINE_FILE_BYTES, 1_073_741_824);
        assert_eq!(MAX_WORKERS, 256);
        assert_eq!(LOCAL_DEQUE_MAX_ITEMS, 1_024);
    }

    #[test]
    fn flush_threshold_is_three_quarters() {
        let threshold_bytes = flush_bytes(OUTPUT_BUFFER_CAPACITY);
        assert_eq!(threshold_bytes, 786_432);
        assert_eq!(flush_bytes(SUMMARY_OUTPUT_BUFFER_CAPACITY), 12_288);
        assert!(threshold_bytes < OUTPUT_BUFFER_CAPACITY);
    }
}
