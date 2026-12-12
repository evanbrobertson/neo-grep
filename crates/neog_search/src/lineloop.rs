//! The general line loop: find a match, locate its line, and handle the lines between.

use neog_common::{OutputSink, PrinterSink};
use neog_regex::{EngineOps, MatchRange};

use crate::core::Core;
use crate::error::SearchError;
use crate::lines::{line_end_after, line_start_before};

impl<E: EngineOps + Sync, P: PrinterSink, O: OutputSink, const C: bool> Core<'_, E, P, O, C> {
    /// Searches the whole lines in `[start, end)`.
    ///
    /// The haystack drops the final line terminator, so `$` and `(?m:^$)` cannot match in
    /// the empty space after the last line. Output still uses the full lines.
    pub fn search_lines(
        &mut self,
        buf: &[u8],
        start: usize,
        end: usize,
    ) -> Result<(), SearchError> {
        assert!(start < end && end <= buf.len());
        let hay_end = end - self.trailing_terminator(buf, start, end);
        let hay = &buf[start..hay_end];
        self.engine.begin_window(hay, self.scratch);
        let term = self.plan.line_term;
        let mut cursor = start;
        while cursor < end {
            if self.st.stop {
                return Ok(());
            }
            if self.st.limit_hit {
                return self.trail(buf, cursor, end);
            }
            let found = if self.spans_needed {
                self.engine
                    .find_next_match(hay, cursor - start, self.scratch)
            } else {
                self.engine.find_line_hit(hay, cursor - start, self.scratch)
            };
            let Some(found) = found else {
                break;
            };
            let hit = MatchRange::new(found.start + start, found.end + start);
            let line_start = line_start_before(buf, cursor, hit.start, term);
            let line_end = line_end_after(buf, hit.end, end, term);
            let reached = self.walk_gap(buf, cursor, line_start)?;
            if reached < line_start || self.st.limit_hit || self.st.stop {
                cursor = reached;
                continue;
            }
            self.hit_line(buf, (line_start, line_end), hit)?;
            cursor = line_end;
        }
        self.finish_range(buf, cursor, end)
    }

    /// Handles the lines after the last match of a range.
    pub fn finish_range(
        &mut self,
        buf: &[u8],
        cursor: usize,
        end: usize,
    ) -> Result<(), SearchError> {
        if self.st.stop || cursor >= end {
            return Ok(());
        }
        if self.st.limit_hit {
            return self.trail(buf, cursor, end);
        }
        let reached = self.walk_gap(buf, cursor, end)?;
        if self.st.limit_hit && !self.st.stop && reached < end {
            return self.trail(buf, reached, end);
        }
        Ok(())
    }

    /// Handles a line that contains a match: it is output normally, and under `-v` it is
    /// the context.
    fn hit_line(
        &mut self,
        buf: &[u8],
        line: (usize, usize),
        hit: MatchRange,
    ) -> Result<(), SearchError> {
        let (start, end) = line;
        assert!(start < end);
        if self.plan.invert() {
            self.nonsunk_line(buf, start, end)
        } else {
            self.emit_sunk(buf, line, Some(hit))
        }
    }

    /// Handles whole lines in `[from, to)` that hold no match. Returns how far it got.
    pub fn walk_gap(&mut self, buf: &[u8], from: usize, to: usize) -> Result<usize, SearchError> {
        if from >= to {
            return Ok(to);
        }
        if self.plan.invert() {
            return self.sunk_gap(buf, from, to);
        }
        let plan = self.plan;
        let watch_stop = plan.stop_on_nonmatch() && self.st.has_matched();
        if self.st.after_left == 0 && !plan.passthru() && !watch_stop {
            return Ok(to);
        }
        let mut position = from;
        while position < to && !self.st.stop {
            let end = line_end_after(buf, position, to, plan.line_term);
            if self.st.after_left > 0 || plan.passthru() {
                self.emit_context(buf, position, end)?;
                self.st.after_left = self.st.after_left.saturating_sub(1);
            }
            position = end;
            if watch_stop {
                self.stop_at(end);
            } else if self.st.after_left == 0 && !plan.passthru() {
                break;
            }
        }
        Ok(to)
    }

    /// Under `-v`, every line without a match is output. Returns how far it got.
    fn sunk_gap(&mut self, buf: &[u8], from: usize, to: usize) -> Result<usize, SearchError> {
        let term = self.plan.line_term;
        let mut position = from;
        while position < to {
            if self.st.stop || self.st.limit_hit {
                return Ok(position);
            }
            let end = line_end_after(buf, position, to, term);
            self.emit_sunk(buf, (position, end), None)?;
            position = end;
        }
        Ok(to)
    }
}
