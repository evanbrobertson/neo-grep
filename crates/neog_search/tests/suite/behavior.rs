//! Behavior of the search against a recording printer: what is called, in what order, and
//! what happens when output or input fails.

use std::io::{self, Read};

use neog_common::{
    LINE_FLAG_CONTINUATION, LINE_FLAG_FINAL, LineKind, SearchConfig, SearchFastPath,
};
use neog_search::{SearchError, SearchRunner};

use crate::support::{Recorder, config, run_bytes, run_implicit, run_with, worker};

fn lines_of(count: usize, text: &str) -> Vec<u8> {
    let mut data = Vec::new();
    for _ in 0..count {
        data.extend_from_slice(text.as_bytes());
        data.push(b'\n');
    }
    data
}

#[test]
fn matched_lines_arrive_with_numbers_offsets_and_spans() {
    let cfg = config(&["o+"]);
    let run = run_bytes(&cfg, b"zero\nxyz\nfoo boo\n");
    assert_eq!(run.rendered(), "1:zero\n3:foo boo\n");
    let shown = &run.recorder.shown;
    assert_eq!(shown[1].abs, 9);
    assert_eq!(shown[1].spans, vec![(1, 3), (5, 7)]);
    let stats = run.stats();
    assert_eq!(
        (stats.matched_lines, stats.matches, stats.bytes_searched),
        (2, 3, 17)
    );
    assert!(run.recorder.end.is_some());
    assert_eq!(run.collector.finished, 1);
}

#[test]
fn line_numbers_are_skipped_when_not_needed() {
    let mut cfg = config(&["a"]);
    cfg.need_line_numbers = false;
    let run = run_bytes(&cfg, b"a\nb\na\n");
    assert!(run.recorder.shown.iter().all(|line| line.number.is_none()));
    assert_eq!(run.stats().matched_lines, 2);
}

#[test]
fn a_trailing_terminator_adds_no_phantom_line() {
    let run =
        |pattern: &str, data: &[u8]| run_bytes(&config(&[pattern]), data).stats().matched_lines;
    assert_eq!(run("^$", b"foo\n"), 0);
    assert_eq!(run("^$", b"\n"), 1);
    assert_eq!(run("^$", b"foo\n\n"), 1);
    assert_eq!(run("", b"foo\n"), 1);
    assert_eq!(run("$", b"foo"), 1);
    assert_eq!(run("c|$", b"abc"), 1);
    assert_eq!(run("^", b""), 0);
    assert_eq!(run("x*", b"\n\n"), 2);
}

#[test]
fn an_empty_file_has_no_matches_and_still_ends() {
    let run = run_bytes(&config(&[""]), b"");
    assert_eq!(run.stats().matched_lines, 0);
    assert!(run.recorder.end.is_some());
    assert_eq!(run.stats().bytes_searched, 0);
}

#[test]
fn max_count_zero_reads_nothing() {
    struct NeverRead;
    impl Read for NeverRead {
        fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
            panic!("a -m 0 search must not read");
        }
    }
    let mut cfg = config(&["x"]);
    cfg.max_count = Some(0);
    let (engine, mut context) = worker(&cfg);
    let runner = SearchRunner::new(&cfg, &engine).unwrap();
    let target = neog_common::SearchTarget::explicit(std::path::Path::new("never"));
    let mut reader = NeverRead;
    let mut input = neog_search::ReaderInput {
        target: &target,
        reader: &mut reader,
    };
    let mut recorder = Recorder::default();
    let mut collector = crate::support::Collector::default();
    let stats = context
        .search_reader(&runner, &mut input, &mut recorder, &mut collector)
        .unwrap();
    assert_eq!(stats.matched_lines, 0);
    assert!(recorder.end.is_some());
}

#[test]
fn context_lines_and_separators_come_in_order() {
    let mut cfg = config(&["x"]);
    cfg.context.before = 1;
    cfg.context.after = 1;
    let run = run_bytes(&cfg, b"a\nx\nb\nc\nd\nx\ne\nx\n");
    assert_eq!(run.rendered(), "1-a\n2:x\n3-b\n--\n5-d\n6:x\n7-e\n8:x\n");
    assert!(run.recorder.batch_calls > 0);
    assert_eq!(run.recorder.fused_calls, 0);
}

#[test]
fn passthru_prints_every_line_without_separators() {
    let mut cfg = config(&["x"]);
    cfg.passthru = true;
    let run = run_bytes(&cfg, b"a\nx\nb\n");
    assert_eq!(run.rendered(), "1-a\n2:x\n3-b\n");
}

#[test]
fn max_count_stops_after_trailing_context() {
    let mut cfg = config(&["x"]);
    cfg.max_count = Some(1);
    cfg.context.after = 2;
    let run = run_bytes(&cfg, b"x\nx\nb\nx\nx\n");
    assert_eq!(run.rendered(), "1:x\n2:x\n3-b\n");
    let mut inverted = config(&["x"]);
    inverted.invert_match = true;
    inverted.max_count = Some(1);
    inverted.context.after = 1;
    let run = run_bytes(&inverted, b"x\nb\nx\nc\n");
    assert_eq!(run.rendered(), "2:b\n3-x\n");
}

#[test]
fn a_line_with_many_matches_streams_in_chunks() {
    let line = "ab ".repeat(20_000);
    let mut data = line.into_bytes();
    data.push(b'\n');
    let run = run_bytes(&config(&["ab"]), &data);
    assert_eq!(
        run.recorder.fused_calls, 3,
        "20,000 matches need 3 chunks of up to 8,193"
    );
    assert_eq!(run.recorder.shown.len(), 1);
    assert_eq!(run.recorder.shown[0].spans.len(), 20_000);
    assert_eq!(run.stats().matches, 20_000);
    assert_eq!(run.stats().matched_lines, 1);
}

#[test]
fn continuation_chunks_carry_the_right_flags() {
    use neog_common::{
        CaptureSlots, FileOffset, FileStats, MatchBatchView, MatchLineView, OutputSink,
        PrinterSink, SearchStats, SearchTarget,
    };
    #[derive(Default)]
    struct Flags(Vec<u8>);
    impl PrinterSink for Flags {
        fn begin_file(&mut self, _t: &SearchTarget<'_>, _o: &mut Vec<u8>) {}
        fn write_match_line(&mut self, v: &MatchLineView<'_>, _c: &CaptureSlots, _o: &mut Vec<u8>) {
            self.0.push(v.flags);
        }
        fn write_batch(&mut self, _b: &MatchBatchView<'_>, _o: &mut Vec<u8>) {}
        fn on_binary_detected(&mut self, _o: FileOffset) {}
        fn end_file(&mut self, _b: Option<FileOffset>, _s: &FileStats, _o: &mut Vec<u8>) {}
        fn finish(&mut self, _t: &SearchStats, _o: &mut Vec<u8>) {}
    }
    struct Null;
    impl OutputSink for Null {
        fn flush_chunk(&mut self, o: &mut Vec<u8>) -> io::Result<()> {
            o.clear();
            Ok(())
        }
        fn finish_file(&mut self, o: &mut Vec<u8>) -> io::Result<()> {
            o.clear();
            Ok(())
        }
    }
    let mut data = "ab ".repeat(20_000).into_bytes();
    data.push(b'\n');
    data.extend_from_slice(b"ab\n");
    let cfg = config(&["ab"]);
    let (engine, mut context) = worker(&cfg);
    let runner = SearchRunner::new(&cfg, &engine).unwrap();
    let target = neog_common::SearchTarget::explicit(std::path::Path::new("x"));
    let mut cursor = io::Cursor::new(data);
    let mut input = neog_search::ReaderInput {
        target: &target,
        reader: &mut cursor,
    };
    let mut flags = Flags::default();
    context
        .search_reader(&runner, &mut input, &mut flags, &mut Null)
        .unwrap();
    assert_eq!(
        flags.0,
        vec![
            0,
            LINE_FLAG_CONTINUATION,
            LINE_FLAG_CONTINUATION | LINE_FLAG_FINAL,
            LINE_FLAG_FINAL
        ]
    );
}

#[test]
fn output_flushes_at_three_quarters_and_streams() {
    let data = lines_of(20_000, &"x".repeat(99));
    let run = run_bytes(&config(&["x"]), &data);
    let stats = run.stats();
    assert_eq!(stats.matched_lines, 20_000);
    assert!(
        run.collector.flushes >= 2,
        "flushes: {}",
        run.collector.flushes
    );
    assert_eq!(run.collector.finished, 1);
    assert_eq!(run.collector.written.len(), 20_000 * 100 + "<end>".len());
    assert_eq!(
        stats.bytes_printed, 0,
        "printers count the bytes they write"
    );
}

#[test]
fn a_closed_pipe_aborts_cleanly() {
    let data = lines_of(20_000, &"x".repeat(99));
    let (engine, mut context) = worker(&config(&["x"]));
    let cfg = config(&["x"]);
    let runner = SearchRunner::new(&cfg, &engine).unwrap();
    let target = neog_common::SearchTarget::explicit(std::path::Path::new("x"));
    let mut cursor = io::Cursor::new(data);
    let mut input = neog_search::ReaderInput {
        target: &target,
        reader: &mut cursor,
    };
    let mut recorder = Recorder::default();
    let mut collector = crate::support::Collector {
        fail_after_flushes: Some(0),
        ..Default::default()
    };
    let result = context.search_reader(&runner, &mut input, &mut recorder, &mut collector);
    assert!(matches!(result, Err(SearchError::BrokenPipe)));
    assert!(result.unwrap_err().is_broken_pipe());
    assert_eq!(collector.finished, 0);
}

#[test]
fn a_read_error_releases_the_sink_and_reports() {
    struct Fails(bool);
    impl Read for Fails {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0 {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            self.0 = true;
            buf[..4].copy_from_slice(b"x\ny\n");
            Ok(4)
        }
    }
    let cfg = config(&["x"]);
    let (engine, mut context) = worker(&cfg);
    let runner = SearchRunner::new(&cfg, &engine).unwrap();
    let target = neog_common::SearchTarget::explicit(std::path::Path::new("x"));
    let mut reader = Fails(false);
    let mut input = neog_search::ReaderInput {
        target: &target,
        reader: &mut reader,
    };
    let mut recorder = Recorder::default();
    let mut collector = crate::support::Collector::default();
    let result = context.search_reader(&runner, &mut input, &mut recorder, &mut collector);
    assert!(matches!(result, Err(SearchError::Read(_))));
    assert_eq!(collector.finished, 1);
}

#[test]
fn an_unknown_encoding_is_rejected_up_front() {
    let mut cfg = config(&["x"]);
    cfg.encoding = neog_common::EncodingMode::Named("not-a-codec".to_owned());
    let (engine, _) = worker(&cfg);
    let error = SearchRunner::new(&cfg, &engine).unwrap_err();
    assert!(matches!(error, SearchError::UnknownEncoding(label) if label == "not-a-codec"));
}

#[test]
fn quit_stops_at_the_first_nul_and_reports_the_offset() {
    let mut data = lines_of(3000, "needle line padding padding padding");
    data[100_000] = 0;
    let run = run_implicit(&config(&["needle"]), &data);
    let (binary, stats) = run.recorder.end.unwrap();
    assert_eq!(binary, Some(100_000));
    assert!(
        stats.matched_lines > 0 && stats.matched_lines < 3000,
        "{}",
        stats.matched_lines
    );
    assert!(run.recorder.binary_detected.is_none());
}

#[test]
fn a_nul_in_the_first_window_silences_a_quit_search() {
    let mut data = lines_of(10, "needle");
    data[20] = 0;
    let run = run_implicit(&config(&["needle"]), &data);
    assert_eq!(run.stats().matched_lines, 0);
    assert_eq!(run.recorder.end.unwrap().0, Some(20));
}

#[test]
fn convert_tells_the_printer_before_any_match_of_the_window() {
    let mut cfg = config(&["foo"]);
    cfg.need_line_numbers = false;
    let run = run_bytes(&cfg, b"foo one\nfoo two\0three\nfoo four\n");
    assert_eq!(run.recorder.binary_detected, Some(15));
    assert_eq!(run.recorder.end.unwrap().0, Some(15));
    assert_eq!(run.stats().matched_lines, 3);
}

#[test]
fn a_printer_that_stops_after_binary_sees_one_match() {
    let cfg = config(&["foo"]);
    let recorder = Recorder {
        stop_after_binary: true,
        ..Recorder::default()
    };
    let run = run_with(&cfg, b"xx\nfoo\0bar\nfoo\n", false, recorder);
    assert_eq!(run.stats().matched_lines, 1);
    assert!(
        run.recorder.shown.is_empty(),
        "no raw line is written after the NUL"
    );
    assert_eq!(run.recorder.end.unwrap().0, Some(6));
}

#[test]
fn text_mode_and_null_data_never_sniff() {
    let mut cfg = config(&["foo"]);
    cfg.binary_mode = neog_common::BinaryMode::Text;
    let run = run_implicit(&cfg, b"foo\0\nfoo\n");
    assert_eq!(run.stats().matched_lines, 2);
    assert!(run.recorder.end.unwrap().0.is_none());
    let mut null_data = config(&["foo"]);
    null_data.null_data = true;
    let run = run_implicit(&null_data, b"foo\0bar\0foo");
    assert_eq!(run.stats().matched_lines, 2);
}

#[test]
fn captures_fill_line_relative_group_slots() {
    let mut cfg = config(&[r"(?P<word>[a-z]+)-(\d+)"]);
    cfg.need_captures = true;
    let run = run_bytes(&cfg, b"xx abc-42 de-7\n");
    assert_eq!(run.recorder.shown[0].spans, vec![(3, 9), (10, 14)]);
    assert_eq!(
        run.recorder.captures,
        vec![
            vec![Some((3, 9)), Some((3, 6)), Some((7, 9))],
            vec![Some((10, 14)), Some((10, 12)), Some((13, 14))],
        ]
    );
}

#[test]
fn a_worker_is_reusable_across_files() {
    let cfg = config(&["x"]);
    let (engine, mut context) = worker(&cfg);
    let runner = SearchRunner::new(&cfg, &engine).unwrap();
    for round in 0..3 {
        let target = neog_common::SearchTarget::explicit(std::path::Path::new("x"));
        let mut cursor = io::Cursor::new(b"a\nx\nx\n".to_vec());
        let mut input = neog_search::ReaderInput {
            target: &target,
            reader: &mut cursor,
        };
        let mut recorder = Recorder::default();
        let mut collector = crate::support::Collector::default();
        let stats = context
            .search_reader(&runner, &mut input, &mut recorder, &mut collector)
            .unwrap();
        assert_eq!(stats.matched_lines, 2, "round {round}");
        assert_eq!(collector.written, b"x\nx\n<end>");
    }
}

#[test]
fn invert_bulk_copies_gaps_and_ends_the_last_line() {
    let mut cfg = config(&["x"]);
    cfg.invert_match = true;
    cfg.fast_path = SearchFastPath::InvertBulk;
    cfg.need_line_numbers = false;
    let run = run_bytes(&cfg, b"a\nx\nb\nc\nx\nlast");
    assert_eq!(run.collector.written, b"a\nb\nc\nlast\n<end>");
    assert_eq!(run.stats().matched_lines, 4);
    assert_eq!(
        run.stats().bytes_printed,
        11,
        "no printer sees the bulk copy"
    );
    assert_eq!(
        run.recorder.fused_calls, 0,
        "the bulk path never calls write_match_line"
    );
    let mut crlf = cfg.clone();
    crlf.crlf = true;
    let run = run_bytes(&crlf, b"a\r\nx\r\nlast");
    assert_eq!(run.collector.written, b"a\r\nlast\r\n<end>");
}

#[test]
fn a_multiline_match_is_one_block_record() {
    let mut cfg: SearchConfig = config(&["b\\nc"]);
    cfg.multiline = true;
    let run = run_bytes(&cfg, b"a\nb\nc\nd\n");
    assert_eq!(run.rendered(), "2:b\nc\n");
    assert_eq!(
        run.recorder.shown.len(),
        1,
        "one record for the whole block"
    );
    let block = &run.recorder.shown[0];
    assert_eq!(
        (block.number, block.abs, block.spans.clone()),
        (Some(2), 2, vec![(0, 3)])
    );
    assert_eq!(block.kind, LineKind::Match);
    let stats = run.stats();
    assert_eq!((stats.matched_lines, stats.matches), (2, 1));
    assert_eq!(
        stats.counted_lines(),
        1,
        "`-c` counts the match, not its lines"
    );
}

#[test]
fn a_multiline_pattern_that_stays_on_a_line_counts_lines_for_c() {
    let mut cfg: SearchConfig = config(&["o"]);
    cfg.multiline = true;
    let run = run_bytes(&cfg, b"foo\nbar\n");
    let stats = run.stats();
    assert_eq!(
        (stats.matched_lines, stats.matches, stats.counted_lines()),
        (1, 2, 1)
    );
}

#[test]
fn line_numbers_continue_after_a_block() {
    let mut cfg: SearchConfig = config(&["b\\nc"]);
    cfg.multiline = true;
    let run = run_bytes(&cfg, b"a\nb\nc\nd\nb\nc\n");
    assert_eq!(run.rendered(), "2:b\nc\n5:b\nc\n");
}

#[test]
fn bitap_and_dfa_engines_report_the_same_lines_and_spans_as_the_regex_engine() {
    let data = b"ok\nERR123 and ERR45\nERR9999\nTODO then FIXME\nnothing\nxTODO\n";
    let bitap = run_bytes(&config(&["ERR[0-9]{3}"]), data);
    assert_eq!(bitap.rendered(), "2:ERR123 and ERR45\n3:ERR9999\n");
    let spans: Vec<_> = bitap
        .recorder
        .shown
        .iter()
        .map(|l| l.spans.clone())
        .collect();
    assert_eq!(spans, vec![vec![(0, 6)], vec![(0, 6)]]);
    let dfa = run_bytes(&config(&["TODO|FIXME"]), data);
    assert_eq!(dfa.rendered(), "4:TODO then FIXME\n6:xTODO\n");
    let spans: Vec<_> = dfa.recorder.shown.iter().map(|l| l.spans.clone()).collect();
    assert_eq!(spans, vec![vec![(0, 4), (10, 15)], vec![(1, 5)]]);
    assert_eq!(
        run_bytes(&config(&["\\);$"]), data).stats().matched_lines,
        0
    );
}

/// A reader of `total` bytes that are `fill` but for one NUL at `nul_at` and an `a` at byte
/// 1,000, made as they are read. It counts the bytes it gave out.
struct Counted {
    total: usize,
    nul_at: usize,
    fill: u8,
    given: std::rc::Rc<std::cell::Cell<usize>>,
}

impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let at = self.given.get();
        let count = buf.len().min(self.total - at);
        for (index, byte) in buf[..count].iter_mut().enumerate() {
            *byte = match at + index {
                position if position == self.nul_at => 0,
                1_000 => b'a',
                _ => self.fill,
            };
        }
        self.given.set(at + count);
        Ok(count)
    }
}

/// Searches a counted reader as a walked file, or as an explicit one, and returns the bytes
/// the search read and its counters.
fn search_counted(counted: Counted, implicit: bool) -> (usize, neog_common::FileStats) {
    let given = counted.given.clone();
    let cfg = config(&["a"]);
    let (engine, mut context) = worker(&cfg);
    let runner = SearchRunner::new(&cfg, &engine).unwrap();
    let path = std::path::Path::new("input.bin");
    let target = if implicit {
        neog_common::SearchTarget::walked(path, None)
    } else {
        neog_common::SearchTarget::explicit(path)
    };
    let mut reader = counted;
    let mut input = neog_search::ReaderInput {
        target: &target,
        reader: &mut reader,
    };
    let mut recorder = Recorder::default();
    let mut collector = crate::support::Collector::default();
    let stats = context
        .search_reader(&runner, &mut input, &mut recorder, &mut collector)
        .unwrap();
    (given.get(), stats)
}

fn counted(nul_at: usize, fill: u8) -> Counted {
    Counted {
        total: 16 << 20,
        nul_at,
        fill,
        given: std::rc::Rc::default(),
    }
}

#[test]
fn binary_data_without_a_line_terminator_is_not_read_to_its_end() {
    // 16 MiB of NUL bytes: the first read holds one.
    let (read, stats) = search_counted(counted(0, 0), true);
    assert!(read <= 1 << 20, "read {read} bytes");
    assert_eq!(stats.matched_lines, 0);
    // 16 MiB of text, a NUL at 3 MiB, and no terminator: the read that holds the NUL ends it.
    let (read, stats) = search_counted(counted(3 << 20, b'b'), true);
    assert!((3 << 20..=6 << 20).contains(&read), "read {read} bytes");
    assert_eq!(stats.matched_lines, 0, "the partial line is not searched");
}

#[test]
fn binary_data_without_a_line_terminator_is_read_on_when_nul_is_converted() {
    let (read, stats) = search_counted(counted(3 << 20, b'b'), false);
    assert_eq!(read, 16 << 20);
    assert_eq!(stats.matched_lines, 1);
}
