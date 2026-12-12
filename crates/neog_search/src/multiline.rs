//! `-U`: the whole file is one haystack, and a match can cover several lines.
//!
//! A match is widened to whole lines. The lines of one region become a single batch record,
//! with the spans of every match in it relative to the start of the region.

use memchr::memchr;
use neog_common::limits::BINARY_SNIFF_WINDOW_BYTES;
use neog_common::{BinaryMode, FileOffset, OutputSink, PrinterSink};
use neog_regex::{EngineOps, MatchRange};

use crate::core::{Core, buffer_index};
use crate::error::SearchError;
use crate::feed::Feed;
use crate::lines::{count_terminators, line_end_after, line_start_before};

impl<E: EngineOps + Sync, P: PrinterSink, O: OutputSink, const C: bool> Core<'_, E, P, O, C> {
    /// Reads the whole input and searches it as one buffer.
    pub fn run_multiline(&mut self, feed: &mut Feed<'_, '_>) -> Result<(), SearchError> {
        feed.read_all()?;
        let len = feed.filled;
        feed.consumed = len;
        if len == 0 {
            return Ok(());
        }
        let buf = &feed.buf[..len];
        self.st.window_end_abs = self.st.abs_base + len as u64;
        if self.sniff_first_window(buf) {
            return Ok(());
        }
        self.search_regions(buf)?;
        self.flush_batch(buf)
    }

    /// Looks for NUL in the first 64 KiB, like `rg` does for a slice search. Nothing is
    /// converted, since the buffer is searched as it is.
    fn sniff_first_window(&mut self, buf: &[u8]) -> bool {
        let mode = self.st.binary_mode;
        if mode == BinaryMode::Text {
            return false;
        }
        let window = &buf[..buf.len().min(BINARY_SNIFF_WINDOW_BYTES)];
        let Some(index) = memchr(0, window) else {
            return false;
        };
        self.note_binary(index as u64)
    }

    /// Records the first NUL at `index` bytes in. Returns true when the search must stop.
    #[cold]
    #[inline(never)]
    fn note_binary(&mut self, index: u64) -> bool {
        if self.st.binary_offset.is_none() {
            let offset = self.st.abs_base + index;
            self.st.binary_offset.set(offset);
            if self.st.binary_mode == BinaryMode::Convert {
                self.printer.on_binary_detected(FileOffset(offset));
            }
        }
        if self.st.binary_mode == BinaryMode::Quit {
            self.st.stop = true;
        }
        self.st.stop
    }

    /// One past the last line a match touches: the match end when it ends a line, else the
    /// end of the line it ends on.
    fn region_end(&self, buf: &[u8], found: MatchRange) -> usize {
        let term = self.plan.line_term;
        if found.end > found.start && buf[found.end - 1] == term {
            found.end
        } else {
            line_end_after(buf, found.end, buf.len(), term)
        }
    }

    /// How many matches the search may still count before `-m` is reached. `rg` counts every
    /// match, so a region with two of them uses two.
    fn matches_left(&self) -> u64 {
        match self.plan.max_count() {
            Some(limit) => limit.saturating_sub(self.st.sunk_total),
            None => u64::MAX,
        }
    }

    /// Joins later matches that start on the last line of the region into it. For a printer
    /// that prints neighbouring blocks as one, a match that starts on the line right after
    /// the region joins too, while `-m` leaves room. Returns the new region end, how many
    /// matches the region holds, and the first match that starts after it, which the caller
    /// reuses.
    fn extend_region(
        &mut self,
        buf: &[u8],
        found: MatchRange,
        end: usize,
    ) -> (usize, u64, Option<MatchRange>) {
        let (mut end, mut last, mut counted) = (end, found, 1_u64);
        let room = self.matches_left();
        loop {
            let at = if last.is_empty() {
                last.end + 1
            } else {
                last.end
            };
            let next = if at <= buf.len() {
                self.engine.find_next_match(buf, at, self.scratch)
            } else {
                None
            };
            let Some(next) = next else {
                return (end, counted, None);
            };
            let same = next.start < end;
            let adjacent = !same
                && self.joins_blocks
                && self.plan.spans_lines()
                && counted < room
                && line_start_before(buf, end, next.start, self.plan.line_term) == end;
            if !same && !adjacent {
                return (end, counted, Some(next));
            }
            counted += 1;
            end = end.max(self.region_end(buf, next));
            last = next;
        }
    }

    /// Finds each match, widens it to lines, and handles the lines between matches.
    fn search_regions(&mut self, buf: &[u8]) -> Result<(), SearchError> {
        let len = buf.len();
        self.engine.begin_window(buf, self.scratch);
        let term = self.plan.line_term;
        let mut cursor = 0;
        let mut carried: Option<MatchRange> = None;
        while cursor < len {
            if self.st.stop {
                return Ok(());
            }
            if self.st.limit_hit {
                return self.trail(buf, cursor, len);
            }
            let next = match carried.take() {
                Some(found) => Some(found),
                None => self.engine.find_next_match(buf, cursor, self.scratch),
            };
            let Some(found) = next else {
                break;
            };
            if found.is_empty() && found.start == len && buf[len - 1] == term {
                // `rg` never reports this match, but it shows the lines before it first.
                self.finish_range(buf, cursor, len)?;
                if self.plan.before() > 0 && !self.st.stop && !self.st.limit_hit {
                    self.before_context(buf, len)?;
                }
                return Ok(());
            }
            let line_start = line_start_before(buf, cursor, found.start, term);
            let first_end = self.region_end(buf, found);
            let (line_end, counted, after) = self.extend_region(buf, found, first_end);
            let reached = self.walk_gap(buf, cursor, line_start)?;
            carried = after;
            if reached < line_start || self.st.limit_hit || self.st.stop {
                cursor = reached;
                continue;
            }
            self.hit_region(buf, (line_start, line_end), (found, counted))?;
            cursor = line_end;
        }
        self.finish_range(buf, cursor, len)
    }

    /// Handles the lines of one multi-line match.
    fn hit_region(
        &mut self,
        buf: &[u8],
        region: (usize, usize),
        first: (MatchRange, u64),
    ) -> Result<(), SearchError> {
        let (start, end) = region;
        if self.region_stops_on_binary(buf, start, end) {
            return Ok(());
        }
        if self.plan.invert() {
            let mut position = start;
            while position < end && !self.st.stop {
                let next = line_end_after(buf, position, end, self.plan.line_term);
                self.nonsunk_line(buf, position, next)?;
                position = next;
            }
            return Ok(());
        }
        self.emit_region(buf, region, first)
    }

    /// A match that contains NUL past the first window: `Quit` stops, `Convert` notes it.
    fn region_stops_on_binary(&mut self, buf: &[u8], start: usize, end: usize) -> bool {
        if self.st.binary_mode == BinaryMode::Text || self.st.binary_offset.is_some() {
            return self.st.stop;
        }
        match memchr(0, &buf[start..end]) {
            Some(index) => self.note_binary((start + index) as u64),
            None => false,
        }
    }

    /// Writes the region as one sunk record, with the context before it. Under `-m`, each
    /// match in it counts, not just the region.
    fn emit_region(
        &mut self,
        buf: &[u8],
        region: (usize, usize),
        first: (MatchRange, u64),
    ) -> Result<(), SearchError> {
        let (start, end) = region;
        let (found, counted) = first;
        self.before_context(buf, start)?;
        if self.st.stop || self.suppress_after_binary(buf, region, Some(found)) {
            return Ok(());
        }
        let line = self.line_at(buf, start, end);
        let matches = self.emit_block(buf, line, Some(found))?;
        let lines = count_terminators(&buf[start..end], self.plan.line_term)
            + u64::from(buf[end - 1] != self.plan.line_term);
        assert!(lines > 0, "a region holds a line");
        if self.plan.spans_lines() {
            self.st.sunk_total += counted.saturating_sub(1);
            self.stats.record_spanning_block(lines, matches);
        } else {
            self.stats.record_matched_line(matches);
            self.stats.matched_lines += lines - 1;
        }
        self.st.line_no += lines;
        self.st.count_pos = buffer_index(end);
        self.finish_sunk(end);
        Ok(())
    }
}
