//! Writing lines to the printer: the fused path, the batch path, and output flushing.

use std::num::NonZeroU64;

use neog_common::limits::{LINE_RECORD_SLAB_CAPACITY, MATCH_SPAN_SLAB_CAPACITY};
use neog_common::{
    ByteOffset, FileOffset, LINE_FLAG_CONTINUATION, LINE_FLAG_FINAL, LINE_FLAG_HAS_CRLF, LineKind,
    LineMatchRecord, LineNumber, MatchBatchView, MatchLineView, MatchSpan, OutputSink, PrinterSink,
};
use neog_regex::{EngineOps, MatchRange};

use crate::core::{Core, buffer_index};
use crate::error::SearchError;
use crate::spans::{SpanIter, to_span};

/// One line of a chunk, with where it sits in the file.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Line {
    /// Index of the first byte in the chunk.
    pub start: usize,
    /// Index one past the terminator in the chunk.
    pub end: usize,
    /// File offset of the first byte.
    pub abs: u64,
    /// One-based line number, or `None` when the printer does not need it.
    pub number: Option<u64>,
}

/// A line being appended to the batch: where its spans start and whether it needed more
/// than one record. It keeps buffer offsets in `u32`, which a buffer never exceeds, so it
/// takes 32 bytes.
#[derive(Debug)]
pub(crate) struct BatchLine {
    start: u32,
    end: u32,
    abs: u64,
    number: Option<NonZeroU64>,
    start_index: u32,
    kind: LineKind,
    flags: u8,
}

const _: () = assert!(size_of::<BatchLine>() <= 32);

/// The line ends in `\r\n` under `--crlf`.
const BATCH_CRLF: u8 = 1;
/// The spans are relative to the start of the line, not the start of the haystack.
const BATCH_BLOCK: u8 = 2;
/// An earlier record of this line was already pushed.
const BATCH_CONTINUED: u8 = 4;

impl BatchLine {
    fn crlf(&self) -> bool {
        self.flags & BATCH_CRLF != 0
    }

    fn continued(&self) -> bool {
        self.flags & BATCH_CONTINUED != 0
    }

    /// Where the line starts in the haystack the spans are found in; 0 for a lone line.
    fn base(&self) -> usize {
        if self.flags & BATCH_BLOCK != 0 {
            self.start as usize
        } else {
            0
        }
    }

    fn role(&self) -> Role {
        Role { kind: self.kind }
    }

    fn line(&self) -> Line {
        Line {
            start: self.start as usize,
            end: self.end as usize,
            abs: self.abs,
            number: self.number.map(NonZeroU64::get),
        }
    }
}

/// How a batched line is labelled.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Role {
    pub kind: LineKind,
}

impl Role {
    pub const MATCH: Self = Self {
        kind: LineKind::Match,
    };
    pub const CONTEXT: Self = Self {
        kind: LineKind::Context,
    };
}

fn byte_offset(index: usize) -> ByteOffset {
    match ByteOffset::from_usize(index) {
        Some(offset) => offset,
        None => unreachable!("buffers are bounded by MAX_MULTILINE_FILE_BYTES, which fits u32"),
    }
}

/// Line-relative `range`, given the line start in the chunk.
fn relative(range: MatchRange, line_start: usize) -> MatchRange {
    MatchRange::new(range.start - line_start, range.end - line_start)
}

/// Flags for a chunk of a line, which is a continuation unless it is the first.
fn chunk_flags(continued: bool, last: bool, crlf_terminated: bool) -> u8 {
    let mut flags = 0;
    if continued {
        flags |= LINE_FLAG_CONTINUATION;
    }
    if last {
        flags |= LINE_FLAG_FINAL;
    }
    if crlf_terminated {
        flags |= LINE_FLAG_HAS_CRLF;
    }
    flags
}

impl<E: EngineOps + Sync, P: PrinterSink, O: OutputSink, const C: bool> Core<'_, E, P, O, C> {
    /// Counts line terminators up to `start` and returns the number of the line there.
    pub fn line_number_at(&mut self, buf: &[u8], start: usize) -> Option<u64> {
        if !C {
            return None;
        }
        assert!(self.st.count_at() <= start && start <= buf.len());
        let gap = &buf[self.st.count_at()..start];
        self.st.line_no += crate::lines::count_terminators(gap, self.plan.line_term);
        self.st.count_pos = buffer_index(start);
        Some(self.st.line_no)
    }

    /// Records that the line ending at `end` was emitted, so the next count starts there.
    pub fn line_done(&mut self, end: usize) {
        if C {
            self.st.line_no += 1;
            self.st.count_pos = buffer_index(end);
        }
    }

    /// The position of `start` in the file and its line number, as a `Line`.
    pub fn line_at(&mut self, buf: &[u8], start: usize, end: usize) -> Line {
        Line {
            start,
            end,
            abs: self.st.abs_base + start as u64,
            number: self.line_number_at(buf, start),
        }
    }

    fn crlf_terminated(&self, chunk: &[u8], line: Line) -> bool {
        self.plan.crlf() && chunk[line.start..line.end].ends_with(b"\r\n")
    }

    /// Appends the capture groups of the match `next_match` just returned, relative to `base`.
    fn push_group_slots(&mut self, whole: MatchRange, base: usize) {
        let groups = self.scratch.group_ranges();
        assert_eq!(groups.len(), usize::from(self.io.captures.group_count));
        assert_eq!(groups.first().copied().flatten(), Some(whole));
        self.io.captures.slots.extend(
            groups
                .iter()
                .map(|group| group.map(|g| to_span(relative(g, base)))),
        );
    }

    /// Writes one chunk of a matching line through `write_match_line`.
    fn write_chunk(
        &mut self,
        haystack: &[u8],
        line: Line,
        first: Option<MatchSpan>,
        flags: u8,
    ) -> Result<(), SearchError> {
        let view = MatchLineView {
            line: haystack,
            line_number: line.number.and_then(NonZeroU64::new),
            absolute_offset_bytes: FileOffset(line.abs),
            first_span: first,
            extra_spans: self.io.spans.as_slice(),
            flags,
        };
        self.printer
            .write_match_line(&view, &*self.io.captures, &mut *self.io.output);
        self.maybe_flush()
    }

    /// A matching line counts at least once for a printer that counts the empty match at the
    /// end of an unterminated last line, which `SpanIter` drops.
    fn floor_count(&self, count: u64) -> u64 {
        if self.counts_empty_end {
            count.max(1)
        } else {
            count
        }
    }

    /// The fused path: a matching line goes straight to `write_match_line`, with more than
    /// 8,192 matches split into continuation chunks. Returns the number of matches.
    pub fn emit_fused(
        &mut self,
        chunk: &[u8],
        line: Line,
        first: Option<MatchRange>,
    ) -> Result<u64, SearchError> {
        let haystack = &chunk[line.start..line.end];
        let crlf = self.crlf_terminated(chunk, line);
        self.io.spans.clear();
        self.io.captures.clear();
        let Some(found) = first else {
            self.write_chunk(haystack, line, None, chunk_flags(false, true, crlf))?;
            return Ok(0);
        };
        if !self.spans_needed {
            self.write_chunk(haystack, line, None, chunk_flags(false, true, crlf))?;
            return Ok(1);
        }
        let captures = self.plan.need_captures();
        let mut iter = if captures {
            SpanIter::new(self.plan.crlf())
        } else {
            SpanIter::seeded(relative(found, line.start), self.plan.crlf())
        };
        let mut chunk_first: Option<MatchSpan> = None;
        let mut continued = false;
        let mut count = 0_u64;
        while let Some(range) = iter.next_match(self.engine, self.scratch, haystack, captures) {
            count += 1;
            let span = to_span(range);
            if chunk_first.is_none() {
                chunk_first = Some(span);
            } else if self.io.spans.len() == MATCH_SPAN_SLAB_CAPACITY {
                let flags = chunk_flags(continued, false, crlf);
                self.write_chunk(haystack, line, chunk_first, flags)?;
                self.io.spans.clear();
                self.io.captures.clear();
                continued = true;
                chunk_first = Some(span);
            } else {
                self.io.spans.push(span);
            }
            if captures {
                self.push_group_slots(range, 0);
            }
        }
        let flags = chunk_flags(continued, true, crlf);
        self.write_chunk(haystack, line, chunk_first, flags)?;
        Ok(self.floor_count(count))
    }

    /// Counts the matches in a line without writing anything, for the summary modes. A line
    /// the search found counts at least once, even when every match in it is an empty one at
    /// the end of an unterminated line, which `SpanIter` drops.
    pub fn count_spans(&mut self, chunk: &[u8], line: Line, first: Option<MatchRange>) -> u64 {
        let Some(found) = first else {
            return 0;
        };
        let haystack = &chunk[line.start..line.end];
        let mut iter = SpanIter::seeded(relative(found, line.start), self.plan.crlf());
        let mut count = 0_u64;
        while iter
            .next_match(self.engine, self.scratch, haystack, false)
            .is_some()
        {
            count += 1;
        }
        count.max(1)
    }

    /// Hands every pending record to `write_batch` and clears the slabs.
    pub fn flush_batch(&mut self, chunk: &[u8]) -> Result<(), SearchError> {
        if self.io.records.is_empty() {
            return Ok(());
        }
        let view = MatchBatchView {
            chunk,
            records: self.io.records.as_slice(),
            spans: self.io.spans.as_slice(),
            captures: &*self.io.captures,
        };
        self.printer.write_batch(&view, &mut *self.io.output);
        self.io.records.clear();
        self.io.spans.clear();
        self.io.captures.clear();
        self.maybe_flush()
    }

    fn push_record(&mut self, line: Line, role: Role, spans: (usize, usize), flags: u8) {
        let (start_index, count) = spans;
        let record = LineMatchRecord {
            line_start_bytes: byte_offset(line.start),
            line_end_bytes: byte_offset(line.end),
            submatch_start_index: u32::try_from(start_index).unwrap_or(u32::MAX),
            submatch_count: u16::try_from(count).unwrap_or(u16::MAX),
            kind: role.kind,
            flags,
            line_number: LineNumber(line.number.unwrap_or(0)),
            absolute_offset_bytes: FileOffset(line.abs),
        };
        self.io.records.push(record);
    }

    /// Adds one span to the slab for the line being batched. When the slab is full it closes
    /// the current chunk of the line, flushes, and starts a continuation chunk.
    fn push_span(
        &mut self,
        chunk: &[u8],
        batch: &mut BatchLine,
        range: MatchRange,
    ) -> Result<(), SearchError> {
        if self.io.spans.len() == MATCH_SPAN_SLAB_CAPACITY {
            let flags = chunk_flags(batch.continued(), false, batch.crlf());
            let in_chunk = self.io.spans.len() - batch.start_index as usize;
            let spans = (batch.start_index as usize, in_chunk);
            self.push_record(batch.line(), batch.role(), spans, flags);
            self.flush_batch(chunk)?;
            batch.start_index = 0;
            batch.flags |= BATCH_CONTINUED;
        }
        self.io.spans.push(to_span(relative(range, batch.base())));
        if self.plan.need_captures() {
            self.push_group_slots(range, batch.base());
        }
        Ok(())
    }

    /// Closes the line's last record.
    fn finish_batch_line(&mut self, batch: &BatchLine) {
        let flags = chunk_flags(batch.continued(), true, batch.crlf());
        let in_chunk = self.io.spans.len() - batch.start_index as usize;
        let spans = (batch.start_index as usize, in_chunk);
        self.push_record(batch.line(), batch.role(), spans, flags);
    }

    /// Starts batching `line`, flushing first when the record slab is full.
    pub fn begin_batch_line(
        &mut self,
        chunk: &[u8],
        line: Line,
        role: Role,
    ) -> Result<BatchLine, SearchError> {
        if self.io.records.len() >= LINE_RECORD_SLAB_CAPACITY {
            self.flush_batch(chunk)?;
        }
        Ok(BatchLine {
            start: byte_offset(line.start).0,
            end: byte_offset(line.end).0,
            abs: line.abs,
            number: line.number.and_then(NonZeroU64::new),
            start_index: u32::try_from(self.io.spans.len()).unwrap_or(u32::MAX),
            kind: role.kind,
            flags: u8::from(self.crlf_terminated(chunk, line)) * BATCH_CRLF,
        })
    }

    /// The batch path: appends a record for the line and flushes when a slab is full.
    pub fn emit_batched(
        &mut self,
        chunk: &[u8],
        line: Line,
        role: Role,
        first: Option<MatchRange>,
    ) -> Result<u64, SearchError> {
        let mut batch = self.begin_batch_line(chunk, line, role)?;
        let captures = self.plan.need_captures();
        let haystack = &chunk[line.start..line.end];
        let mut iter = match first {
            Some(_) if !self.spans_needed => {
                self.finish_batch_line(&batch);
                return Ok(1);
            }
            Some(_) if captures => SpanIter::new(self.plan.crlf()),
            Some(found) => SpanIter::seeded(relative(found, line.start), self.plan.crlf()),
            None => {
                self.finish_batch_line(&batch);
                return Ok(0);
            }
        };
        let mut count = 0_u64;
        while let Some(range) = iter.next_match(self.engine, self.scratch, haystack, captures) {
            self.push_span(chunk, &mut batch, range)?;
            count += 1;
        }
        self.finish_batch_line(&batch);
        Ok(self.floor_count(count))
    }

    /// Writes a multi-line block as one record, with every match in it. The spans and capture
    /// groups are relative to the start of the block. `found` is the first match, in chunk
    /// coordinates, or `None` to search from the start of the block. Returns the number of
    /// matches.
    pub fn emit_block(
        &mut self,
        chunk: &[u8],
        line: Line,
        found: Option<MatchRange>,
    ) -> Result<u64, SearchError> {
        let mut batch = self.begin_batch_line(chunk, line, Role::MATCH)?;
        batch.flags |= BATCH_BLOCK;
        let captures = self.plan.need_captures();
        let hay = &chunk[..line.end];
        let crlf = self.plan.crlf();
        let mut iter = match found {
            Some(found) if !captures => SpanIter::seeded(found, crlf),
            Some(found) => SpanIter::starting_at(found.start, crlf),
            None => SpanIter::starting_at(line.start, crlf),
        };
        let mut count = 0_u64;
        while let Some(range) = iter.next_match(self.engine, self.scratch, hay, captures) {
            assert!(range.start >= line.start && range.end <= line.end);
            self.push_span(chunk, &mut batch, range)?;
            count += 1;
        }
        self.finish_batch_line(&batch);
        Ok(count)
    }

    /// Adds the group separator record, `--` by default.
    pub fn push_separator(&mut self, chunk: &[u8]) -> Result<(), SearchError> {
        if self.io.records.len() >= LINE_RECORD_SLAB_CAPACITY {
            self.flush_batch(chunk)?;
        }
        let line = Line {
            start: 0,
            end: 0,
            abs: 0,
            number: None,
        };
        let role = Role {
            kind: LineKind::Separator,
        };
        let at = self.io.spans.len();
        self.push_record(line, role, (at, 0), LINE_FLAG_FINAL);
        Ok(())
    }

    /// Writes a matching line by the path the configuration selects.
    pub fn emit_match_line(
        &mut self,
        chunk: &[u8],
        line: Line,
        first: Option<MatchRange>,
    ) -> Result<u64, SearchError> {
        assert!(line.start <= line.end && line.end <= chunk.len());
        if self.plan.spans_lines() && first.is_some() {
            // A line sunk by itself in `-U` mode still finds its matches in the whole buffer,
            // where one can cover the line terminator.
            return self.emit_block(chunk, line, None);
        }
        if self.plan.uses_batches() {
            self.emit_batched(chunk, line, Role::MATCH, first)
        } else {
            self.emit_fused(chunk, line, first)
        }
    }
}
