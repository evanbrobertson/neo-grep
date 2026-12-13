//! The eligibility-gated fast paths. Each runs only when `Plan` proved that no match can
//! span or end a line, so it never counts lines and never scans backward for a line start.

use neog_common::{OutputSink, PrinterSink};
use neog_regex::EngineOps;

use crate::core::Core;
use crate::error::SearchError;
use crate::lines::{count_terminators, line_end_after, line_start_before};

impl<E: EngineOps + Sync, P: PrinterSink, O: OutputSink, const C: bool> Core<'_, E, P, O, C> {
    /// The window's haystack: the sub-window without its final line terminator.
    fn stripped<'b>(&mut self, buf: &'b [u8], start: usize, end: usize) -> &'b [u8] {
        let hay = &buf[start..end - self.trailing_terminator(buf, start, end)];
        self.engine.begin_window(hay, self.scratch);
        hay
    }

    /// `-l`, `-q`, `--files-without-match`: one search per sub-window, then stop.
    pub fn search_exists(&mut self, buf: &[u8], start: usize, end: usize) {
        let hay = self.stripped(buf, start, end);
        if self.engine.find_line_hit(hay, 0, self.scratch).is_some() {
            self.stats.record_matched_line(1);
            self.stop_at(end);
        }
    }

    /// `--count-matches`: a tight loop over `find_next_match`. Matches are never empty here.
    pub fn search_count_matches(&mut self, buf: &[u8], start: usize, end: usize) {
        let hay = self.stripped(buf, start, end);
        let mut at = 0;
        let mut count = 0_u64;
        while let Some(found) = self.engine.find_next_match(hay, at, self.scratch) {
            assert!(found.end > at, "a non-empty pattern always advances");
            count += 1;
            at = found.end;
        }
        if count > 0 {
            self.stats.matches += count;
            self.stats.searches_with_match = 1;
        }
    }

    /// `-c`: count a line once, then jump to the start of the next line. Only the line of a
    /// match matters, so the engine need not find where the match starts.
    pub fn search_count_lines(&mut self, buf: &[u8], start: usize, end: usize) {
        let hay = self.stripped(buf, start, end);
        let term = self.plan.line_term;
        let mut at = 0;
        while let Some(found) = self.engine.find_line_hit(hay, at, self.scratch) {
            self.stats.record_matched_line(1);
            if self
                .plan
                .max_count()
                .is_some_and(|limit| self.stats.matched_lines >= limit)
            {
                self.stop_at(line_end_after(buf, start + found.end, end, term));
                return;
            }
            let next = line_end_after(buf, start + found.end, end, term);
            if next >= end {
                break;
            }
            at = next - start;
        }
    }

    /// `-v` with undecorated output: copy every run of non-matching lines in one piece.
    pub fn search_invert_bulk(
        &mut self,
        buf: &[u8],
        start: usize,
        end: usize,
    ) -> Result<(), SearchError> {
        let hay = self.stripped(buf, start, end);
        let term = self.plan.line_term;
        let mut cursor = start;
        while cursor < end {
            let Some(found) = self
                .engine
                .find_next_match(hay, cursor - start, self.scratch)
            else {
                break;
            };
            let line_start = line_start_before(buf, cursor, start + found.start, term);
            let line_end = line_end_after(buf, start + found.end, end, term);
            self.copy_lines(buf, cursor, line_start)?;
            cursor = line_end;
        }
        self.copy_lines(buf, cursor.min(end), end)
    }

    /// Copies the whole lines `[from, to)` to the output and counts them. A last line that
    /// lacks its terminator gets one.
    fn copy_lines(&mut self, buf: &[u8], from: usize, to: usize) -> Result<(), SearchError> {
        if from >= to {
            return Ok(());
        }
        let term = self.plan.line_term;
        let run = &buf[from..to];
        let unterminated = run[run.len() - 1] != term;
        let lines = count_terminators(run, term) + u64::from(unterminated);
        self.io.output.extend_from_slice(run);
        if unterminated {
            if self.plan.crlf() {
                self.io.output.push(b'\r');
            }
            self.io.output.push(term);
        }
        self.stats.matched_lines += lines;
        self.stats.searches_with_match = 1;
        self.maybe_flush()
    }
}
