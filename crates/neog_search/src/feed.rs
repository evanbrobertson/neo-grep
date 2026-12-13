//! The buffered reader: fills the scan buffer, strips BOMs, decodes, and cuts windows.
//!
//! The scan buffer holds the bytes the search loops look at. When the input needs decoding,
//! the raw bytes go through a staging buffer first and the scan buffer holds UTF-8.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

use encoding_rs::{CoderResult, Decoder, Encoding, UTF_8};
use memchr::{memchr, memrchr};
use neog_common::limits::{
    BINARY_SNIFF_WINDOW_BYTES, COMPACT_THRESHOLD_BYTES, MAX_LINE_BYTES, MAX_MULTILINE_FILE_BYTES,
    READ_CHUNK_BYTES,
};

use crate::error::SearchError;
use crate::plan::EncodingPlan;
use crate::prefetch::{Chunk, HEAD_BYTES, Prefetcher};

/// Where the bytes come from.
pub(crate) enum Source<'r> {
    /// An open file, read until `read` returns 0.
    File(File),
    /// Standard input.
    Stdin,
    /// Any other reader, such as a decompressor or a `--pre` command's output.
    Reader(&'r mut dyn Read),
}

impl Source<'_> {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::File(file) => file.read(dst),
            Self::Stdin => io::stdin().read(dst),
            Self::Reader(reader) => reader.read(dst),
        }
    }

    /// Regular files return full reads until the end, so a window can wait for a full 64 KiB.
    fn is_file(&self) -> bool {
        matches!(self, Self::File(_))
    }
}

/// Asks the kernel to read ahead. Linux only, once per file that fills its first chunk.
#[cfg(target_os = "linux")]
#[cold]
#[inline(never)]
fn advise_sequential(source: &Source<'_>) {
    if let Source::File(file) = source {
        rustix::fs::fadvise(file, 0, None, rustix::fs::Advice::Sequential).ok();
    }
}

#[cfg(not(target_os = "linux"))]
#[cold]
#[inline(never)]
fn advise_sequential(_source: &Source<'_>) {}

/// What the buffer holds right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Window {
    /// Complete lines in `[start, end)` to search, and the end of the range to sniff for NUL.
    /// The sniff range reaches past `end` over the partial line that follows, as the reads of
    /// `rg` do.
    Ready(usize, usize, usize),
    /// The buffer needs more bytes first.
    NeedMore,
    /// Every byte was consumed and the input ended.
    Done,
}

/// Whether large files are read ahead by helper threads.
enum Prefetch {
    /// Every read is a `read()` on the calling thread.
    Off,
    /// Helpers already read from byte `READ_CHUNK_BYTES` on, where the first `read()` of a
    /// regular file ends. The first refill checks that it did.
    Armed(Box<Prefetcher>),
    /// Helpers are reading.
    Running(Box<Prefetcher>),
}

/// The buffered, optionally decoding, reader of one file.
pub(crate) struct Feed<'a, 'r> {
    pub buf: &'a mut Vec<u8>,
    pub filled: usize,
    pub consumed: usize,
    pub abs_base: u64,
    other: &'a mut Vec<u8>,
    source: Source<'r>,
    decoder: Option<Decoder>,
    raw_start: usize,
    raw_end: usize,
    raw_eof: bool,
    budget_initial: u64,
    budget_bytes: u64,
    grow_limit_bytes: usize,
    eof: bool,
    wait_full: bool,
    /// How many bytes `rg`'s line buffer can hold. It reads that much past the last line it
    /// handed out, and triples when a line fills it, and it never shrinks.
    read_bytes: usize,
    /// A NUL ends what `rg` reads at a time as a line terminator does, because `rg` either
    /// converts it to one or stops there.
    nul_ends_read: bool,
    started: bool,
    first_window: bool,
    /// The input still owes the short first fill `rg` sees: its first full read ends at
    /// `first_fill_bytes`, and the window before it is searched before the rest is read.
    short_first_fill: bool,
    first_fill_bytes: usize,
    encoding: EncodingPlan,
    prefetch: Prefetch,
    /// File offset of the next byte `source` hands out.
    raw_pos: u64,
    /// The helper whose chunk buffer is the scan buffer now.
    buf_lane: Option<usize>,
    /// The range of the scan buffer known to hold no NUL, from a helper's look at its chunk.
    clean: (usize, usize),
    /// What the first full read should learn about the file: sizes from which to read ahead
    /// with helpers or to hand the file to the chunk search.
    probe: Probe,
    /// Set by the probe when the file is large enough for the chunk search to take it.
    split_len: Option<u64>,
    /// The first read was cut to `FIRST_READ_BYTES`, so the sequential read-ahead hint, which
    /// goes with a first read that fills the buffer, is still owed.
    hint_owed: bool,
}

/// The sizes at which a file changes how it is read. A file is not asked for its size
/// unless its first read filled the whole buffer, which a small file never does.
#[derive(Debug, Clone, Copy)]
struct Probe {
    prefetch_bytes: Option<u64>,
    split_bytes: Option<u64>,
}

/// The bytes `rg` sees before its second full read of standard input: `std`'s stdin buffers
/// 8 KiB on the first small read (the 3-byte BOM probe) and hands out what is left of it
/// before it reads straight into the caller's buffer again.
const STDIN_FIRST_FILL_BYTES: usize = 8 * 1024;

/// Free bytes the scan buffer must have before a read, or it grows.
const MIN_FREE_BYTES: usize = 16;

/// Room the buffer keeps beyond the last byte of a file it grew to hold, so the read that
/// finds the end of the file has somewhere to go.
const GROW_SLACK_BYTES: usize = MIN_FREE_BYTES;

/// A line longer than the buffer grows it straight to the end of the file when that is at most
/// this many bytes. Past it the buffer doubles, so a short long line in a huge file does not
/// allocate the rest of the file.
const LONG_LINE_JUMP_BYTES: usize = 16 * 1024 * 1024;

/// What the first read of a plain file asks for when no helper thread and no chunk search can
/// take the file over: one of `rg`'s read windows. A search that ends at its first match, as `-l`
/// and `-q` do, then copies 64 KiB of a file that matches early instead of 256 KiB, and a longer
/// file is read on from there.
const FIRST_READ_BYTES: usize = BINARY_SNIFF_WINDOW_BYTES;

/// What `rg -z` reads before the rest of a file that no decompressor claims: it peeks the
/// first 8 bytes to look for a compression magic number and hands them out on their own.
const ZIP_HEADER_BYTES: usize = 8;

impl<'a, 'r> Feed<'a, 'r> {
    /// Builds a feed over `source`. The first buffer is the scan buffer. The second is the
    /// staging buffer, used only when decoding. `max_bytes` caps the bytes searched.
    pub fn new(
        buffers: (&'a mut Vec<u8>, &'a mut Vec<u8>),
        source: Source<'r>,
        encoding: EncodingPlan,
        max_bytes: Option<u64>,
    ) -> Self {
        let (buf, other) = buffers;
        assert!(
            buf.len() >= READ_CHUNK_BYTES,
            "the scan buffer starts at the chunk size"
        );
        let budget = max_bytes.unwrap_or(u64::MAX);
        let wait_full = source.is_file();
        let short_first_fill = matches!(source, Source::Stdin);
        Self {
            buf,
            filled: 0,
            consumed: 0,
            abs_base: 0,
            other,
            source,
            decoder: None,
            raw_start: 0,
            raw_end: 0,
            raw_eof: false,
            budget_initial: budget,
            budget_bytes: budget,
            grow_limit_bytes: MAX_LINE_BYTES,
            eof: false,
            wait_full,
            read_bytes: BINARY_SNIFF_WINDOW_BYTES,
            nul_ends_read: false,
            started: false,
            first_window: true,
            short_first_fill,
            first_fill_bytes: STDIN_FIRST_FILL_BYTES,
            encoding,
            prefetch: Prefetch::Off,
            raw_pos: 0,
            buf_lane: None,
            clean: (0, 0),
            probe: Probe {
                prefetch_bytes: None,
                split_bytes: None,
            },
            split_len: None,
            hint_owed: false,
        }
    }

    /// Reads a file of at least `min_bytes` ahead with helper threads. The size is asked for
    /// only once the first read has filled the buffer, so a small file costs no `statx`.
    pub fn allow_prefetch(&mut self, min_bytes: u64) {
        self.probe.prefetch_bytes = Some(min_bytes);
    }

    /// Offers a regular file of at least `min_bytes` to the chunk search, see `split_file`.
    pub fn allow_split(&mut self, min_bytes: u64) {
        self.probe.split_bytes = Some(min_bytes);
    }

    /// Runs after a first read that filled the buffer: asks for the file size once and
    /// either offers the file to the chunk search or starts the helper threads.
    fn probe_size(&mut self) {
        let Probe {
            prefetch_bytes,
            split_bytes,
        } = self.probe;
        let Source::File(file) = &self.source else {
            return;
        };
        if prefetch_bytes.is_none() && split_bytes.is_none() {
            return;
        }
        let Ok(meta) = file.metadata() else {
            return;
        };
        if self.eof || !meta.is_file() {
            return;
        }
        let end = meta.len();
        if split_bytes.is_some_and(|min| end >= min) {
            self.split_len = Some(end);
            return;
        }
        self.arm_prefetch(end);
    }

    fn arm_prefetch(&mut self, end: u64) {
        let (Some(min_bytes), Source::File(file)) = (self.probe.prefetch_bytes, &self.source)
        else {
            return;
        };
        let first = READ_CHUNK_BYTES as u64;
        if end < min_bytes.max(first + 1) {
            return;
        }
        if let Ok(prefetcher) = Prefetcher::start(file, first, end) {
            self.prefetch = Prefetch::Armed(Box::new(prefetcher));
        }
    }

    /// The open file and its size when nothing but the first full read has happened and the
    /// chunk search may take the file over. The scan buffer then holds the first 256 KiB
    /// untouched, so a search that declines continues as if nothing was offered.
    pub fn split_file(&self) -> Option<(&File, u64)> {
        let len = self.split_len?;
        let Source::File(file) = &self.source else {
            return None;
        };
        let untouched = self.decoder.is_none()
            && self.consumed == 0
            && self.abs_base == 0
            && self.raw_pos == READ_CHUNK_BYTES as u64
            && self.filled as u64 == self.raw_pos;
        untouched.then_some((file, len))
    }

    /// True when the input is a plain file, not a reader or standard input.
    pub fn is_file(&self) -> bool {
        self.source.is_file()
    }

    /// The chunk search reported the whole file: nothing is left to read.
    pub fn finish_split(&mut self, len: u64) {
        self.abs_base = len;
        self.consumed = 0;
        self.filled = 0;
        self.eof = true;
    }

    /// The bytes the first read returned, which `split_file` left untouched.
    pub fn first_bytes(&self) -> &[u8] {
        &self.buf[..self.filled]
    }

    /// The chunk search declined the file: read ahead with helpers as a large file would be.
    pub fn decline_split(&mut self) {
        if let Some(len) = self.split_len.take() {
            self.arm_prefetch(len);
        }
    }

    /// Under `-z`, a plain file is read through `rg`'s decompression reader, whose first
    /// reads are the 8-byte magic-number peek and then the rest of the file.
    pub fn peek_zip_header(&mut self) {
        if matches!(self.source, Source::File(_)) {
            self.short_first_fill = true;
            self.first_fill_bytes = ZIP_HEADER_BYTES;
        }
    }

    /// The range of the scan buffer a helper found free of NUL, `(from, to)`.
    pub fn known_clean(&self) -> (usize, usize) {
        self.clean
    }

    /// True when the next refill comes from the helpers. The first call after the first
    /// read checks that the helpers start where that read ended, and stops them if not.
    pub fn prefetching(&mut self) -> bool {
        match std::mem::replace(&mut self.prefetch, Prefetch::Off) {
            Prefetch::Off => false,
            Prefetch::Running(prefetcher) => {
                self.prefetch = Prefetch::Running(prefetcher);
                true
            }
            Prefetch::Armed(prefetcher) => {
                if !self.started {
                    self.prefetch = Prefetch::Armed(prefetcher);
                    return false;
                }
                let aligned =
                    !self.eof && self.decoder.is_none() && self.raw_pos == READ_CHUNK_BYTES as u64;
                if aligned {
                    self.prefetch = Prefetch::Running(prefetcher);
                }
                aligned
            }
        }
    }

    /// Takes the next chunk from the helpers. The buffer then holds the unconsumed tail
    /// followed by the chunk. `consumed` moves, so the caller resets what depends on it.
    pub fn refill_prefetched(&mut self) -> Result<(), SearchError> {
        let Prefetch::Running(prefetcher) = &mut self.prefetch else {
            unreachable!("refill_prefetched runs only while prefetching");
        };
        let next = prefetcher.next_chunk().map_err(SearchError::Read)?;
        let Some(chunk) = next else {
            return self.finish_prefetch();
        };
        let last = prefetcher.is_finished();
        self.install_chunk(chunk)?;
        if last {
            self.finish_prefetch()?;
        }
        Ok(())
    }

    /// The helpers read up to the size the file had when they started. Reads on the searching
    /// thread take over from where they ended and go on until `read` returns 0, as `rg`'s do,
    /// so a file that grew meanwhile is searched whole.
    fn finish_prefetch(&mut self) -> Result<(), SearchError> {
        let Prefetch::Running(prefetcher) = std::mem::replace(&mut self.prefetch, Prefetch::Off)
        else {
            unreachable!("finish_prefetch runs only while prefetching");
        };
        prefetcher.finish().map_err(SearchError::Read)?;
        let Source::File(file) = &mut self.source else {
            unreachable!("only a file is read ahead");
        };
        file.seek(SeekFrom::Start(self.raw_pos))
            .map_err(SearchError::Read)?;
        Ok(())
    }

    /// Makes `chunk` the end of the scan buffer. A short tail goes in front of the chunk's
    /// data in the chunk's own buffer, which then becomes the scan buffer. A long tail stays
    /// where it is, and the data is appended.
    fn install_chunk(&mut self, chunk: Chunk) -> Result<(), SearchError> {
        let tail = self.filled - self.consumed;
        let Chunk {
            buf,
            len,
            nul,
            lane,
        } = chunk;
        assert!(self.consumed <= self.filled);
        let data_abs = self.abs_base + self.filled as u64;
        let clean_to = nul.unwrap_or(len);
        if tail <= HEAD_BYTES {
            let mut fresh = buf;
            let from = HEAD_BYTES - tail;
            fresh[from..HEAD_BYTES].copy_from_slice(&self.buf[self.consumed..self.filled]);
            let old = std::mem::replace(self.buf, fresh);
            self.consumed = from;
            self.filled = HEAD_BYTES + len;
            self.abs_base = data_abs - HEAD_BYTES as u64;
            self.clean = (HEAD_BYTES, HEAD_BYTES + clean_to);
            self.recycle(old);
            self.buf_lane = Some(lane);
        } else {
            if self.consumed > 0 {
                self.compact();
            }
            let need = self.filled + len;
            if need > self.grow_limit_bytes {
                return Err(SearchError::LineTooLong);
            }
            if self.buf.len() < need {
                self.buf.resize(need, 0);
            }
            self.buf[self.filled..need].copy_from_slice(&buf[HEAD_BYTES..HEAD_BYTES + len]);
            self.filled = need;
            self.clean = (0, 0);
            if let Prefetch::Running(prefetcher) = &self.prefetch {
                prefetcher.recycle(lane, buf);
            }
        }
        self.raw_pos += len as u64;
        Ok(())
    }

    /// Gives a buffer the scan buffer replaced back to the helper that made it.
    fn recycle(&self, old: Vec<u8>) {
        if let (Prefetch::Running(prefetcher), Some(lane)) = (&self.prefetch, self.buf_lane) {
            prefetcher.recycle(lane, old);
        }
    }

    /// Switches to reading the whole input into one buffer, as `-U` needs.
    pub fn for_multiline(&mut self) {
        self.grow_limit_bytes = MAX_MULTILINE_FILE_BYTES;
        self.wait_full = false;
        let cap = MAX_MULTILINE_FILE_BYTES as u64;
        self.budget_bytes = self.budget_bytes.min(cap);
        self.budget_initial = self.budget_initial.min(cap);
    }

    /// Reads until the input ends or the budget runs out.
    pub fn read_all(&mut self) -> Result<(), SearchError> {
        while !self.eof {
            self.read_more()?;
        }
        Ok(())
    }

    /// Bytes of free room after the filled part of the buffer.
    pub fn free(&self) -> usize {
        self.buf.len() - self.filled
    }

    /// File offset one past the last byte the loops consumed.
    pub fn consumed_offset(&self) -> u64 {
        self.abs_base + self.consumed as u64
    }

    /// Puts the buffers back where the arena expects them.
    pub fn finish(&mut self) {
        if self.decoder.take().is_some() {
            std::mem::swap(self.buf, self.other);
        }
    }

    /// The bytes `rg` sees in its first `read`: its decoding reader hands out the first 3
    /// bytes alone. When they hold a line terminator, the lines up to the last one are
    /// searched before anything else is read, so a NUL later in the file cannot hide them.
    fn leading_window(&self, term: u8) -> Option<Window> {
        const FIRST_READ_BYTES: usize = 3;
        if self.decoder.is_some() || self.abs_base != 0 || self.consumed != 0 {
            return None;
        }
        if self.filled < FIRST_READ_BYTES {
            return None;
        }
        let first = &self.buf[..FIRST_READ_BYTES];
        let last_term = memrchr(term, first);
        let last_nul = if self.nul_ends_read {
            memrchr(0, first)
        } else {
            None
        };
        let end = last_term.max(last_nul)? + 1;
        Some(Window::Ready(0, end, FIRST_READ_BYTES))
    }

    /// True while the short first read `rg` makes of this input has not been searched, so the
    /// bytes the buffer holds beyond it are not yet read as far as `rg` is concerned.
    pub fn first_fill_pending(&self) -> bool {
        self.short_first_fill
    }

    /// Tells the feed that the file is searched for NUL, so a NUL ends a read of `rg` as a
    /// line terminator does.
    pub fn watch_nul(&mut self, on: bool) {
        self.nul_ends_read = on;
    }

    /// Decides which window the buffer can hand out next.
    pub fn window(&mut self, term: u8) -> Window {
        let (window, read_bytes) = self.next_window(term);
        if let Window::Ready(_, _, sniff_end) = window {
            self.first_window = false;
            self.short_first_fill &= sniff_end < self.first_fill_bytes;
            self.read_bytes = read_bytes;
        }
        window
    }

    /// The window and the size of `rg`'s line buffer once it is cut.
    fn next_window(&self, term: u8) -> (Window, usize) {
        let avail = self.filled - self.consumed;
        assert!(self.consumed <= self.filled && self.filled <= self.buf.len());
        if self.first_window {
            if let Some(window) = self.leading_window(term) {
                return (window, self.read_bytes);
            }
        }
        if avail == 0 {
            let window = if self.eof {
                Window::Done
            } else {
                Window::NeedMore
            };
            return (window, self.read_bytes);
        }
        let mut read_bytes = self.read_bytes;
        let mut candidate = self.consumed + avail.min(read_bytes);
        if self.wait_full && !self.eof && avail < read_bytes {
            return (Window::NeedMore, read_bytes);
        }
        if self.short_first_fill && self.filled > self.first_fill_bytes {
            assert!(self.abs_base == 0 && self.consumed < self.first_fill_bytes);
            let first_fill = self.first_fill_bytes;
            // A short fill without a line terminator is not searched: `rg` reads on until
            // one shows up, and sniffs every byte it reads.
            if memrchr(term, &self.buf[self.consumed..first_fill]).is_some() {
                candidate = candidate.min(first_fill);
            }
        }
        // A line that fills `rg`'s buffer makes it read on into a buffer three times as big.
        // The bytes of one read are sniffed together, and the buffer stays that big.
        while self.wait_full && !self.ends_in_read(term, self.consumed, candidate) {
            let bigger = read_bytes.saturating_mul(3).min(self.grow_limit_bytes);
            if candidate == self.filled && self.eof || bigger == read_bytes {
                break;
            }
            if !self.eof && self.filled < self.consumed + bigger {
                return (Window::NeedMore, read_bytes);
            }
            read_bytes = bigger;
            candidate = self.filled.min(self.consumed + read_bytes);
        }
        (self.cut_window(term, candidate), read_bytes)
    }

    /// True when the bytes `rg` read in `[from, to)` hold a line terminator, or a NUL that it
    /// turns into one or stops at.
    fn ends_in_read(&self, term: u8, from: usize, to: usize) -> bool {
        let read = &self.buf[from..to];
        memchr(term, read).is_some() || (self.nul_ends_read && memchr(0, read).is_some())
    }

    /// The window that ends at the last terminator before `candidate`, or at the first one
    /// after it.
    fn cut_window(&self, term: u8, candidate: usize) -> Window {
        if candidate == self.filled && self.eof {
            return Window::Ready(self.consumed, self.filled, self.filled);
        }
        if let Some(index) = memrchr(term, &self.buf[self.consumed..candidate]) {
            return Window::Ready(self.consumed, self.consumed + index + 1, candidate);
        }
        if let Some(index) = memchr(term, &self.buf[candidate..self.filled]) {
            let end = candidate + index + 1;
            return Window::Ready(self.consumed, end, end);
        }
        if self.eof {
            Window::Ready(self.consumed, self.filled, self.filled)
        } else {
            Window::NeedMore
        }
    }

    /// True when free room is low enough that compaction should run before the next read.
    pub fn wants_compaction(&self) -> bool {
        self.free() < COMPACT_THRESHOLD_BYTES && self.consumed > 0
    }

    /// Moves the unconsumed tail to the front and returns how far everything moved.
    pub fn compact(&mut self) -> usize {
        let shift = self.consumed;
        assert!(shift > 0 && shift <= self.filled);
        self.buf.copy_within(shift..self.filled, 0);
        self.filled -= shift;
        self.consumed = 0;
        self.abs_base += shift as u64;
        shift
    }

    fn grow_if_full(&mut self) -> Result<(), SearchError> {
        if self.free() >= MIN_FREE_BYTES {
            return Ok(());
        }
        let current = self.buf.len();
        if current >= self.grow_limit_bytes {
            return Err(SearchError::LineTooLong);
        }
        let doubled = (current * 2).min(self.grow_limit_bytes);
        let target = self.rest_of_file_len().unwrap_or(doubled);
        self.buf.resize(target, 0);
        assert!(self.free() >= MIN_FREE_BYTES);
        Ok(())
    }

    /// The buffer length that holds the bytes read so far and everything the file still has to
    /// give, when that is known and small enough to allocate for a line that may span it. A
    /// long line then grows the buffer once, where doubling would zero-fill and free every
    /// step in between, and the allocator would keep the freed steps resident. `None` for
    /// anything but a plain file with a size: a pipe, a decoder, a `/proc` file (size 0), or a
    /// file that is not longer than what was read from it, which has been truncated, is not a
    /// regular file, or sits at its end.
    fn rest_of_file_len(&self) -> Option<usize> {
        let Source::File(file) = &self.source else {
            return None;
        };
        if self.decoder.is_some() || !matches!(self.prefetch, Prefetch::Off) {
            return None;
        }
        let size = file.metadata().ok()?.len();
        let rest = size
            .checked_sub(self.raw_pos)
            .filter(|&rest| size > 0 && rest > 0)?;
        let rest = rest
            .min(self.budget_bytes)
            .min(self.grow_limit_bytes as u64);
        let target = usize::try_from(self.filled as u64 + rest).ok()?;
        // Room for the read that finds the end, so a file that ends exactly at the buffer's end
        // does not grow it once more.
        let target = target.checked_add(GROW_SLACK_BYTES)?;
        (target <= LONG_LINE_JUMP_BYTES).then_some(target.min(self.grow_limit_bytes))
    }

    /// Reads once, or decodes one more batch. Sets `eof` when the input ends.
    pub fn read_more(&mut self) -> Result<(), SearchError> {
        if !self.started {
            self.started = true;
            return self.first_read();
        }
        if self.decoder.is_some() {
            return self.decode_more();
        }
        self.raw_read()
    }

    fn raw_read(&mut self) -> Result<(), SearchError> {
        self.grow_if_full()?;
        let mut want = self
            .free()
            .min(usize::try_from(self.budget_bytes).unwrap_or(usize::MAX));
        if want == 0 {
            self.eof = true;
            return Ok(());
        }
        if self.cuts_first_read() {
            want = want.min(FIRST_READ_BYTES);
            self.hint_owed = true;
        }
        let start = self.filled;
        let count = self
            .source
            .read(&mut self.buf[start..start + want])
            .map_err(SearchError::Read)?;
        self.filled += count;
        self.budget_bytes -= count as u64;
        self.raw_pos += count as u64;
        self.eof = count == 0 || self.budget_bytes == 0;
        let filled_first = start == 0 && count == READ_CHUNK_BYTES && self.consumed == 0;
        if filled_first || (self.hint_owed && self.raw_pos >= READ_CHUNK_BYTES as u64) {
            self.hint_owed = false;
            advise_sequential(&self.source);
            self.probe_size();
        }
        Ok(())
    }

    /// True for the first read of a plain file that nothing will read ahead or split, and that
    /// is searched as it comes: no decoder, no multiline, no short first fill.
    fn cuts_first_read(&self) -> bool {
        self.raw_pos == 0
            && self.filled == 0
            && self.wait_full
            && !self.short_first_fill
            && self.decoder.is_none()
            && self.probe.prefetch_bytes.is_none()
            && self.probe.split_bytes.is_none()
    }

    fn first_read(&mut self) -> Result<(), SearchError> {
        self.raw_read()?;
        if matches!(self.encoding, EncodingPlan::Raw) || self.filled == 0 {
            return Ok(());
        }
        self.apply_bom()
    }

    /// Picks the encoding from the start of the file, as `rg` does. A UTF-16 BOM wins over
    /// `-E`. A UTF-8 BOM is stripped, and `-E` still decodes what follows it, even `-E utf-8`,
    /// which replaces invalid bytes. Without `-E` and without a UTF-16 BOM the bytes are
    /// searched as they are.
    #[cold]
    #[inline(never)]
    fn apply_bom(&mut self) -> Result<(), SearchError> {
        let mut decode_with = match self.encoding {
            EncodingPlan::Named(encoding) => Some(encoding),
            _ => None,
        };
        if let Some((encoding, bom_len)) = Encoding::for_bom(&self.buf[..self.filled]) {
            if encoding == UTF_8 {
                self.buf.copy_within(bom_len..self.filled, 0);
                self.filled -= bom_len;
            } else {
                decode_with = Some(encoding);
            }
        }
        let Some(encoding) = decode_with else {
            return Ok(());
        };
        let raw_len = self.filled;
        self.filled = 0;
        self.budget_bytes = self.budget_initial;
        self.eof = false;
        self.begin_decoding(encoding, raw_len)
    }

    /// Switches the feed to decoding. `raw_len` raw bytes already sit in the scan buffer.
    #[cold]
    #[inline(never)]
    fn begin_decoding(
        &mut self,
        encoding: &'static Encoding,
        raw_len: usize,
    ) -> Result<(), SearchError> {
        std::mem::swap(self.buf, self.other);
        if self.buf.len() < READ_CHUNK_BYTES {
            self.buf.resize(READ_CHUNK_BYTES, 0);
        }
        assert!(self.other.len() >= READ_CHUNK_BYTES);
        self.decoder = Some(encoding.new_decoder_with_bom_removal());
        self.raw_start = 0;
        self.raw_end = raw_len;
        self.raw_eof = false;
        self.decode_more()
    }

    /// Pulls raw bytes into the staging buffer when it is empty.
    fn refill_raw(&mut self) -> Result<(), SearchError> {
        if self.raw_start < self.raw_end || self.raw_eof {
            return Ok(());
        }
        let count = self
            .source
            .read(&mut self.other[..])
            .map_err(SearchError::Read)?;
        self.raw_start = 0;
        self.raw_end = count;
        self.raw_eof = count == 0;
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn decode_more(&mut self) -> Result<(), SearchError> {
        loop {
            self.refill_raw()?;
            self.grow_if_full()?;
            let limit = self
                .free()
                .min(usize::try_from(self.budget_bytes).unwrap_or(usize::MAX));
            if limit == 0 {
                self.eof = true;
                return Ok(());
            }
            let Some(decoder) = self.decoder.as_mut() else {
                return Ok(());
            };
            let end = self.filled + limit;
            let (result, read, written, _) = decoder.decode_to_utf8(
                &self.other[self.raw_start..self.raw_end],
                &mut self.buf[self.filled..end],
                self.raw_eof,
            );
            self.raw_start += read;
            self.filled += written;
            self.budget_bytes -= written as u64;
            let finished = result == CoderResult::InputEmpty && self.raw_eof;
            if finished || self.budget_bytes == 0 {
                self.eof = true;
                return Ok(());
            }
            if result == CoderResult::OutputFull || written > 0 {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::prefetch::CHUNK_BYTES;

    fn buffers() -> (Vec<u8>, Vec<u8>) {
        (vec![0; READ_CHUNK_BYTES], vec![0; READ_CHUNK_BYTES])
    }

    fn drain(feed: &mut Feed<'_, '_>) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            match feed.window(b'\n') {
                Window::Done => return out,
                Window::NeedMore => feed.read_more().unwrap(),
                Window::Ready(start, end, _) => {
                    out.extend_from_slice(&feed.buf[start..end]);
                    feed.consumed = end;
                    if feed.wants_compaction() {
                        feed.compact();
                    }
                }
            }
        }
    }

    fn run(bytes: &[u8], encoding: EncodingPlan, max: Option<u64>) -> Vec<u8> {
        let (mut scan, mut stage) = buffers();
        let mut cursor = Cursor::new(bytes.to_vec());
        let source = Source::Reader(&mut cursor);
        let mut feed = Feed::new((&mut scan, &mut stage), source, encoding, max);
        let out = drain(&mut feed);
        feed.finish();
        out
    }

    #[test]
    fn reads_everything_across_compactions() {
        let mut data = Vec::new();
        for index in 0..100_000_u32 {
            data.extend_from_slice(format!("line {index}\n").as_bytes());
        }
        assert!(data.len() > 3 * READ_CHUNK_BYTES);
        assert_eq!(run(&data, EncodingPlan::Raw, None), data);
    }

    #[test]
    fn a_line_longer_than_the_buffer_grows_it() {
        let mut data = vec![b'x'; 3 * READ_CHUNK_BYTES];
        data.push(b'\n');
        data.extend_from_slice(b"tail");
        assert_eq!(run(&data, EncodingPlan::Raw, None), data);
    }

    #[test]
    fn max_bytes_truncates() {
        let data = b"one\ntwo\nthree\n".to_vec();
        assert_eq!(run(&data, EncodingPlan::Raw, Some(6)), b"one\ntw".to_vec());
        assert_eq!(run(&data, EncodingPlan::Raw, Some(0)), Vec::<u8>::new());
    }

    #[test]
    fn strips_a_utf8_bom_only_when_decoding_is_on() {
        let data = b"\xEF\xBB\xBFhello\n".to_vec();
        assert_eq!(run(&data, EncodingPlan::Auto, None), b"hello\n".to_vec());
        assert_eq!(run(&data, EncodingPlan::Raw, None), data);
    }

    #[test]
    fn decodes_utf16_with_a_bom() {
        let mut little = vec![0xFF, 0xFE];
        for unit in "h\u{e9}llo\n".encode_utf16() {
            little.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(
            run(&little, EncodingPlan::Auto, None),
            "h\u{e9}llo\n".as_bytes()
        );
        let mut big = vec![0xFE, 0xFF];
        for unit in "ab\n".encode_utf16() {
            big.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(run(&big, EncodingPlan::Auto, None), b"ab\n".to_vec());
        assert_eq!(run(&little, EncodingPlan::Raw, None), little);
    }

    #[test]
    fn decodes_a_named_encoding() {
        let latin1 = Encoding::for_label(b"latin1").unwrap();
        let out = run(b"caf\xE9\n", EncodingPlan::Named(latin1), None);
        assert_eq!(out, "caf\u{e9}\n".as_bytes());
    }

    /// Like `drain`, but refills from the helper threads when the feed is read ahead.
    fn drain_read_ahead(feed: &mut Feed<'_, '_>) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            match feed.window(b'\n') {
                Window::Done => return out,
                Window::NeedMore if feed.prefetching() => feed.refill_prefetched().unwrap(),
                Window::NeedMore => feed.read_more().unwrap(),
                Window::Ready(start, end, _) => {
                    out.extend_from_slice(&feed.buf[start..end]);
                    feed.consumed = end;
                }
            }
        }
    }

    fn numbered_lines(count: u32) -> Vec<u8> {
        (0..count)
            .flat_map(|index| format!("line {index}\n").into_bytes())
            .collect()
    }

    #[test]
    fn a_file_that_grows_during_read_ahead_is_read_to_its_end() {
        let path = std::env::temp_dir().join(format!("neog-feed-grow-{}", std::process::id()));
        let mut data = numbered_lines(200_000);
        assert!(data.len() > 2 * CHUNK_BYTES);
        std::fs::write(&path, &data).unwrap();
        let (mut scan, mut stage) = buffers();
        let source = Source::File(File::open(&path).unwrap());
        let mut feed = Feed::new((&mut scan, &mut stage), source, EncodingPlan::Raw, None);
        feed.allow_prefetch(1);
        feed.read_more().unwrap();
        assert!(matches!(feed.prefetch, Prefetch::Armed(_)));
        // The helpers know the size from before the append.
        let grown = numbered_lines(70_000);
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut file, &grown).unwrap();
        data.extend_from_slice(&grown);
        let out = drain_read_ahead(&mut feed);
        feed.finish();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(out.len(), data.len());
        assert!(out == data, "the bytes differ");
    }

    #[test]
    fn a_file_that_shrinks_during_read_ahead_ends_where_it_ends() {
        let path = std::env::temp_dir().join(format!("neog-feed-shrink-{}", std::process::id()));
        let data = numbered_lines(200_000);
        std::fs::write(&path, &data).unwrap();
        let (mut scan, mut stage) = buffers();
        let source = Source::File(File::open(&path).unwrap());
        let mut feed = Feed::new((&mut scan, &mut stage), source, EncodingPlan::Raw, None);
        feed.allow_prefetch(1);
        feed.read_more().unwrap();
        let keep = data.len() / 2;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(keep as u64)
            .unwrap();
        let out = drain_read_ahead(&mut feed);
        feed.finish();
        std::fs::remove_file(&path).unwrap();
        assert!(out == data[..keep], "{} bytes of {keep}", out.len());
    }

    /// A feed over a temp file named for the test, with the buffers it reads into.
    fn temp_file(name: &str, data: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("neog-feed-{name}-{}", std::process::id()));
        std::fs::write(&path, data).unwrap();
        path
    }

    fn long_line(len: usize) -> Vec<u8> {
        let mut data = vec![b'x'; len];
        data.push(b'\n');
        data.extend_from_slice(b"tail\n");
        data
    }

    /// Reads the whole file through a feed with the default buffers and returns what it saw
    /// and the length the scan buffer ended with.
    fn read_file(path: &std::path::Path, max: Option<u64>) -> (Vec<u8>, usize) {
        let (mut scan, mut stage) = buffers();
        let source = Source::File(File::open(path).unwrap());
        let mut feed = Feed::new((&mut scan, &mut stage), source, EncodingPlan::Raw, max);
        let out = drain(&mut feed);
        feed.finish();
        (out, scan.len())
    }

    #[test]
    fn a_long_line_in_a_file_grows_the_buffer_once() {
        let data = long_line(3 * 1024 * 1024 + 5);
        let path = temp_file("once", &data);
        let (out, buffer_len) = read_file(&path, None);
        std::fs::remove_file(&path).unwrap();
        assert!(out == data, "the bytes differ");
        assert_eq!(buffer_len, data.len() + GROW_SLACK_BYTES);
    }

    #[test]
    fn a_file_that_ends_with_a_full_buffer_is_not_grown_for_nothing() {
        let data = vec![b'x'; 2 * READ_CHUNK_BYTES - 40];
        let mut data = data;
        data.extend_from_slice(&[b'y'; 40]);
        let path = temp_file("exact", &data);
        let (out, buffer_len) = read_file(&path, None);
        std::fs::remove_file(&path).unwrap();
        assert!(out == data, "the bytes differ");
        assert_eq!(buffer_len, data.len() + GROW_SLACK_BYTES);
    }

    #[test]
    fn a_long_line_in_a_pseudo_file_doubles_the_buffer() {
        // `/proc` files report size 0.
        let path = std::path::Path::new("/proc/self/status");
        let (mut scan, mut stage) = buffers();
        let source = Source::File(File::open(path).unwrap());
        let mut feed = Feed::new((&mut scan, &mut stage), source, EncodingPlan::Raw, None);
        feed.filled = feed.buf.len();
        feed.raw_pos = feed.filled as u64;
        feed.grow_if_full().unwrap();
        assert_eq!(feed.buf.len(), 2 * READ_CHUNK_BYTES);
    }

    #[test]
    fn a_long_line_in_a_pipe_doubles_the_buffer() {
        let (mut scan, mut stage) = buffers();
        let mut cursor = Cursor::new(long_line(3 * 1024 * 1024));
        let source = Source::Reader(&mut cursor);
        let mut feed = Feed::new((&mut scan, &mut stage), source, EncodingPlan::Raw, None);
        feed.filled = feed.buf.len();
        feed.grow_if_full().unwrap();
        assert_eq!(feed.buf.len(), 2 * READ_CHUNK_BYTES);
    }

    #[test]
    fn a_file_shorter_than_what_was_read_doubles_the_buffer() {
        let path = temp_file("shrunk", &long_line(READ_CHUNK_BYTES / 2));
        let (mut scan, mut stage) = buffers();
        let source = Source::File(File::open(&path).unwrap());
        let mut feed = Feed::new((&mut scan, &mut stage), source, EncodingPlan::Raw, None);
        // The feed has read more than the file holds, as after a truncation.
        feed.filled = feed.buf.len();
        feed.raw_pos = feed.filled as u64;
        feed.grow_if_full().unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(feed.buf.len(), 2 * READ_CHUNK_BYTES);
    }

    #[test]
    fn a_file_that_grows_while_it_is_read_is_read_to_its_end() {
        let path = temp_file("growing", &long_line(2 * READ_CHUNK_BYTES));
        let (mut scan, mut stage) = buffers();
        let source = Source::File(File::open(&path).unwrap());
        let mut feed = Feed::new((&mut scan, &mut stage), source, EncodingPlan::Raw, None);
        feed.read_more().unwrap();
        let mut data = long_line(2 * READ_CHUNK_BYTES);
        // The file doubles after the first read, then the buffer fills and grows.
        let more = long_line(5 * READ_CHUNK_BYTES);
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut file, &more).unwrap();
        data.extend_from_slice(&more);
        let out = drain(&mut feed);
        feed.finish();
        std::fs::remove_file(&path).unwrap();
        assert!(out == data, "the bytes differ");
    }

    #[test]
    fn a_budget_smaller_than_the_file_limits_the_growth() {
        let data = long_line(3 * 1024 * 1024);
        let path = temp_file("budget", &data);
        let budget = 700 * 1024;
        let (out, buffer_len) = read_file(&path, Some(budget as u64));
        std::fs::remove_file(&path).unwrap();
        assert!(out == data[..budget], "the bytes differ");
        assert_eq!(buffer_len, budget + GROW_SLACK_BYTES);
    }

    #[test]
    fn a_line_longer_than_the_limit_is_an_error() {
        let path = temp_file("toolong", &vec![b'x'; 3 * READ_CHUNK_BYTES]);
        let (mut scan, mut stage) = buffers();
        let source = Source::File(File::open(&path).unwrap());
        let mut feed = Feed::new((&mut scan, &mut stage), source, EncodingPlan::Raw, None);
        feed.grow_limit_bytes = 2 * READ_CHUNK_BYTES;
        let error = loop {
            match feed.window(b'\n') {
                Window::NeedMore => {
                    if let Err(error) = feed.read_more() {
                        break error;
                    }
                }
                other => panic!("no window expected, got {other:?}"),
            }
        };
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(error, SearchError::LineTooLong));
        assert_eq!(feed.buf.len(), 2 * READ_CHUNK_BYTES);
    }

    #[test]
    fn the_first_read_of_a_plain_file_is_one_window_unless_something_takes_the_file_over() {
        let data = long_line(READ_CHUNK_BYTES * 3);
        let path = temp_file("firstread", &data);
        for (probe, expected) in [(false, FIRST_READ_BYTES), (true, READ_CHUNK_BYTES)] {
            let (mut scan, mut stage) = buffers();
            let source = Source::File(File::open(&path).unwrap());
            let mut feed = Feed::new((&mut scan, &mut stage), source, EncodingPlan::Raw, None);
            if probe {
                feed.allow_split(1);
            }
            feed.read_more().unwrap();
            assert_eq!(feed.filled, expected, "probe {probe}");
            // The rest of the buffer is filled by the reads after it, to the same bytes.
            while feed.free() >= MIN_FREE_BYTES && !feed.eof {
                feed.read_more().unwrap();
            }
            assert_eq!(feed.filled, READ_CHUNK_BYTES, "probe {probe}");
            assert!(feed.buf[..feed.filled] == data[..READ_CHUNK_BYTES]);
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_line_longer_than_the_jump_limit_still_doubles() {
        let data = long_line(LONG_LINE_JUMP_BYTES);
        let path = temp_file("jump", &data);
        let (mut scan, mut stage) = buffers();
        let source = Source::File(File::open(&path).unwrap());
        let mut feed = Feed::new((&mut scan, &mut stage), source, EncodingPlan::Raw, None);
        while feed.free() >= MIN_FREE_BYTES {
            feed.read_more().unwrap();
        }
        feed.grow_if_full().unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(feed.buf.len(), 2 * READ_CHUNK_BYTES);
    }

    #[test]
    fn windows_snap_to_terminators() {
        let (mut scan, mut stage) = buffers();
        let mut data = vec![b'a'; 100];
        data.push(b'\n');
        data.extend_from_slice(b"partial");
        let mut cursor = Cursor::new(data);
        let source = Source::Reader(&mut cursor);
        let mut feed = Feed::new((&mut scan, &mut stage), source, EncodingPlan::Raw, None);
        assert_eq!(feed.window(b'\n'), Window::NeedMore);
        feed.read_more().unwrap();
        assert_eq!(feed.window(b'\n'), Window::Ready(0, 101, 108));
        feed.consumed = 101;
        assert_eq!(feed.window(b'\n'), Window::NeedMore);
        feed.read_more().unwrap();
        assert_eq!(feed.window(b'\n'), Window::Ready(101, 108, 108));
    }

    #[test]
    fn a_line_longer_than_the_read_makes_every_later_read_bigger() {
        // `rg` reads 64 KiB, and a line that fills that makes its buffer three times as big
        // and read on. The buffer keeps that size, so later windows are as big.
        let path = std::env::temp_dir().join(format!("neog-feed-long-read-{}", std::process::id()));
        let mut data = vec![b'a'; 150_000];
        data.push(b'\n');
        data.extend_from_slice(&vec![b'b'; 100][..99]);
        data.push(b'\n');
        data.extend(std::iter::repeat_n(b'c', 400_000));
        data.push(b'\n');
        std::fs::write(&path, &data).unwrap();
        let (mut scan, mut stage) = buffers();
        let file = std::fs::File::open(&path).unwrap();
        let mut feed = Feed::new(
            (&mut scan, &mut stage),
            Source::File(file),
            EncodingPlan::Raw,
            None,
        );
        let window = |feed: &mut Feed<'_, '_>| loop {
            match feed.window(b'\n') {
                Window::NeedMore => feed.read_more().unwrap(),
                other => break other,
            }
        };
        // The first read is 64 KiB with no terminator, so the buffer grows to 192 KiB.
        assert_eq!(window(&mut feed), Window::Ready(0, 150_101, 196_608));
        feed.consumed = 150_101;
        // The last line is 400,000 bytes: the buffer grows to 576 KiB, and keeps that size.
        assert_eq!(window(&mut feed), Window::Ready(150_101, 550_102, 550_102));
        assert_eq!(feed.read_bytes, 589_824);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_nul_in_a_read_ends_it_like_a_terminator_when_it_is_watched() {
        let path = std::env::temp_dir().join(format!("neog-feed-nul-{}", std::process::id()));
        let mut data = vec![b'a'; 100_000];
        data[30_000] = 0;
        data.push(b'\n');
        data.extend_from_slice(b"tail\n");
        std::fs::write(&path, &data).unwrap();
        for (watching, read_bytes) in [(false, 196_608), (true, 65_536)] {
            let (mut scan, mut stage) = buffers();
            let file = std::fs::File::open(&path).unwrap();
            let source = Source::File(file);
            let mut feed = Feed::new((&mut scan, &mut stage), source, EncodingPlan::Raw, None);
            feed.watch_nul(watching);
            while feed.window(b'\n') == Window::NeedMore {
                feed.read_more().unwrap();
            }
            // Without the watch, the first 64 KiB holds no terminator, so `rg` reads on. With
            // it, the NUL in them ends the read, and the buffer keeps its size.
            assert_eq!(feed.read_bytes, read_bytes, "watching: {watching}");
        }
        std::fs::remove_file(&path).unwrap();
    }
}
