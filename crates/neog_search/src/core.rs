//! The per-file search state and the loop that feeds windows to the searchers.

use memchr::memchr;
use neog_common::limits::SCAN_SUBWINDOW_BYTES;
use neog_common::{
    BinaryMode, CaptureSlots, FileOffset, FileStats, LineMatchRecord, MatchSpan, OutputSink,
    PrinterSink,
};
use neog_regex::{EngineOps, SearchScratch};

use crate::error::SearchError;
use crate::feed::{Feed, Window};
use crate::lines::{line_end_after, terminator_len};
use crate::plan::{Mode, Plan};
use crate::split::SplitEnv;

/// The worker buffers a search writes into. The scan buffer is not here: it lives in the
/// `Feed`, so a line slice never aliases the output buffers.
pub(crate) struct Out<'a> {
    pub output: &'a mut Vec<u8>,
    /// Bytes of pending output at which `maybe_flush` flushes `output`.
    pub flush_bytes: usize,
    pub spans: &'a mut Vec<MatchSpan>,
    pub records: &'a mut Vec<LineMatchRecord>,
    pub captures: &'a mut CaptureSlots,
    pub ring: &'a mut Vec<u8>,
}

/// A file offset that may be absent, stored in one word with `u64::MAX` for "none".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MaybeOffset(u64);

impl MaybeOffset {
    pub const NONE: Self = Self(u64::MAX);

    pub fn set(&mut self, offset: u64) {
        assert!(offset < u64::MAX, "a file offset is below the sentinel");
        self.0 = offset;
    }

    pub fn get(self) -> Option<u64> {
        (self.0 != u64::MAX).then_some(self.0)
    }

    pub fn is_some(self) -> bool {
        self.0 != u64::MAX
    }

    pub fn is_none(self) -> bool {
        self.0 == u64::MAX
    }
}

/// Counters and cursors for one file. Offsets named `abs` are file offsets. Other offsets
/// index the scan buffer, which a file holds in one `u32` at most (`MAX_MULTILINE_FILE_BYTES`).
#[derive(Debug)]
pub(crate) struct State {
    pub abs_base: u64,
    pub line_no: u64,
    pub visited_abs: u64,
    /// File offset where the last sunk line ends, which is where `rg` has read to.
    pub pos_abs: u64,
    /// File offset where the line that reached the `-m` limit ends. `rg` counts the bytes
    /// searched up to there, not up to the context lines that follow.
    pub limit_end_abs: u64,
    /// File offset where the window being searched ends, which is how far `rg` has read
    /// when it skips ahead.
    pub window_end_abs: u64,
    /// File offset where the new lines of the window being searched start.
    pub window_start_abs: u64,
    pub sunk_total: u64,
    pub flushed_bytes: u64,
    pub ring_abs_start: u64,
    pub ring_line_no: u64,
    pub stopped_at: MaybeOffset,
    pub binary_offset: MaybeOffset,
    pub count_pos: u32,
    pub after_left: u32,
    pub trail_left: u32,
    /// The range of the scan buffer a helper thread found free of NUL.
    pub clean: (u32, u32),
    pub has_sunk: bool,
    pub limit_hit: bool,
    pub stop: bool,
    pub binary_mode: BinaryMode,
}

const _: () = assert!(size_of::<State>() <= 128);

/// Bytes of unread data in which a line terminator shows that the data is lines, not one long
/// run, so a NUL in it is found when its window is cut.
const LINE_HEAD_BYTES: usize = 4096;

/// A scan-buffer index as the `u32` the state keeps.
pub(crate) fn buffer_index(index: usize) -> u32 {
    match u32::try_from(index) {
        Ok(index) => index,
        Err(_) => unreachable!("buffers are bounded by MAX_MULTILINE_FILE_BYTES, which fits u32"),
    }
}

impl State {
    fn new() -> Self {
        Self {
            abs_base: 0,
            line_no: 1,
            visited_abs: 0,
            pos_abs: 0,
            limit_end_abs: 0,
            window_end_abs: 0,
            window_start_abs: 0,
            sunk_total: 0,
            flushed_bytes: 0,
            ring_abs_start: 0,
            ring_line_no: 1,
            stopped_at: MaybeOffset::NONE,
            binary_offset: MaybeOffset::NONE,
            count_pos: 0,
            after_left: 0,
            trail_left: 0,
            clean: (0, 0),
            has_sunk: false,
            limit_hit: false,
            stop: false,
            binary_mode: BinaryMode::Quit,
        }
    }

    /// True once a line was sunk as a match.
    pub fn has_matched(&self) -> bool {
        self.sunk_total > 0
    }

    /// The range of the scan buffer a helper found free of NUL.
    pub fn clean_range(&self) -> (usize, usize) {
        (self.clean.0 as usize, self.clean.1 as usize)
    }

    /// The scan-buffer index `count_pos` holds.
    pub fn count_at(&self) -> usize {
        self.count_pos as usize
    }
}

/// Everything one file's search touches, apart from the scan buffer.
pub(crate) struct Core<'a, E, P, O, const COUNT_LINES: bool> {
    pub plan: &'a Plan,
    pub mode: Mode,
    pub engine: &'a E,
    pub scratch: &'a mut SearchScratch,
    pub printer: &'a mut P,
    pub sink: &'a mut O,
    pub io: Out<'a>,
    pub st: State,
    pub stats: FileStats,
    /// False when the printer ignores spans, so a matching line is found and written
    /// without looking for the matches after the first.
    pub spans_needed: bool,
    /// True when the search ends at the first matching line: the plan's fast path asks for
    /// it, or the printer needs only the existence of a match and the loop is a general one.
    pub quit_on_first: bool,
    /// True when a matching line counts at least one match, as the summary printers count.
    pub counts_empty_end: bool,
    /// True when blocks on neighbouring lines are one record, for a printer that prints them
    /// as one.
    pub joins_blocks: bool,
    /// What the chunk search needs beyond the engine, unset for a worker's own loops.
    pub split_env: Option<SplitEnv<'a>>,
    /// The start of the window being searched and the end of what `rg` has read for it.
    pub read_range: (usize, usize),
}

impl<'a, E: EngineOps + Sync, P: PrinterSink, O: OutputSink, const C: bool> Core<'a, E, P, O, C> {
    /// A fresh state for one file.
    pub fn new(
        plan: &'a Plan,
        engine: &'a E,
        scratch: &'a mut SearchScratch,
        io: Out<'a>,
        outputs: (&'a mut P, &'a mut O),
    ) -> Self {
        let (printer, sink) = outputs;
        assert!(io.spans.is_empty() && io.records.is_empty());
        let state = State::new();
        let spans_needed = plan.need_captures() || printer.needs_match_spans();
        let counts_empty_end = printer.counts_empty_match_at_end();
        let joins_blocks = printer.joins_adjacent_blocks();
        let quit_on_first = plan.quit_on_first()
            || (printer.quit_after_first_match()
                && !plan.invert()
                && !plan.stop_on_nonmatch()
                && plan.max_count() != Some(0));
        Self {
            plan,
            mode: plan.mode,
            engine,
            scratch,
            printer,
            sink,
            io,
            st: state,
            stats: FileStats::started(),
            spans_needed,
            quit_on_first,
            counts_empty_end,
            joins_blocks,
            split_env: None,
            read_range: (0, 0),
        }
    }

    /// Reads and searches the whole input.
    pub fn run(&mut self, feed: &mut Feed<'_, '_>) -> Result<(), SearchError> {
        if self.try_split(feed)? {
            return Ok(());
        }
        feed.watch_nul(self.st.binary_mode != BinaryMode::Text);
        loop {
            if self.st.stop {
                return Ok(());
            }
            match feed.window(self.plan.line_term) {
                Window::Done => return Ok(()),
                Window::Ready(start, end, sniff_end) => {
                    self.window(feed.buf, (start, end), sniff_end)?;
                    let dropped =
                        self.st.binary_mode == BinaryMode::Quit && self.st.binary_offset.is_some();
                    if dropped {
                        return Ok(());
                    }
                    feed.consumed = end;
                }
                Window::NeedMore => {
                    if self.quits_on_pending_nul(feed) {
                        return Ok(());
                    }
                    self.refill(feed)?;
                }
            }
        }
    }

    /// Offers a large file to the chunk search. The first read is the one the loop would make
    /// first, so nothing changes when the file is declined.
    fn try_split(&mut self, feed: &mut Feed<'_, '_>) -> Result<bool, SearchError> {
        let Some(env) = self.split_env.filter(|_| self.plan.splits_files()) else {
            return Ok(false);
        };
        if !feed.is_file() {
            return Ok(false);
        }
        feed.read_more()?;
        if self.search_split(feed, env)? {
            return Ok(true);
        }
        feed.decline_split();
        Ok(false)
    }

    /// Under `Quit`, ends the search when the part of a line read so far holds a NUL. `rg`
    /// looks for NUL in every read, so a file of binary data without a line terminator stops
    /// at its first read, where waiting for the line to end would read all of the file.
    fn quits_on_pending_nul(&mut self, feed: &Feed<'_, '_>) -> bool {
        if self.st.binary_mode != BinaryMode::Quit
            || feed.filled == feed.consumed
            || feed.first_fill_pending()
        {
            return false;
        }
        // Lines of text are sniffed whole when their window is cut, so look only where a line
        // goes on past the first few KiB.
        let pending = &feed.buf[feed.consumed..feed.filled];
        let head = &pending[..pending.len().min(LINE_HEAD_BYTES)];
        if memchr::memchr(self.plan.line_term, head).is_some() {
            return false;
        }
        let Some(found) = self.find_nul(feed.buf, feed.consumed, feed.filled) else {
            // The next look starts after these bytes.
            self.st.clean = (buffer_index(feed.consumed), buffer_index(feed.filled));
            return false;
        };
        self.st.binary_offset.set(self.st.abs_base + found as u64);
        self.st.stop = true;
        true
    }

    fn refill(&mut self, feed: &mut Feed<'_, '_>) -> Result<(), SearchError> {
        if feed.prefetching() {
            self.before_compaction(feed.buf, feed.consumed);
            feed.refill_prefetched()?;
            self.st.abs_base = feed.abs_base;
            self.st.count_pos = buffer_index(feed.consumed);
            let (from, to) = feed.known_clean();
            self.st.clean = (buffer_index(from), buffer_index(to));
            return Ok(());
        }
        if feed.wants_compaction() {
            self.before_compaction(feed.buf, feed.consumed);
            let shift = feed.compact();
            self.st.abs_base += shift as u64;
            self.st.count_pos = 0;
            self.st.clean = (0, 0);
        }
        feed.read_more()
    }

    /// Sniffs one 64 KiB window for NUL, then searches it in 32 KiB sub-windows.
    fn window(
        &mut self,
        buf: &mut [u8],
        lines: (usize, usize),
        sniff_end: usize,
    ) -> Result<(), SearchError> {
        let (start, end) = lines;
        assert!(start < end && end <= sniff_end && sniff_end <= buf.len());
        self.st.window_end_abs = self.st.abs_base + self.read_end(buf, start, end) as u64;
        self.st.window_start_abs = self.st.abs_base + start as u64;
        self.read_range = (start, sniff_end);
        if self.sniff(buf, start, sniff_end) {
            return Ok(());
        }
        let mut sub_start = start;
        while sub_start < end && !self.st.stop {
            let sub_end = self.subwindow_end(buf, sub_start, end);
            self.search_subwindow(buf, sub_start, sub_end)?;
            sub_start = sub_end;
        }
        self.end_window_at_limit();
        self.flush_batch(buf)
    }

    /// End of the sub-window that starts at `start`, snapped to a line terminator.
    pub fn subwindow_end(&self, buf: &[u8], start: usize, end: usize) -> usize {
        let candidate = start + SCAN_SUBWINDOW_BYTES;
        if candidate >= end {
            return end;
        }
        let term = self.plan.line_term;
        match memchr::memrchr(term, &buf[start..candidate]) {
            Some(index) => start + index + 1,
            None => line_end_after(buf, candidate, end, term),
        }
    }

    /// Where the buffer `rg` searches ends: at the last line terminator of the window, since a
    /// partial last line waits for the next read, unless it is the only line.
    fn read_end(&self, buf: &[u8], start: usize, end: usize) -> usize {
        let term = self.plan.line_term;
        if buf[end - 1] == term {
            return end;
        }
        memchr::memrchr(term, &buf[start..end]).map_or(end, |index| start + index + 1)
    }

    /// Looks for NUL in the window. Returns true when the search must stop.
    fn sniff(&mut self, buf: &mut [u8], start: usize, end: usize) -> bool {
        if self.st.binary_mode == BinaryMode::Text {
            return false;
        }
        let Some(found) = self.find_nul(buf, start, end) else {
            return false;
        };
        let offset = self.st.abs_base + found as u64;
        if self.st.binary_mode == BinaryMode::Quit {
            self.st.binary_offset.set(offset);
            self.st.stop = true;
            return true;
        }
        self.convert_window(buf, start, end, offset);
        false
    }

    /// The index of the first NUL in `buf[start..end]`. A helper thread already looked at the
    /// chunk it read, so the part of the range inside `self.st.clean` is not scanned again.
    fn find_nul(&self, buf: &[u8], start: usize, end: usize) -> Option<usize> {
        let (clean_from, clean_to) = self.st.clean_range();
        assert!(start <= end && end <= buf.len() && clean_from <= clean_to);
        let mut at = start;
        if at < clean_from {
            let stop = end.min(clean_from);
            if let Some(index) = memchr(0, &buf[at..stop]) {
                return Some(at + index);
            }
            at = stop;
        }
        if at >= clean_from && at < clean_to {
            at = end.min(clean_to);
        }
        let index = memchr(0, &buf[at..end])?;
        Some(at + index)
    }

    /// Under `Convert`, tells the printer, drops fast paths, and turns NUL into terminators.
    #[cold]
    #[inline(never)]
    fn convert_window(&mut self, buf: &mut [u8], start: usize, end: usize, offset: u64) {
        if self.st.binary_offset.is_none() {
            self.st.binary_offset.set(offset);
            self.printer.on_binary_detected(FileOffset(offset));
        }
        self.mode = Mode::General;
        let term = self.plan.line_term;
        for byte in &mut buf[start..end] {
            if *byte == 0 {
                *byte = term;
            }
        }
    }

    /// Searches `[start, end)`, a run of whole lines, with the loop the mode asks for.
    pub fn search_subwindow(
        &mut self,
        buf: &[u8],
        start: usize,
        end: usize,
    ) -> Result<(), SearchError> {
        if start == end {
            return Ok(());
        }
        match self.mode {
            Mode::General => return self.search_lines(buf, start, end),
            Mode::InvertBulk => return self.search_invert_bulk(buf, start, end),
            Mode::Exists => self.search_exists(buf, start, end),
            Mode::CountMatches => self.search_count_matches(buf, start, end),
            Mode::CountLines => self.search_count_lines(buf, start, end),
        }
        Ok(())
    }

    /// Length of the terminator that ends the sub-window `[start, end)`.
    pub fn trailing_terminator(&self, buf: &[u8], start: usize, end: usize) -> usize {
        terminator_len(buf, start, end, self.plan.line_term, self.plan.crlf())
    }

    /// Finishes the file: tells the printer, releases the sink, and returns the counters.
    /// A read failure still releases the sink, so a held stdout lock does not leak.
    pub fn complete(
        &mut self,
        result: Result<(), SearchError>,
        searched: u64,
        started: std::time::Instant,
    ) -> Result<FileStats, SearchError> {
        if let Err(error) = result {
            if !error.is_broken_pipe() {
                self.sink.finish_file(self.io.output).ok();
            }
            return Err(error);
        }
        self.stats.bytes_searched = searched;
        // The printers count what they write, without colour escapes, as `rg` does. Only the
        // bulk copy bypasses them.
        if self.mode == Mode::InvertBulk {
            self.stats.bytes_printed = self.bytes_printed();
        }
        self.stats.elapsed_nanos = neog_common::nanos_of(started.elapsed());
        let binary = self.st.binary_offset.get().map(FileOffset);
        self.printer
            .end_file(binary, &self.stats, &mut *self.io.output);
        self.sink
            .finish_file(self.io.output)
            .map_err(SearchError::from_write)?;
        Ok(self.stats)
    }

    /// Output bytes produced so far, flushed or not.
    pub fn bytes_printed(&self) -> u64 {
        self.st.flushed_bytes + self.io.output.len() as u64
    }

    /// Flushes the output buffer to the sink when it is three quarters of its initial capacity.
    pub fn maybe_flush(&mut self) -> Result<(), SearchError> {
        if self.io.output.len() < self.io.flush_bytes {
            return Ok(());
        }
        self.st.flushed_bytes += self.io.output.len() as u64;
        self.sink
            .flush_chunk(self.io.output)
            .map_err(SearchError::from_write)
    }
}
