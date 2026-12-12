//! Writing lines to the printer: the fused path, the batch path, and output flushing.

use neog_common::limits::{LINE_RECORD_SLAB_CAPACITY, MATCH_SPAN_SLAB_CAPACITY};
use neog_common::{
    ByteOffset, FileOffset, LINE_FLAG_CONTINUATION, LINE_FLAG_FINAL, LINE_FLAG_HAS_CRLF, LineKind,
    LineMatchRecord, LineNumber, MatchBatchView, MatchLineView, MatchSpan, OutputSink, PrinterSink,
};
use neog_regex::{EngineOps, MatchRange};

use crate::core::Core;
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

/// A line being appended to the batch: where its spans start and how many chunks it needed.
#[derive(Debug)]
pub(crate) struct BatchLine {
    line: Line,
    role: Role,
    crlf: bool,
    start_index: usize,
    chunk_index: u32,
    count: u64,
}

/// Matches of one multi-line region, handed out line by line.
pub(crate) struct Region<'h> {
    pub iter: SpanIter,
    pub pending: Option<MatchRange>,
    pub hay: &'h [u8],
}

/// How a batched line is labelled.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Role {
    pub kind: LineKind,
    /// The line continues a multi-line match that began on an earlier line.
    pub continuation: bool,
}

impl Role {
    pub const MATCH: Self = Self {
        kind: LineKind::Match,
        continuation: false,
    };
    pub const CONTEXT: Self = Self {
        kind: LineKind::Context,
        continuation: false,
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

/// Flags for chunk number `chunk_index` of a line.
fn chunk_flags(chunk_index: u32, last: bool, continuation: bool, crlf_terminated: bool) -> u8 {
    let mut flags = 0;
    if chunk_index > 0 || continuation {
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

impl<E: EngineOps, P: PrinterSink, O: OutputSink, const C: bool> Core<'_, E, P, O, C> {
    /// Counts line terminators up to `start` and returns the number of the line there.
    pub fn line_number_at(&mut self, buf: &[u8], start: usize) -> Option<u64> {
        if !C {
            return None;
        }
        assert!(self.st.count_pos <= start && start <= buf.len());
        let gap = &buf[self.st.count_pos..start];
        self.st.line_no += crate::lines::count_terminators(gap, self.plan.line_term);
        self.st.count_pos = start;
        Some(self.st.line_no)
    }

    /// Records that the line ending at `end` was emitted, so the next count starts there.
    pub fn line_done(&mut self, end: usize) {
        if C {
            self.st.line_no += 1;
            self.st.count_pos = end;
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
        self.plan.crlf && chunk[line.start..line.end].ends_with(b"\r\n")
    }

    /// Appends the capture groups of the match `next_match` just returned. For a multi-line
    /// region only group 0 is known, so the others stay empty.
    fn push_group_slots(&mut self, whole: MatchRange) {
        let groups = self.scratch.group_ranges();
        assert_eq!(groups.len(), usize::from(self.io.captures.group_count));
        let known = groups.first().copied().flatten() == Some(whole);
        if known {
            self.io
                .captures
                .slots
                .extend(groups.iter().map(|group| group.map(to_span)));
        } else {
            let first = Some(to_span(whole));
            let rest = std::iter::repeat_n(None, groups.len() - 1);
            self.io
                .captures
                .slots
                .extend(std::iter::once(first).chain(rest));
        }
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
            line_number: line.number.map(LineNumber),
            absolute_offset_bytes: FileOffset(line.abs),
            first_span: first,
            extra_spans: self.io.spans.as_slice(),
            flags,
        };
        self.printer
            .write_match_line(&view, &*self.io.captures, &mut *self.io.output);
        self.maybe_flush()
    }

    /// The fused path: a matching line goes straight to `write_match_line`, with more than
    /// 8,192 matches split into continuation chunks. Returns the number of spans.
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
            self.write_chunk(haystack, line, None, chunk_flags(0, true, false, crlf))?;
            return Ok(0);
        };
        let captures = self.plan.need_captures;
        let mut iter = if captures {
            SpanIter::new(self.plan.crlf)
        } else {
            SpanIter::seeded(relative(found, line.start), self.plan.crlf)
        };
        let mut chunk_first: Option<MatchSpan> = None;
        let mut chunk_index = 0_u32;
        let mut count = 0_u64;
        while let Some(range) = iter.next_match(self.engine, self.scratch, haystack, captures) {
            count += 1;
            let span = to_span(range);
            if chunk_first.is_none() {
                chunk_first = Some(span);
            } else if self.io.spans.len() == MATCH_SPAN_SLAB_CAPACITY {
                let flags = chunk_flags(chunk_index, false, false, crlf);
                self.write_chunk(haystack, line, chunk_first, flags)?;
                self.io.spans.clear();
                self.io.captures.clear();
                chunk_index += 1;
                chunk_first = Some(span);
            } else {
                self.io.spans.push(span);
            }
            if captures {
                self.push_group_slots(range);
            }
        }
        let flags = chunk_flags(chunk_index, true, false, crlf);
        self.write_chunk(haystack, line, chunk_first, flags)?;
        Ok(count)
    }

    /// Counts the matches in a line without writing anything, for the summary modes.
    pub fn count_spans(&mut self, chunk: &[u8], line: Line, first: Option<MatchRange>) -> u64 {
        let Some(found) = first else {
            return 0;
        };
        let haystack = &chunk[line.start..line.end];
        let mut iter = SpanIter::seeded(relative(found, line.start), self.plan.crlf);
        let mut count = 0_u64;
        while iter
            .next_match(self.engine, self.scratch, haystack, false)
            .is_some()
        {
            count += 1;
        }
        count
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
            let flags = chunk_flags(
                batch.chunk_index,
                false,
                batch.role.continuation,
                batch.crlf,
            );
            let in_chunk = self.io.spans.len() - batch.start_index;
            self.push_record(batch.line, batch.role, (batch.start_index, in_chunk), flags);
            self.flush_batch(chunk)?;
            batch.start_index = 0;
            batch.chunk_index += 1;
        }
        self.io.spans.push(to_span(range));
        if self.plan.need_captures {
            self.push_group_slots(range);
        }
        batch.count += 1;
        Ok(())
    }

    /// Closes the line's last record.
    fn finish_batch_line(&mut self, batch: &BatchLine) {
        let flags = chunk_flags(batch.chunk_index, true, batch.role.continuation, batch.crlf);
        let in_chunk = self.io.spans.len() - batch.start_index;
        self.push_record(batch.line, batch.role, (batch.start_index, in_chunk), flags);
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
            line,
            role,
            crlf: self.crlf_terminated(chunk, line),
            start_index: self.io.spans.len(),
            chunk_index: 0,
            count: 0,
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
        let captures = self.plan.need_captures;
        let haystack = &chunk[line.start..line.end];
        let mut iter = match first {
            Some(_) if captures => SpanIter::new(self.plan.crlf),
            Some(found) => SpanIter::seeded(relative(found, line.start), self.plan.crlf),
            None => {
                self.finish_batch_line(&batch);
                return Ok(0);
            }
        };
        while let Some(range) = iter.next_match(self.engine, self.scratch, haystack, captures) {
            self.push_span(chunk, &mut batch, range)?;
        }
        self.finish_batch_line(&batch);
        Ok(batch.count)
    }

    /// Writes one line of a multi-line match. Spans come from `iter` over the whole region,
    /// clipped to the line. A match that runs past the line is kept in `pending`.
    pub fn emit_region_line(
        &mut self,
        chunk: &[u8],
        line: Line,
        role: Role,
        region: &mut Region<'_>,
    ) -> Result<u64, SearchError> {
        let mut batch = self.begin_batch_line(chunk, line, role)?;
        let mut started = 0_u64;
        loop {
            let next = match region.pending.take() {
                Some(found) => Some(found),
                None => region
                    .iter
                    .next_match(self.engine, self.scratch, region.hay, false),
            };
            let Some(found) = next else {
                break;
            };
            if found.start >= line.end {
                region.pending = Some(found);
                break;
            }
            started += u64::from(found.start >= line.start);
            let clipped = MatchRange::new(found.start.max(line.start), found.end.min(line.end));
            self.push_span(chunk, &mut batch, relative(clipped, line.start))?;
            if found.end > line.end {
                region.pending = Some(found);
                break;
            }
        }
        self.finish_batch_line(&batch);
        Ok(started)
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
            continuation: false,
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
        if self.plan.uses_batches() {
            self.emit_batched(chunk, line, Role::MATCH, first)
        } else {
            self.emit_fused(chunk, line, first)
        }
    }
}
