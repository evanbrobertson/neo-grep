//! Emitting sunk lines and context: before-context, after-context, `-m`, and the ring.
//!
//! A sunk line is one the printer shows as a match: a matching line, or a non-matching
//! line under `-v`. Context lines are the lines around them.

use neog_common::{BinaryMode, OutputSink, PrinterSink};
use neog_regex::{EngineOps, MatchRange};

use crate::core::Core;
use crate::emit::{Line, Role};
use crate::error::SearchError;
use crate::lines::{count_terminators, line_end_after, preceding_lines};

impl<E: EngineOps + Sync, P: PrinterSink, O: OutputSink, const C: bool> Core<'_, E, P, O, C> {
    /// Outputs a sunk line `[start, end)`, with the context before it, and updates `-m`.
    /// `first` is the first match in the line, `None` under `-v`.
    pub fn emit_sunk(
        &mut self,
        buf: &[u8],
        line: (usize, usize),
        first: Option<MatchRange>,
    ) -> Result<(), SearchError> {
        let (start, end) = line;
        assert!(start < end && end <= buf.len());
        self.before_context(buf, start)?;
        if self.st.stop || self.suppress_after_binary(buf, line, first) {
            return Ok(());
        }
        let located = self.line_at(buf, start, end);
        let spans = if self.plan.emit_lines() {
            self.emit_match_line(buf, located, first)?
        } else {
            self.count_spans(buf, located, first)
        };
        self.stats.record_matched_line(spans);
        self.line_done(end);
        self.finish_sunk(end);
        Ok(())
    }

    /// At the end of a window, ends a search that hit the `-m` limit and owes no more context.
    /// `rg` checks this once per buffer, which is why a `-v` search that hit the limit has
    /// read to the end of that buffer.
    pub fn end_window_at_limit(&mut self) {
        if !self.st.limit_hit || self.st.stop || self.plan.passthru() {
            return;
        }
        if self.st.trail_left == 0 {
            self.st.stop = true;
            self.st.stopped_at.set(self.st.limit_end_abs);
        } else {
            // The context goes on in the next buffer, which `rg` starts from the end of this.
            self.st.limit_end_abs = self.st.limit_end_abs.max(self.st.window_end_abs);
        }
    }

    /// Marks the sunk line that ends at `end` as shown and updates `-A` and `-m`.
    pub fn finish_sunk(&mut self, end: usize) {
        self.st.visited_abs = self.st.abs_base + end as u64;
        self.st.pos_abs = self.st.visited_abs;
        self.st.has_sunk = true;
        self.st.sunk_total += 1;
        self.after_sunk(end);
    }

    /// A line that holds a match while `-v` is on: context at best, never output as a match.
    pub fn nonsunk_line(
        &mut self,
        buf: &[u8],
        start: usize,
        end: usize,
    ) -> Result<(), SearchError> {
        let plan = self.plan;
        if self.st.after_left > 0 || plan.passthru() {
            self.emit_context(buf, start, end)?;
            self.st.after_left = self.st.after_left.saturating_sub(1);
        }
        if plan.stop_on_nonmatch() && self.st.has_matched() {
            self.stop_at(end);
        }
        Ok(())
    }

    /// Ends the search. `end` is where the last examined line ends, which is what `rg`
    /// reports as the bytes searched.
    pub fn stop_at(&mut self, end: usize) {
        self.st.stop = true;
        self.st.stopped_at.set(self.st.abs_base + end as u64);
    }

    /// Updates the after-context and `-m` state once a sunk line ending at `end` is written.
    fn after_sunk(&mut self, end: usize) {
        let plan = self.plan;
        if self.quit_on_first {
            self.stop_at(end);
        }
        if self.st.limit_hit {
            return;
        }
        self.st.after_left = plan.after_count();
        if plan
            .max_count()
            .is_some_and(|limit| self.st.sunk_total >= limit)
        {
            self.st.limit_hit = true;
            // A `-v` or block search skips to the end of the buffer once the limit is hit.
            self.st.limit_end_abs = if plan.skips_buffer() {
                self.st.window_end_abs
            } else {
                self.st.abs_base + end as u64
            };
            self.st.trail_left = plan.after_count();
            if plan.after() == 0 && !plan.passthru() && !plan.skips_buffer() {
                self.stop_at(end);
            }
        }
    }

    /// Under `--binary`, a printer that wants to stop sees its first match counted and then
    /// the search ends. `rg` has read up to the end of that line by then.
    pub fn suppress_after_binary(
        &mut self,
        buf: &[u8],
        line: (usize, usize),
        first: Option<MatchRange>,
    ) -> bool {
        if self.st.binary_mode != BinaryMode::Convert
            || self.st.binary_offset.is_none()
            || !self.printer.stop_after_binary_match()
        {
            return false;
        }
        let (start, end) = line;
        let counted = if self.spans_needed {
            let counted = Line {
                start,
                end,
                abs: 0,
                number: None,
            };
            self.count_spans(buf, counted, first)
        } else {
            1
        };
        self.stats.record_matched_line(counted);
        let read_to = self.read_to_after(buf, end);
        self.stop_at(read_to);
        true
    }

    /// How far `rg` has read when the search stops at the line that ends at `end`. Under `-v`
    /// it takes the run of lines that do not match as one step, so it has read to the end of
    /// the next line that matches, or to the end of its buffer when none does.
    fn read_to_after(&mut self, buf: &[u8], end: usize) -> usize {
        let plan = self.plan;
        // A pattern with `\A` or `\z` takes `rg`'s slow loop, which goes on line by line.
        if !plan.invert() || plan.text_anchors() || plan.passthru() || plan.searches_regions() {
            return end;
        }
        // `rg` searches the lines of its buffer, which ends at the last terminator it read,
        // and that can be a NUL it turned into one.
        let (from, read_end) = self.read_range;
        let buffer_end = memchr::memrchr(plan.line_term, &buf[from..read_end])
            .map_or(end, |last| (from + last + 1).max(end));
        let rest = &buf[end..buffer_end];
        self.engine.begin_window(rest, self.scratch);
        match self.engine.find_line_hit(rest, 0, self.scratch) {
            Some(hit) => line_end_after(buf, end + hit.start, buffer_end, plan.line_term),
            None => buffer_end,
        }
    }

    /// Under `--binary`, a printer that wants to stop refuses its first context line once NUL
    /// was seen, and the search ends without that line or its match counted.
    fn refuses_context_after_binary(&mut self) -> bool {
        if self.st.binary_mode != BinaryMode::Convert
            || self.st.binary_offset.is_none()
            || !self.printer.stop_after_binary_match()
        {
            return false;
        }
        self.st.stop = true;
        self.st
            .stopped_at
            .set(self.st.pos_abs.max(self.st.window_start_abs));
        true
    }

    /// Outputs a context line `[start, end)`. Under `-v` it carries its matches.
    pub fn emit_context(
        &mut self,
        buf: &[u8],
        start: usize,
        end: usize,
    ) -> Result<(), SearchError> {
        assert!(start < end && end <= buf.len());
        if self.refuses_context_after_binary() {
            return Ok(());
        }
        let first = if self.plan.invert() {
            self.first_match(buf, start, end)
        } else {
            None
        };
        let located = self.line_at(buf, start, end);
        self.emit_batched(buf, located, Role::CONTEXT, first)?;
        self.line_done(end);
        self.st.visited_abs = self.st.abs_base + end as u64;
        self.st.has_sunk = true;
        Ok(())
    }

    /// The first match in the line `[start, end)`, relative to the buffer.
    pub fn first_match(&mut self, buf: &[u8], start: usize, end: usize) -> Option<MatchRange> {
        let content = &buf[start..end];
        self.engine.begin_window(content, self.scratch);
        let found = self.engine.find_next_match(content, 0, self.scratch)?;
        Some(MatchRange::new(found.start + start, found.end + start))
    }

    /// Writes the lines after the `-m` limit: up to `-A` of them, or all under `--passthru`.
    ///
    /// `rg` counts the bytes searched up to the last line it sank as a match. A `-v` or block
    /// search skips to the end of the buffer first, so that is where it counts from.
    pub fn trail(&mut self, buf: &[u8], from: usize, to: usize) -> Result<(), SearchError> {
        let plan = self.plan;
        let skips = plan.skips_buffer();
        if skips {
            self.st.limit_end_abs = self.st.window_end_abs;
        }
        let skipped_to = if skips && plan.invert() && !plan.passthru() {
            self.first_unsunk_end(buf, from, to)
        } else {
            None
        };
        let mut position = from;
        while position < to && !self.st.stop && (plan.passthru() || self.st.trail_left > 0) {
            if self.st.abs_base + position as u64 >= self.st.window_end_abs {
                // A partial last line is a buffer of its own for `rg`, and under `-v` it skips
                // to the end of that one too.
                let reached = if plan.invert() {
                    self.st.abs_base + to as u64
                } else {
                    self.st.window_end_abs
                };
                self.st.limit_end_abs = self.st.limit_end_abs.max(reached);
            }
            let end = line_end_after(buf, position, to, plan.line_term);
            let tail = end - self.trailing_terminator(buf, position, end);
            let hit = self.first_match(buf, position, tail);
            if hit.is_some() != plan.invert() && !plan.passthru() && !plan.slow_invert() {
                self.emit_sunk(buf, (position, end), hit)?;
                // Under `-v`, `rg` goes back to the end of the buffer after the `-A` lines
                // that come before the first line it skipped. Only the later ones stay counted.
                if skipped_to.is_none_or(|skipped| end > skipped) {
                    self.st.limit_end_abs = self.st.abs_base + end as u64;
                }
            } else {
                self.emit_context(buf, position, end)?;
                if plan.slow_invert() {
                    self.st.limit_end_abs = self.st.abs_base + end as u64;
                }
            }
            position = end;
            if !plan.passthru() {
                self.st.trail_left = self.st.trail_left.saturating_sub(1);
            }
        }
        if plan.passthru() || self.st.stop || self.st.trail_left > 0 {
            return Ok(());
        }
        if let Some(skipped) = skipped_to.filter(|&skipped| position < skipped) {
            self.invert_tail(buf, (position, skipped))?;
        }
        if !self.st.stop {
            self.st.stop = true;
            self.st.stopped_at.set(self.st.limit_end_abs);
        }
        Ok(())
    }

    /// Under `-v`, the end of the first line in `[from, to)` that matches, where `rg` has
    /// already skipped to when the limit is hit. `None` when there is none, or when it ends
    /// the buffer, since then `rg` has nothing left to skip. `rg` finds it by searching the
    /// buffer, not each line.
    fn first_unsunk_end(&mut self, buf: &[u8], from: usize, to: usize) -> Option<usize> {
        let buffer_end = self.st.window_end_abs.saturating_sub(self.st.abs_base);
        let to = to.min(usize::try_from(buffer_end).unwrap_or(to));
        if from >= to {
            return None;
        }
        let hay_end = to - self.trailing_terminator(buf, from, to);
        let hay = &buf[from..hay_end];
        self.engine.begin_window(hay, self.scratch);
        let found = self.engine.find_next_match(hay, 0, self.scratch)?;
        let end = line_end_after(buf, from + found.start, to, self.plan.line_term);
        (end < to).then_some(end)
    }

    /// The `-B` lines before the point `rg` skipped to that the `-A` lines did not reach.
    fn invert_tail(&mut self, buf: &[u8], range: (usize, usize)) -> Result<(), SearchError> {
        let (from, target) = range;
        let plan = self.plan;
        assert!(from < target);
        if plan.before() == 0 {
            return Ok(());
        }
        let (first, _) = preceding_lines(buf, from, target, plan.before(), plan.line_term);
        self.break_context(buf, self.st.abs_base + first as u64)?;
        let mut position = first;
        while position < target && !self.st.stop {
            let end = line_end_after(buf, position, target, plan.line_term);
            self.emit_context(buf, position, end)?;
            position = end;
        }
        Ok(())
    }

    /// Writes a separator when a new group starts after a gap.
    fn break_context(&mut self, buf: &[u8], group_start_abs: u64) -> Result<(), SearchError> {
        if !self.plan.has_context() || !self.st.has_sunk || self.st.visited_abs >= group_start_abs {
            return Ok(());
        }
        self.push_separator(buf)
    }

    /// Writes the up to `-B` lines before the sunk line at `start` that were not shown.
    pub fn before_context(&mut self, buf: &[u8], start: usize) -> Result<(), SearchError> {
        let plan = self.plan;
        let line_start_abs = self.st.abs_base + start as u64;
        if plan.before() == 0 {
            return self.break_context(buf, line_start_abs);
        }
        let floor = usize::try_from(self.st.visited_abs.saturating_sub(self.st.abs_base))
            .unwrap_or(usize::MAX)
            .min(start);
        let (first, found) = preceding_lines(buf, floor, start, plan.before(), plan.line_term);
        let ring_from = if found < plan.before() && first == 0 {
            self.ring_lines_needed(plan.before() - found)
        } else {
            None
        };
        let group_start = match ring_from {
            Some(from) => self.st.ring_abs_start + from as u64,
            None => self.st.abs_base + first as u64,
        };
        self.break_context(buf, group_start)?;
        if let Some(from) = ring_from {
            self.emit_ring(from)?;
        }
        let mut position = first;
        while position < start && !self.st.stop {
            let end = line_end_after(buf, position, start, plan.line_term);
            self.emit_context(buf, position, end)?;
            position = end;
        }
        Ok(())
    }

    /// Index in the ring where the last `wanted` unshown lines start, if any are kept.
    fn ring_lines_needed(&self, wanted: u64) -> Option<usize> {
        let ring = &*self.io.ring;
        if ring.is_empty() || self.st.visited_abs >= self.st.abs_base {
            return None;
        }
        let floor = usize::try_from(self.st.visited_abs.saturating_sub(self.st.ring_abs_start))
            .unwrap_or(usize::MAX)
            .min(ring.len());
        let (from, found) = preceding_lines(ring, floor, ring.len(), wanted, self.plan.line_term);
        (found > 0).then_some(from)
    }

    /// Writes ring lines from index `from` to the end of the ring as context.
    #[cold]
    #[inline(never)]
    fn emit_ring(&mut self, from: usize) -> Result<(), SearchError> {
        if self.refuses_context_after_binary() {
            return Ok(());
        }
        let ring = std::mem::take(&mut *self.io.ring);
        // A separator may already wait in the batch. It comes before the ring lines, and an
        // empty range is valid in any chunk.
        if let Err(error) = self.flush_batch(&ring) {
            *self.io.ring = ring;
            return Err(error);
        }
        let term = self.plan.line_term;
        let mut position = from;
        while position < ring.len() {
            let end = line_end_after(&ring, position, ring.len(), term);
            let first = if self.plan.invert() {
                self.first_match(&ring, position, end)
            } else {
                None
            };
            let number =
                C.then(|| self.st.ring_line_no + count_terminators(&ring[..position], term));
            let line = Line {
                start: position,
                end,
                abs: self.st.ring_abs_start + position as u64,
                number,
            };
            let emitted = self.emit_batched(&ring, line, Role::CONTEXT, first);
            if emitted.is_err() {
                *self.io.ring = ring;
                return emitted.map(|_| ());
            }
            position = end;
        }
        let flushed = self.flush_batch(&ring);
        self.st.visited_abs = self.st.abs_base;
        self.st.has_sunk = true;
        *self.io.ring = ring;
        flushed
    }

    /// Before the buffer compacts: settle the line count and keep the last `-B` unshown
    /// lines in the ring, since compaction drops them from the buffer.
    pub fn before_compaction(&mut self, buf: &[u8], consumed: usize) {
        if C {
            self.line_number_at(buf, consumed);
        }
        let plan = self.plan;
        if plan.before() == 0 {
            return;
        }
        let abs_end = self.st.abs_base + consumed as u64;
        let floor = usize::try_from(self.st.visited_abs.saturating_sub(self.st.abs_base))
            .unwrap_or(usize::MAX)
            .min(consumed);
        let (first, found) = preceding_lines(buf, floor, consumed, plan.before(), plan.line_term);
        let keep_old = plan.before() - found;
        let old_start = self.old_ring_tail(keep_old);
        self.io.ring.drain(..old_start);
        self.io.ring.extend_from_slice(&buf[first..consumed]);
        self.st.ring_abs_start = abs_end - self.io.ring.len() as u64;
        if C {
            let lines = count_terminators(self.io.ring, plan.line_term);
            self.st.ring_line_no = self.st.line_no.saturating_sub(lines);
        }
    }

    /// Where, in the old ring, the last `keep` lines not yet shown begin.
    fn old_ring_tail(&self, keep: u64) -> usize {
        let ring = &*self.io.ring;
        let floor = usize::try_from(self.st.visited_abs.saturating_sub(self.st.ring_abs_start))
            .unwrap_or(usize::MAX)
            .min(ring.len());
        let (from, _) = preceding_lines(ring, floor, ring.len(), keep, self.plan.line_term);
        if keep == 0 { ring.len() } else { from }
    }
}
