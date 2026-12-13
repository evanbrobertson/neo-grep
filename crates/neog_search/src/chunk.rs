//! The worker side of the chunk search: cut one line-aligned chunk out of a file with
//! `pread`, look for NUL in it, search it with the ordinary loops, and keep what the printer
//! would have been told, so the searching thread can replay it in file order.
//!
//! Chunk `k` owns the lines that start in `[k * CHUNK_BYTES, (k + 1) * CHUNK_BYTES)`. It reads
//! from one byte before that range to see whether the range starts on a line, and on past the
//! range to the end of its last line. A chunk that owns no line, because one long line covers
//! its range, is empty. Every chunk is therefore a run of whole lines that no other chunk
//! holds, and the chunks together are the file.

use std::fs::File;

use memchr::{memchr, memrchr};
use neog_common::limits::{
    MAX_LINE_BYTES, OUTPUT_BUFFER_CAPACITY, READ_CHUNK_BYTES, RETAIN_BUFFER_CAP_BYTES, flush_bytes,
};
use neog_common::{
    BinaryMode, ByteOffset, CaptureSlots, FileStats, LineMatchRecord, MatchBatchView,
    MatchLineView, MatchSpan, OutputSink, PrinterSink, SearchTarget,
};
use neog_regex::{CompiledEngine, EngineOps, SearchScratch};

use crate::core::{Core, Out};
use crate::error::SearchError;
use crate::plan::Plan;
use crate::prefetch::read_full_at;

/// Bytes of file one chunk owns, before it is stretched to whole lines.
pub(crate) const CHUNK_BYTES: usize = READ_CHUNK_BYTES;

/// What a chunk first reads past its range to find the end of its last line. A line is usually
/// far shorter, so reading another whole chunk would copy twice the file from the page cache.
/// Each further read doubles, up to a chunk.
const TAIL_READ_BYTES: usize = 4096;

const _: () = assert!(TAIL_READ_BYTES.is_power_of_two() && TAIL_READ_BYTES <= CHUNK_BYTES);

/// Most bytes a worker writes for one chunk when it formats the lines itself. A chunk of short
/// matching lines behind a long path writes the path once per line, so its output can be many
/// times the chunk, and every piece in flight would hold that much. A chunk past the limit is
/// marked and its output dropped, and the file goes on through the printer's own replay.
pub(crate) const MAX_PIECE_OUTPUT_BYTES: usize = 8 * CHUNK_BYTES;

/// One matching line a worker recorded: where it is in the chunk and which spans it has.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Event {
    pub start: u32,
    pub len: u32,
    /// Line number counted from the first line of the chunk, or 0 when none is needed.
    pub number: u32,
    pub spans: u32,
    pub span_count: u32,
    pub slots: u32,
    pub slot_count: u32,
    pub first: MatchSpan,
    pub has_first: bool,
    pub flags: u8,
}

/// What a worker's printer heard, in the order it heard it.
#[derive(Debug, Default)]
pub(crate) struct Recorded {
    pub events: Vec<Event>,
    pub spans: Vec<MatchSpan>,
    pub slots: Vec<Option<MatchSpan>>,
}

impl Recorded {
    fn clear(&mut self) {
        self.events.clear();
        self.spans.clear();
        self.slots.clear();
    }

    /// Gives back the memory of lists that grew past what a spare piece should keep.
    fn shrink_retained(&mut self) {
        fn trim<T>(list: &mut Vec<T>) {
            let cap = RETAIN_BUFFER_CAP_BYTES / std::mem::size_of::<T>();
            if list.capacity() > cap {
                list.shrink_to(cap / 4);
            }
        }
        trim(&mut self.events);
        trim(&mut self.spans);
        trim(&mut self.slots);
    }
}

/// The answers of the real printer that change how the loops search.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Caps {
    pub needs_spans: bool,
    pub counts_empty_end: bool,
    pub quit_after_first: bool,
}

/// How a worker writes a matching line itself, when the printer's output for it is only a
/// prefix, the line, and its terminator.
#[derive(Debug, Clone)]
pub(crate) struct DirectFormat {
    prefix: Vec<u8>,
    line_term: u8,
    /// What ends a line that lacks its terminator: `\r\n` under `--crlf`, else `line_term`.
    terminator: Vec<u8>,
}

impl DirectFormat {
    pub fn new(prefix: &[u8], plan: &Plan) -> Self {
        let terminator: &[u8] = if plan.crlf() {
            b"\r\n"
        } else {
            &[plan.line_term]
        };
        Self {
            prefix: prefix.to_vec(),
            line_term: plan.line_term,
            terminator: terminator.to_vec(),
        }
    }

    /// Bytes in front of every line.
    pub fn prefix_len(&self) -> u64 {
        self.prefix.len() as u64
    }

    /// Appends the line as the printer would: a line that ends in the terminator byte is
    /// written as it is, as `--crlf` and mixed input need, and any other gets the terminator.
    fn write(&self, line: &[u8], out: &mut Vec<u8>) {
        out.extend_from_slice(&self.prefix);
        out.extend_from_slice(line);
        if line.last() != Some(&self.line_term) {
            out.extend_from_slice(&self.terminator);
        }
    }
}

/// A printer that remembers the matching lines it is given, or writes them itself when it has
/// a `DirectFormat`.
struct Recorder {
    caps: Caps,
    rec: Recorded,
    direct: Option<DirectFormat>,
}

fn to_u32(value: usize) -> u32 {
    match u32::try_from(value) {
        Ok(value) => value,
        Err(_) => unreachable!("a chunk is bounded by MAX_LINE_BYTES plus one chunk"),
    }
}

impl PrinterSink for Recorder {
    fn begin_file(&mut self, _target: &SearchTarget<'_>, _out: &mut Vec<u8>) {}

    fn write_match_line(
        &mut self,
        view: &MatchLineView<'_>,
        captures: &CaptureSlots,
        out: &mut Vec<u8>,
    ) {
        if let Some(direct) = &self.direct {
            // A plain printer ignores the continuation chunks of a line.
            if !view.is_continuation() {
                direct.write(view.line, out);
            }
            return;
        }
        let rec = &mut self.rec;
        let zero = MatchSpan::new(ByteOffset(0), ByteOffset(0));
        rec.events.push(Event {
            start: to_u32(usize::try_from(view.absolute_offset_bytes.0).unwrap_or(usize::MAX)),
            len: to_u32(view.line.len()),
            number: view.line_number.map_or(0, |number| {
                to_u32(usize::try_from(number.get()).unwrap_or(usize::MAX))
            }),
            spans: to_u32(rec.spans.len()),
            span_count: to_u32(view.extra_spans.len()),
            slots: to_u32(rec.slots.len()),
            slot_count: to_u32(captures.slots.len()),
            first: view.first_span.unwrap_or(zero),
            has_first: view.first_span.is_some(),
            flags: view.flags,
        });
        rec.spans.extend_from_slice(view.extra_spans);
        rec.slots.extend_from_slice(&captures.slots);
    }

    fn write_batch(&mut self, _batch: &MatchBatchView<'_>, _out: &mut Vec<u8>) {
        unreachable!("a chunk is searched without context, so no batch is written");
    }

    fn on_binary_detected(&mut self, _offset: neog_common::FileOffset) {}

    fn needs_match_spans(&self) -> bool {
        self.caps.needs_spans
    }

    fn counts_empty_match_at_end(&self) -> bool {
        self.caps.counts_empty_end
    }

    fn quit_after_first_match(&self) -> bool {
        self.caps.quit_after_first
    }

    fn end_file(
        &mut self,
        _binary_offset: Option<neog_common::FileOffset>,
        _stats: &FileStats,
        _out: &mut Vec<u8>,
    ) {
    }

    fn finish(&mut self, _total: &neog_common::SearchStats, _out: &mut Vec<u8>) {}
}

/// A sink that keeps what the bulk `-v` copy and the workers' own formatting flush, so the
/// output stays in order. It refuses what would pass `limit_bytes` in all.
struct KeepSink {
    output: Vec<u8>,
    limit_bytes: usize,
    overflowed: bool,
}

impl KeepSink {
    fn new(limit_bytes: usize) -> Self {
        Self {
            output: Vec::new(),
            limit_bytes,
            overflowed: false,
        }
    }

    /// True when `more` bytes fit under the limit. A refusal is remembered.
    fn admits(&mut self, more: usize) -> bool {
        let fits = self.output.len().saturating_add(more) <= self.limit_bytes;
        self.overflowed |= !fits;
        fits
    }
}

impl OutputSink for KeepSink {
    fn flush_chunk(&mut self, out: &mut Vec<u8>) -> std::io::Result<()> {
        if !self.admits(out.len()) {
            return Err(std::io::ErrorKind::OutOfMemory.into());
        }
        self.output.append(out);
        Ok(())
    }

    fn finish_file(&mut self, out: &mut Vec<u8>) -> std::io::Result<()> {
        self.output.append(out);
        Ok(())
    }
}

/// One chunk, loaded and searched.
#[derive(Debug, Default)]
pub(crate) struct Piece {
    pub index: usize,
    /// Holds the bytes read, from one byte before the chunk's range. Only
    /// `buf[skip..skip + len]` is the chunk.
    pub buf: Vec<u8>,
    pub skip: usize,
    pub len: usize,
    /// File offset of the first byte of the chunk.
    pub base: u64,
    pub nul: bool,
    /// Line terminators in the chunk. Counted only when line numbers are needed.
    pub lines: u64,
    pub stats: FileStats,
    pub rec: Recorded,
    /// What the bulk `-v` copy or the worker's own formatting wrote.
    pub output: Vec<u8>,
    /// The worker's own formatting passed `MAX_PIECE_OUTPUT_BYTES`, so the chunk is not
    /// searched and holds nothing.
    pub overflow: bool,
    pub failure: Option<SearchError>,
}

impl Piece {
    /// The lines of the chunk.
    pub fn body(&self) -> &[u8] {
        &self.buf[self.skip..self.skip + self.len]
    }

    /// Gives back the memory of a buffer that grew for one very long line, so that the spare
    /// pieces of a file do not pin hundreds of megabytes after it.
    pub fn shrink_retained(&mut self) {
        if self.buf.capacity() > RETAIN_BUFFER_CAP_BYTES {
            self.buf.truncate(2 * CHUNK_BYTES);
            self.buf.shrink_to(2 * CHUNK_BYTES);
        }
        // The same goes for what a chunk of very many short matching lines recorded.
        self.output.clear();
        self.rec.clear();
        if self.output.capacity() > RETAIN_BUFFER_CAP_BYTES {
            self.output.shrink_to(CHUNK_BYTES);
        }
        self.rec.shrink_retained();
    }

    fn reset(&mut self, index: usize) {
        self.index = index;
        self.skip = 0;
        self.len = 0;
        self.base = 0;
        self.nul = false;
        self.lines = 0;
        self.stats = FileStats::started();
        self.rec.clear();
        self.output.clear();
        self.overflow = false;
        self.failure = None;
    }
}

/// The index in `buf` where the last line of `buf[skip..]` starts: `skip` when no terminator
/// is in it.
fn last_line_start(buf: &[u8], term: u8, skip: usize) -> usize {
    assert!(skip <= buf.len());
    memrchr(term, &buf[skip..]).map_or(skip, |found| skip + found + 1)
}

/// What every worker of one file shares.
pub(crate) struct Job<'a, E> {
    pub file: &'a File,
    pub len: u64,
    pub plan: &'a Plan,
    pub engine: &'a E,
    pub compiled: &'a CompiledEngine,
    pub caps: Caps,
    pub groups: u16,
    /// Look for NUL in each chunk, because nothing has cleared the file of it.
    pub scan_nul: bool,
    /// Write matching lines in the worker, when the printer allows it.
    pub direct: Option<&'a DirectFormat>,
}

/// The buffers one worker's loops write into, and its engine scratch.
pub(crate) struct Worker {
    scratch: SearchScratch,
    recorder: Recorder,
    sink: KeepSink,
    output: Vec<u8>,
    spans: Vec<MatchSpan>,
    records: Vec<LineMatchRecord>,
    captures: CaptureSlots,
    ring: Vec<u8>,
}

impl<'a, E: EngineOps + Sync> Job<'a, E> {
    /// The same job for chunks that no longer need a look for NUL, because the rest of the file
    /// was found clean.
    pub fn streaming(&self) -> Job<'a, E> {
        Job {
            scan_nul: false,
            file: self.file,
            plan: self.plan,
            engine: self.engine,
            compiled: self.compiled,
            direct: self.direct,
            ..*self
        }
    }

    /// The same job for chunks that no longer need a look for NUL and that the printer
    /// formats itself.
    pub fn replayed(&self) -> Job<'a, E> {
        Job {
            direct: None,
            ..self.streaming()
        }
    }

    /// Allocates one worker's state.
    pub fn worker(&self) -> Worker {
        let mut scratch = SearchScratch::new(self.compiled);
        scratch.begin_file();
        Worker {
            scratch,
            recorder: Recorder {
                caps: self.caps,
                rec: Recorded::default(),
                direct: self.direct.cloned(),
            },
            sink: KeepSink::new(if self.direct.is_some() {
                MAX_PIECE_OUTPUT_BYTES
            } else {
                usize::MAX
            }),
            output: Vec::new(),
            spans: Vec::new(),
            records: Vec::new(),
            captures: CaptureSlots::new(self.groups),
            ring: Vec::new(),
        }
    }

    /// The number of chunks the file is cut into.
    pub fn chunk_count(&self) -> usize {
        usize::try_from(self.len.div_ceil(CHUNK_BYTES as u64)).unwrap_or(usize::MAX)
    }

    /// Loads and searches chunk `index` into `piece`. A failure goes in `piece.failure`.
    pub fn run(&self, worker: &mut Worker, index: usize, piece: &mut Piece) {
        piece.reset(index);
        if let Err(error) = self.load(piece) {
            piece.failure = Some(error);
            return;
        }
        if self.scan_nul {
            piece.nul = memchr(0, piece.body()).is_some();
        }
        if piece.nul || piece.len == 0 {
            return;
        }
        let searched = if self.plan.need_line_numbers() {
            self.search::<true>(worker, piece)
        } else {
            self.search::<false>(worker, piece)
        };
        if let Err(error) = searched {
            piece.failure = Some(error);
        }
    }

    /// Reads the bytes of chunk `piece.index` and finds the lines it owns.
    fn load(&self, piece: &mut Piece) -> Result<(), SearchError> {
        let term = self.plan.line_term;
        let lo = piece.index as u64 * CHUNK_BYTES as u64;
        let hi = (lo + CHUNK_BYTES as u64).min(self.len);
        let from = lo.saturating_sub(1);
        let want = usize::try_from(hi - from).unwrap_or(usize::MAX);
        if piece.buf.len() < want + TAIL_READ_BYTES {
            piece.buf.resize(want + TAIL_READ_BYTES, 0);
        }
        let read =
            read_full_at(self.file, &mut piece.buf[..want], from).map_err(SearchError::Read)?;
        let skip = if piece.index == 0 {
            0
        } else {
            // A line starts in the range right after a terminator that sits in it or just
            // before it, so the last byte of the range cannot start one.
            match memchr(term, &piece.buf[..read.saturating_sub(1)]) {
                Some(found) => found + 1,
                None => return Ok(()),
            }
        };
        let complete = hi == self.len || read < want || piece.buf[read - 1] == term;
        let end = if complete {
            read
        } else {
            self.extend(piece, (from, skip), read)?
        };
        piece.skip = skip;
        piece.len = end - skip;
        piece.base = from + skip as u64;
        Ok(())
    }

    /// Reads on past the range to the terminator that ends its last line. Returns the
    /// index in `piece.buf` where the chunk ends. `place` is the file offset of `buf[0]` and
    /// the index where the chunk starts.
    fn extend(
        &self,
        piece: &mut Piece,
        place: (u64, usize),
        mut valid: usize,
    ) -> Result<usize, SearchError> {
        let (from, skip) = place;
        let term = self.plan.line_term;
        // No terminator follows from here on, so the line the chunk ends in starts after the
        // last terminator of the bytes read so far, and a line's length is measured from there.
        let line_start = last_line_start(&piece.buf[..valid], term, skip);
        let mut step = TAIL_READ_BYTES;
        loop {
            let old = valid;
            if piece.buf.len() < old + step {
                piece.buf.resize(old + step, 0);
            }
            let got = read_full_at(
                self.file,
                &mut piece.buf[old..old + step],
                from + old as u64,
            )
            .map_err(SearchError::Read)?;
            valid += got;
            if let Some(found) = memchr(term, &piece.buf[old..valid]) {
                return Ok(old + found + 1);
            }
            if got < step {
                return Ok(valid);
            }
            if valid - line_start > MAX_LINE_BYTES {
                return Err(SearchError::LineTooLong);
            }
            step = (step * 2).min(CHUNK_BYTES);
        }
    }

    /// Searches the chunk with the ordinary loops and keeps the result in `piece`.
    fn search<const C: bool>(
        &self,
        worker: &mut Worker,
        piece: &mut Piece,
    ) -> Result<(), SearchError> {
        let Worker {
            scratch,
            recorder,
            sink,
            output,
            spans,
            records,
            captures,
            ring,
        } = worker;
        for buffer in [&mut *output, &mut *ring] {
            buffer.clear();
        }
        spans.clear();
        records.clear();
        captures.clear();
        recorder.rec.clear();
        sink.output.clear();
        sink.overflowed = false;
        let body = &piece.buf[piece.skip..piece.skip + piece.len];
        let out = Out {
            output,
            flush_bytes: flush_bytes(OUTPUT_BUFFER_CAPACITY),
            spans,
            records,
            captures,
            ring,
        };
        let mut core = Core::<E, Recorder, KeepSink, C>::new(
            self.plan,
            self.engine,
            scratch,
            out,
            (recorder, sink),
        );
        // The chunk search ran only after the file was found free of NUL, or it watches for
        // NUL itself, so the loops never sniff.
        core.st.binary_mode = BinaryMode::Text;
        let searched = core.search_chunk(body);
        piece.stats = core.stats;
        if C {
            piece.lines = core.chunk_lines(body);
        }
        if sink.overflowed || (searched.is_ok() && !sink.admits(output.len())) {
            piece.overflow = true;
            sink.output.clear();
            return Ok(());
        }
        searched?;
        std::mem::swap(&mut piece.rec, &mut recorder.rec);
        if sink.output.is_empty() {
            // Nothing was flushed in between, so the piece takes the output buffer whole and
            // the worker keeps the one the piece had.
            std::mem::swap(&mut piece.output, output);
        } else {
            sink.output.append(output);
            std::mem::swap(&mut piece.output, &mut sink.output);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sink_refuses_output_past_its_limit_and_remembers() {
        let mut sink = KeepSink::new(10);
        assert!(sink.flush_chunk(&mut b"123456".to_vec()).is_ok());
        assert!(!sink.overflowed);
        assert!(sink.flush_chunk(&mut b"12345".to_vec()).is_err());
        assert!(sink.overflowed);
        assert_eq!(sink.output, b"123456");
        assert!(sink.admits(4));
        assert!(!sink.admits(5));
    }

    #[test]
    fn a_spare_piece_gives_back_output_and_records_that_grew_large() {
        let mut piece = Piece::default();
        piece.output.resize(RETAIN_BUFFER_CAP_BYTES + 1, 1);
        piece.rec.events.reserve(RETAIN_BUFFER_CAP_BYTES);
        piece.shrink_retained();
        assert!(piece.output.capacity() <= RETAIN_BUFFER_CAP_BYTES);
        assert!(
            piece.rec.events.capacity() * std::mem::size_of::<Event>() <= RETAIN_BUFFER_CAP_BYTES
        );
        let mut small = Piece::default();
        small.output.reserve(CHUNK_BYTES);
        small.shrink_retained();
        assert!(
            small.output.capacity() >= CHUNK_BYTES,
            "a small buffer is kept"
        );
    }

    #[test]
    fn a_line_is_measured_from_its_own_start() {
        // A chunk of short lines, then the start of a line that is just under the limit.
        let mut buf = b"ab\n".repeat(CHUNK_BYTES / 3);
        let first_line = buf.len();
        buf.resize(buf.len() + MAX_LINE_BYTES - 10, b'x');
        let start = last_line_start(&buf, b'\n', 0);
        assert_eq!(start, first_line);
        assert!(buf.len() - start <= MAX_LINE_BYTES, "not too long");
        assert!(buf.len() > MAX_LINE_BYTES, "the whole chunk would be");
    }

    #[test]
    fn a_chunk_without_a_terminator_is_one_line_from_skip() {
        assert_eq!(last_line_start(b"xxxx", b'\n', 1), 1);
        assert_eq!(last_line_start(b"a\nxx", b'\n', 0), 2);
        assert_eq!(last_line_start(b"a\nxx", b'\n', 3), 3);
        assert_eq!(last_line_start(b"", b'\n', 0), 0);
    }

    #[test]
    fn a_spare_buffer_that_grew_for_a_long_line_shrinks() {
        let mut piece = Piece::default();
        piece.buf.resize(RETAIN_BUFFER_CAP_BYTES + 1, 0);
        piece.shrink_retained();
        assert!(piece.buf.capacity() <= RETAIN_BUFFER_CAP_BYTES);
        assert!(piece.buf.len() <= 2 * CHUNK_BYTES);
        let mut small = Piece::default();
        small.buf.resize(3 * CHUNK_BYTES, 0);
        small.shrink_retained();
        assert_eq!(small.buf.len(), 3 * CHUNK_BYTES);
    }
}
