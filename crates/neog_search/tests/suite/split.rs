//! A regular file of 2 MiB or more can be searched in line-aligned chunks on several threads.
//! Every case searches the same file twice, with one thread and with six, and requires the two
//! runs to tell the printer exactly the same things. Cases the chunk search must not take
//! check that it stayed out.

use std::path::PathBuf;

use neog_common::{BinaryMode, SearchConfig, SearchFastPath};

use crate::support::{Plain, Recorder, Run, config, run_file_threads, scratch};

const CHUNK: usize = 256 * 1024;
const THREADS: usize = 6;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// Lines of mixed length, a needle in about one in forty, up to `size` bytes.
fn corpus(size: usize, terminator: &[u8]) -> Vec<u8> {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut data = Vec::with_capacity(size + 512);
    while data.len() < size {
        let roll = rng.next();
        let len = usize::try_from(roll % 120).unwrap_or(0);
        data.extend((0..len).map(|i| b'a' + u8::try_from((roll >> (i % 40)) % 23).unwrap_or(0)));
        if roll.is_multiple_of(40) {
            data.extend_from_slice(b" needle-xyz ");
        }
        if roll.is_multiple_of(97) {
            data.extend_from_slice(b" needle needle");
        }
        data.extend_from_slice(terminator);
    }
    data
}

fn big() -> Vec<u8> {
    corpus(3 * 1024 * 1024 + 4099, b"\n")
}

fn write(name: &str, data: &[u8]) -> PathBuf {
    let path = scratch("split").join(name);
    std::fs::write(&path, data).expect("write corpus");
    path
}

/// What the printer was told, apart from how long the search took.
#[derive(PartialEq, Eq, Debug)]
struct Outcome {
    counts: [u64; 5],
    binary_detected: Option<u64>,
    binary_offset: Option<u64>,
    calls: (usize, usize),
    lines: usize,
}

fn outcome(run: &Run) -> Outcome {
    let stats = run.stats();
    Outcome {
        counts: [
            stats.matched_lines,
            stats.matches,
            stats.bytes_searched,
            stats.searches_with_match,
            stats.bytes_printed,
        ],
        binary_detected: run.recorder.binary_detected,
        binary_offset: run.recorder.end.as_ref().and_then(|end| end.0),
        calls: (run.recorder.fused_calls, run.recorder.batch_calls),
        lines: run.recorder.shown.len(),
    }
}

/// Searches `path` with one thread and with `THREADS`, asserts they agree, and returns how
/// many files the second run searched in chunks.
fn agree(cfg: &SearchConfig, path: &PathBuf, implicit: bool, recorder: fn() -> Recorder) -> u64 {
    let one = run_file_threads(cfg, path, implicit, (1, recorder()));
    let many = run_file_threads(cfg, path, implicit, (THREADS, recorder()));
    assert_eq!(one.split_files, 0, "one thread never splits");
    assert_eq!(outcome(&one), outcome(&many), "{path:?}");
    let (a, b) = (&one.recorder.shown, &many.recorder.shown);
    if let Some(at) = a.iter().zip(b).position(|(x, y)| x != y) {
        panic!("{path:?}: line {at} differs:\n{:?}\n{:?}", a[at], b[at]);
    }
    assert_eq!(one.recorder.captures, many.recorder.captures, "{path:?}");
    let (x, y) = (&one.collector.written, &many.collector.written);
    let first = x.iter().zip(y).position(|(p, q)| p != q);
    assert!(
        x == y,
        "{path:?}: output of {} and {} bytes differs at {first:?}",
        x.len(),
        y.len()
    );
    many.split_files
}

fn plain() -> Recorder {
    Recorder::default()
}

#[test]
fn lines_and_line_numbers_agree() {
    let path = write("lines", &big());
    assert_eq!(agree(&config(&["needle"]), &path, false, plain), 1);
    let mut unnumbered = config(&["needle"]);
    unnumbered.need_line_numbers = false;
    assert_eq!(agree(&unnumbered, &path, false, plain), 1);
    assert_eq!(
        agree(&config(&["[a-c]{6}x+ needle|zzzz"]), &path, true, plain),
        1
    );
    assert_eq!(agree(&config(&["needle", "xyz"]), &path, false, plain), 1);
}

#[test]
fn summary_loops_agree() {
    let path = write("summary", &big());
    for (fast, expected) in [
        (SearchFastPath::CountLines, 1),
        (SearchFastPath::CountMatches, 1),
        // The first match sends `-l` back to the sequential loop, which reports where it
        // stopped.
        (SearchFastPath::Exists, 0),
    ] {
        let mut cfg = config(&["needle"]);
        cfg.fast_path = fast;
        assert_eq!(agree(&cfg, &path, false, plain), expected, "{fast:?}");
    }
}

#[test]
fn an_existence_search_with_no_match_is_split() {
    let path = write("exists-none", &big());
    let mut cfg = config(&["needle-absent"]);
    cfg.fast_path = SearchFastPath::Exists;
    assert_eq!(agree(&cfg, &path, false, plain), 1);
    let quitting = || Recorder {
        quit_after_first: true,
        ..Recorder::default()
    };
    assert_eq!(
        agree(&config(&["needle-absent"]), &path, false, quitting),
        1
    );
    assert_eq!(agree(&config(&["needle"]), &path, false, quitting), 0);
}

#[test]
fn inverted_searches_agree() {
    let path = write("invert", &big());
    let mut cfg = config(&["needle"]);
    cfg.invert_match = true;
    assert_eq!(agree(&cfg, &path, false, plain), 1);
    cfg.fast_path = SearchFastPath::InvertBulk;
    cfg.need_line_numbers = false;
    assert_eq!(agree(&cfg, &path, false, plain), 1);
    let mut counting = config(&["needle"]);
    counting.invert_match = true;
    counting.fast_path = SearchFastPath::CountLines;
    assert_eq!(agree(&counting, &path, false, plain), 1);
}

#[test]
fn empty_matches_agree() {
    let path = write("empty", &big());
    for pattern in ["^", "$", "\\b", "a*", "^$", "x*y?"] {
        assert_eq!(
            agree(&config(&[pattern]), &path, false, plain),
            1,
            "{pattern}"
        );
        let mut inverted = config(&[pattern]);
        inverted.invert_match = true;
        assert_eq!(agree(&inverted, &path, false, plain), 1, "-v {pattern}");
    }
}

#[test]
fn a_missing_final_terminator_agrees() {
    let mut data = big();
    data.extend_from_slice(b"needle at the very end");
    let path = write("unterminated", &data);
    assert_eq!(agree(&config(&["needle"]), &path, false, plain), 1);
    assert_eq!(agree(&config(&["end$"]), &path, false, plain), 1);
    let mut inverted = config(&["needle"]);
    inverted.invert_match = true;
    inverted.fast_path = SearchFastPath::InvertBulk;
    assert_eq!(agree(&inverted, &path, false, plain), 1);
    let counting = || Recorder {
        counts_empty_end: true,
        ..Recorder::default()
    };
    assert_eq!(agree(&config(&["x*"]), &path, false, counting), 1);
}

#[test]
fn crlf_that_straddles_a_chunk_edge_stays_whole() {
    // The first line is 129 bytes and the rest 128, so the `\r` of a line sits on the last
    // byte of a chunk's range and its `\n` on the first byte of the next.
    let mut data = vec![b'a'; 127];
    data.extend_from_slice(b"\r\n");
    while data.len() < 3 * 1024 * 1024 {
        let at = data.len();
        data.extend(std::iter::repeat_n(b'b', 124));
        if at % 4096 == 129 {
            data.extend_from_slice(b"ne");
        } else {
            data.extend_from_slice(b"  ");
        }
        data.extend_from_slice(b"\r\n");
    }
    assert_eq!(data[CHUNK - 1], b'\r');
    assert_eq!(data[CHUNK], b'\n');
    let path = write("crlf-edge", &data);
    for pattern in ["ne", "ne$", "^b+ne", "a$"] {
        let mut cfg = config(&[pattern]);
        cfg.crlf = true;
        assert_eq!(agree(&cfg, &path, false, plain), 1, "--crlf {pattern}");
        cfg.crlf = false;
        assert_eq!(agree(&cfg, &path, false, plain), 1, "{pattern}");
    }
}

#[test]
fn long_lines_are_never_cut() {
    let mut data = corpus(700_000, b"\n");
    let at = data.len();
    data.extend(std::iter::repeat_n(b'x', 1024 * 1024 + 5));
    data.extend_from_slice(b" needle in a line of a MiB\n");
    data.extend_from_slice(&corpus(500_000, b"\n"));
    data.extend(std::iter::repeat_n(b'y', 3 * CHUNK + 11));
    data.extend_from_slice(b"\nneedle\n");
    data.extend_from_slice(&corpus(900_000, b"\n"));
    assert!(data.len() > 2 * 1024 * 1024 && at > 0);
    let path = write("long-lines", &data);
    assert_eq!(agree(&config(&["needle"]), &path, false, plain), 1);
    assert_eq!(agree(&config(&["^x+ needle|^y+$"]), &path, false, plain), 1);
    let mut counting = config(&["needle"]);
    counting.fast_path = SearchFastPath::CountMatches;
    assert_eq!(agree(&counting, &path, false, plain), 1);
}

/// A chunk reads past its range in steps that start small and double, so a line that ends at
/// the edge of a step, or one byte either side of it, must come out whole.
#[test]
fn a_line_that_ends_at_the_edge_of_a_tail_read_stays_whole() {
    let edge = 3 * CHUNK;
    let steps = [
        0, 1, 4094, 4095, 4096, 4097, 12287, 12288, 12289, 28671, 28672, 28673,
    ];
    for ends_at in steps {
        let mut data = corpus(edge - 40, b"\n");
        data.truncate(edge - 40);
        data.push(b'\n');
        data.extend_from_slice(b"needle ");
        let wanted = edge + ends_at;
        data.resize(wanted, b'z');
        data.push(b'\n');
        data.extend_from_slice(&corpus(2 * 1024 * 1024, b"\n"));
        let path = write(&format!("tail-edge-{ends_at}"), &data);
        let what = format!("the line ends {ends_at} bytes past the chunk edge");
        assert_eq!(
            agree(&config(&["needle"]), &path, false, plain),
            1,
            "{what}"
        );
        let mut counting = config(&["needle"]);
        counting.fast_path = SearchFastPath::CountMatches;
        assert_eq!(agree(&counting, &path, false, plain), 1, "{what}");
    }
}

#[test]
fn a_file_of_one_line_agrees() {
    let mut data = vec![b'q'; 3 * 1024 * 1024];
    data.extend_from_slice(b" needle");
    let path = write("one-line", &data);
    assert_eq!(agree(&config(&["needle"]), &path, false, plain), 1);
    data.push(b'\n');
    let path = write("one-line-terminated", &data);
    assert_eq!(agree(&config(&["needle"]), &path, false, plain), 1);
}

#[test]
fn a_nul_anywhere_agrees_in_every_binary_mode() {
    let clean = big();
    let edge = 3 * CHUNK;
    let places = [
        ("chunk0", 100),
        ("chunk1", CHUNK + 4000),
        ("chunk3", 3 * CHUNK + 17),
        ("edge", edge - 1),
        ("edge2", edge),
        ("last", clean.len() - 2),
    ];
    for (name, at) in places {
        let mut data = clean.clone();
        data[at] = 0;
        let path = write(&format!("nul-{name}"), &data);
        for (mode, implicit) in [
            (BinaryMode::Quit, true),
            (BinaryMode::Convert, false),
            (BinaryMode::Text, false),
        ] {
            for fast in [
                SearchFastPath::General,
                SearchFastPath::CountLines,
                SearchFastPath::CountMatches,
            ] {
                let mut cfg = config(&["needle"]);
                cfg.binary_mode = mode;
                cfg.fast_path = fast;
                agree(&cfg, &path, implicit, plain);
            }
        }
    }
}

#[test]
fn a_nul_after_a_match_agrees() {
    let mut data = big();
    let first = data
        .windows(6)
        .position(|window| window == b"needle")
        .expect("a needle");
    let after = 2 * CHUNK + 1000;
    assert!(first < after);
    data[after] = 0;
    let path = write("nul-after-match", &data);
    for (mode, implicit) in [(BinaryMode::Quit, true), (BinaryMode::Convert, false)] {
        let mut cfg = config(&["needle"]);
        cfg.binary_mode = mode;
        let stopping = || Recorder {
            stop_after_binary: true,
            ..Recorder::default()
        };
        agree(&cfg, &path, implicit, plain);
        agree(&cfg, &path, implicit, stopping);
    }
}

#[test]
fn null_data_mode_agrees() {
    let data = corpus(3 * 1024 * 1024, b"\0");
    let path = write("null-data", &data);
    let mut cfg = config(&["needle"]);
    cfg.null_data = true;
    assert_eq!(agree(&cfg, &path, true, plain), 1);
}

#[test]
fn captures_and_spans_agree() {
    let path = write("captures", &big());
    let mut cfg = config(&["(ne)(e)?(dle)"]);
    cfg.need_captures = true;
    assert_eq!(agree(&cfg, &path, false, plain), 1);
    let ignoring = || Recorder {
        ignores_spans: true,
        ..Recorder::default()
    };
    assert_eq!(agree(&config(&["needle"]), &path, false, ignoring), 1);
}

#[test]
fn a_line_with_more_than_a_slab_of_matches_agrees() {
    let mut data = big();
    data.extend(std::iter::repeat_n(b'a', 20_000));
    data.push(b'\n');
    data.extend_from_slice(&corpus(1_000_000, b"\n"));
    let path = write("many-matches", &data);
    assert_eq!(agree(&config(&["a"]), &path, false, plain), 1);
    let mut cfg = config(&["(a)"]);
    cfg.need_captures = true;
    assert_eq!(agree(&cfg, &path, false, plain), 1);
}

#[test]
fn settings_that_depend_on_earlier_lines_are_not_split() {
    let path = write("sequential-only", &big());
    let cases: [fn(&mut SearchConfig); 7] = [
        |cfg| cfg.context.after = 2,
        |cfg| cfg.context.before = 2,
        |cfg| cfg.max_count = Some(5),
        |cfg| cfg.multiline = true,
        |cfg| cfg.passthru = true,
        |cfg| cfg.stop_on_nonmatch = true,
        |cfg| cfg.max_bytes = Some(1 << 40),
    ];
    for (index, tweak) in cases.into_iter().enumerate() {
        let mut cfg = config(&["needle"]);
        tweak(&mut cfg);
        assert_eq!(agree(&cfg, &path, false, plain), 0, "case {index}");
    }
}

#[test]
fn small_files_and_decoded_files_are_not_split() {
    let mut tail = corpus(2 * 1024 * 1024, b"\n");
    tail.truncate(2 * 1024 * 1024 - 1);
    let small = write("small", &tail);
    assert_eq!(agree(&config(&["needle"]), &small, false, plain), 0);
    let mut bom = b"\xEF\xBB\xBF".to_vec();
    bom.extend_from_slice(&big());
    let path = write("bom", &bom);
    let mut auto = config(&["needle"]);
    auto.encoding = neog_common::EncodingMode::Auto;
    assert_eq!(agree(&auto, &path, false, plain), 0);
    let mut latin = config(&["needle"]);
    latin.encoding = neog_common::EncodingMode::Named("latin1".to_owned());
    assert_eq!(agree(&latin, &path, false, plain), 0);
    let mut none = config(&["needle"]);
    none.encoding = neog_common::EncodingMode::None;
    assert_eq!(agree(&none, &path, false, plain), 1);
}

#[test]
fn a_closed_output_stops_every_thread() {
    let path = write("broken-pipe", &big());
    let cfg = config(&["a"]);
    let mut recorder = Recorder::default();
    let (engine, mut context) = crate::support::worker(&cfg);
    let mut runner = neog_search::SearchRunner::new(&cfg, &engine).expect("runner");
    runner.set_file_threads(THREADS);
    runner.set_split_probe(false);
    let mut collector = crate::support::Collector {
        fail_after_flushes: Some(1),
        ..crate::support::Collector::default()
    };
    let target = neog_common::SearchTarget::explicit(&path);
    let result = context.search_target(&runner, target, &mut recorder, &mut collector);
    assert!(matches!(result, Err(neog_search::SearchError::BrokenPipe)));
}

/// `rg 16.0.0` is the reference for what the sequential loop prints, so the chunk search is
/// checked against it directly, not only against the loop.
#[test]
fn a_chunked_file_matches_rg() {
    if !crate::support::oracle::available() {
        eprintln!("rg 16.0.0 not on PATH: the chunk search is not compared with it");
        return;
    }
    let data = big();
    let mut with_nul = data.clone();
    with_nul[CHUNK + 5] = 0;
    let sets: [&[&str]; 9] = [
        &["-e", "needle"],
        &["-e", "needle", "-e", "xyz"],
        &["-v", "-e", "needle"],
        &["-i", "-e", "NEEDLE"],
        &["-e", "a*"],
        &["-e", "^"],
        &["-e", "$"],
        &["-w", "-e", "needle"],
        &["-x", "-e", "needle"],
    ];
    for (index, args) in sets.iter().enumerate() {
        for (name, bytes, implicit) in [("clean", &data, false), ("nul", &with_nul, true)] {
            let label = format!("rg-{index}-{name}");
            let failure =
                crate::differential::diff_threads(&label, args, bytes, (implicit, THREADS));
            assert!(failure.is_none(), "{}", failure.unwrap_or_default());
        }
    }
}

#[test]
fn the_probe_never_changes_what_is_printed() {
    let path = write("probe", &big());
    for pattern in ["needle-xyz", "[a-m]{3}e+dle|zq.*x"] {
        let cfg = config(&[pattern]);
        let (engine, mut context) = crate::support::worker(&cfg);
        let mut printed = Vec::new();
        for (threads, probe) in [(1, true), (THREADS, true), (THREADS, false)] {
            let mut runner = neog_search::SearchRunner::new(&cfg, &engine).expect("runner");
            runner.set_file_threads(threads);
            runner.set_split_probe(probe);
            let mut recorder = Recorder::default();
            let mut collector = crate::support::Collector::default();
            let target = neog_common::SearchTarget::explicit(&path);
            context
                .search_target(&runner, target, &mut recorder, &mut collector)
                .expect("search");
            printed.push(collector.written);
        }
        assert!(
            printed[0] == printed[1] && printed[1] == printed[2],
            "{pattern}"
        );
    }
}

/// With the probe on, a literal search of a file below 8 MiB runs in place, since it reads at
/// the speed of the file. The same search with the probe off is split.
#[test]
fn a_literal_search_of_a_mid_size_file_is_not_split_by_the_probe() {
    let path = write("literal-mid", &big());
    for pattern in ["needle", "NEEDLE-XYZ"] {
        let mut cfg = config(&[pattern]);
        if pattern.starts_with("NEEDLE") {
            cfg.case_mode = neog_common::CaseMode::Insensitive;
        }
        let (engine, mut context) = crate::support::worker(&cfg);
        for (probe, expected) in [(true, 0), (false, 1)] {
            let mut runner = neog_search::SearchRunner::new(&cfg, &engine).expect("runner");
            runner.set_file_threads(THREADS);
            runner.set_split_probe(probe);
            let mut recorder = Recorder::default();
            let mut collector = crate::support::Collector::default();
            let target = neog_common::SearchTarget::explicit(&path);
            context
                .search_target(&runner, target, &mut recorder, &mut collector)
                .expect("search");
            assert_eq!(runner.split_files(), expected, "{pattern} probe={probe}");
        }
    }
}

/// With the probe on, a regex search of a file of 4 MiB or more is split without timing the
/// pattern, because threads finish sooner than one thread for every pattern measured. The
/// search must print what the sequential loop prints, and a search of a smaller file is left
/// to the probe's timing, so it can go either way.
#[test]
fn a_regex_search_of_a_big_file_is_split_whatever_the_probe_says() {
    let path = write("regex-big", &corpus(5 * 1024 * 1024 + 11, b"\n"));
    for pattern in ["needle-[a-z]+", "[a-m]{3}e+dle|zq.*x", "^[a-c]+$"] {
        let cfg = config(&[pattern]);
        let (engine, mut context) = crate::support::worker(&cfg);
        let mut printed = Vec::new();
        for threads in [1, THREADS] {
            let mut runner = neog_search::SearchRunner::new(&cfg, &engine).expect("runner");
            runner.set_file_threads(threads);
            let mut recorder = Recorder::default();
            let mut collector = crate::support::Collector::default();
            let target = neog_common::SearchTarget::explicit(&path);
            context
                .search_target(&runner, target, &mut recorder, &mut collector)
                .expect("search");
            let expected = u64::from(threads > 1);
            assert_eq!(
                runner.split_files(),
                expected,
                "{pattern} threads={threads}"
            );
            printed.push(collector.written);
        }
        assert!(!printed[0].is_empty(), "{pattern} matches something");
        assert!(printed[0] == printed[1], "{pattern}");
    }
}

/// A printer that writes plain lines, with `prefix` in front.
fn plain_with(prefix: &str, crlf: bool, term_byte: u8) -> Recorder {
    let terminator: &[u8] = if crlf { b"\r\n" } else { b"\n" };
    let terminator = if term_byte == 0 {
        vec![0]
    } else {
        terminator.to_vec()
    };
    Recorder {
        plain: Some(Plain {
            prefix: prefix.as_bytes().to_vec(),
            term_byte,
            terminator,
        }),
        ..Recorder::default()
    }
}

fn plain_bare() -> Recorder {
    plain_with("", false, b'\n')
}

fn plain_named() -> Recorder {
    plain_with("dir/f.txt:", false, b'\n')
}

/// A path in front of every line, long enough that a chunk of short lines would write many
/// times its size.
const LONG_PREFIX: &str = "a/directory/of/some/depth/with/a/long/name/in/it/and/a/file/name.txt:";

/// Bytes `end_file` of the test printer appends after the lines.
const END_MARK: usize = 5;

/// Searches `path` with one thread and with `THREADS` and requires the same bytes. When the
/// workers wrote the lines, the printer must not have been called for them, and must have
/// been told how many bytes that was. Returns how many files the second run split.
fn direct_agrees(
    cfg: &SearchConfig,
    path: &PathBuf,
    implicit: bool,
    recorder: fn() -> Recorder,
) -> u64 {
    let one = run_file_threads(cfg, path, implicit, (1, recorder()));
    let many = run_file_threads(cfg, path, implicit, (THREADS, recorder()));
    assert_eq!(one.split_files, 0, "one thread never splits");
    let (x, y) = (&one.collector.written, &many.collector.written);
    let first = x.iter().zip(y).position(|(p, q)| p != q);
    assert!(
        x == y,
        "{path:?}: output of {} and {} bytes differs at {first:?}",
        x.len(),
        y.len()
    );
    assert_eq!(
        outcome(&one).counts[..4],
        outcome(&many).counts[..4],
        "{path:?}"
    );
    if many.split_files == 1 && many.recorder.plain.is_some() && !cfg.invert_match {
        assert_eq!(
            many.recorder.fused_calls, 0,
            "the printer is not called for lines"
        );
        let written = y.len() - END_MARK;
        assert_eq!(many.recorder.accounted, written as u64, "{path:?}");
    } else if many.split_files == 0 {
        assert_eq!(
            many.recorder.accounted, 0,
            "a declined search tells nothing"
        );
        assert_eq!(many.recorder.fused_calls, one.recorder.fused_calls);
        assert_eq!(many.recorder.shown, one.recorder.shown);
    }
    many.split_files
}

#[test]
fn lines_written_by_the_workers_are_the_printers_bytes() {
    let clean = big();
    let path = write("direct-lf", &clean);
    for recorder in [plain_bare, plain_named] {
        assert_eq!(
            direct_agrees(&config(&["needle"]), &path, false, recorder),
            1
        );
        let mut inverted = config(&["needle"]);
        inverted.invert_match = true;
        inverted.fast_path = SearchFastPath::InvertBulk;
        assert_eq!(direct_agrees(&inverted, &path, false, recorder), 1);
        inverted.fast_path = SearchFastPath::General;
        assert_eq!(direct_agrees(&inverted, &path, false, recorder), 1);
    }
    let mut unterminated = clean.clone();
    unterminated.truncate(unterminated.len() - 1);
    let path = write("direct-unterminated", &unterminated);
    assert_eq!(
        direct_agrees(&config(&["needle"]), &path, false, plain_named),
        1
    );
    assert_eq!(
        direct_agrees(&config(&["a*"]), &path, false, plain_named),
        1
    );
}

#[test]
fn crlf_and_null_data_lines_written_by_the_workers_agree() {
    // Some lines end in CRLF and some in a bare LF, as mixed input does, and the last line
    // has no terminator: the writer adds `\r\n` only where the printer would.
    let mut data = Vec::new();
    for (index, line) in corpus(3 * 1024 * 1024, b"\n")
        .split_inclusive(|&byte| byte == b'\n')
        .enumerate()
    {
        data.extend_from_slice(&line[..line.len() - 1]);
        data.extend_from_slice(if index % 7 == 0 { b"\n" } else { b"\r\n" });
    }
    data.truncate(data.len() - 1);
    let path = write("direct-crlf", &data);
    let mut cfg = config(&["needle"]);
    cfg.crlf = true;
    let recorder: fn() -> Recorder = || plain_with("dir/f.txt:", true, b'\n');
    assert_eq!(direct_agrees(&cfg, &path, false, recorder), 1);
    let nul_terminated = corpus(3 * 1024 * 1024, b"\0");
    let path = write("direct-null-data", &nul_terminated);
    let mut cfg = config(&["needle"]);
    cfg.null_data = true;
    assert_eq!(
        direct_agrees(&cfg, &path, true, || plain_with("", false, 0)),
        1
    );
}

#[test]
fn a_nul_with_staged_output_sends_the_file_to_the_sequential_loop() {
    let clean = big();
    let places = [
        ("first", 100),
        ("middle", 4 * CHUNK + 7000),
        ("edge", 3 * CHUNK),
        ("last", clean.len() - 2),
    ];
    for (name, at) in places {
        let mut data = clean.clone();
        data[at] = 0;
        let path = write(&format!("staged-nul-{name}"), &data);
        for (mode, implicit) in [(BinaryMode::Quit, true), (BinaryMode::Convert, false)] {
            let mut cfg = config(&["needle"]);
            cfg.binary_mode = mode;
            assert_eq!(
                direct_agrees(&cfg, &path, implicit, plain_named),
                0,
                "{name}"
            );
            let stopping = || Recorder {
                stop_after_binary: true,
                ..plain_named()
            };
            assert_eq!(direct_agrees(&cfg, &path, implicit, stopping), 0, "{name}");
        }
        // Under `-a` nothing sniffs for NUL, so the file is split and written whole.
        let mut text = config(&["needle"]);
        text.binary_mode = BinaryMode::Text;
        assert_eq!(direct_agrees(&text, &path, false, plain_named), 1, "{name}");
    }
}

/// Searches `path` with one thread and with `THREADS`, requires the same bytes, and requires
/// that the printer formatted lines itself: the workers could not write all of them, and the
/// rest of the file went through the replay. Returns how many files the second run split.
fn overflow_agrees(
    cfg: &SearchConfig,
    path: &PathBuf,
    implicit: bool,
    recorder: fn() -> Recorder,
) -> u64 {
    let one = run_file_threads(cfg, path, implicit, (1, recorder()));
    let many = run_file_threads(cfg, path, implicit, (THREADS, recorder()));
    let (x, y) = (&one.collector.written, &many.collector.written);
    let first = x.iter().zip(y).position(|(p, q)| p != q);
    assert!(
        x == y,
        "{path:?}: output of {} and {} bytes differs at {first:?}",
        x.len(),
        y.len()
    );
    assert_eq!(
        outcome(&one).counts[..4],
        outcome(&many).counts[..4],
        "{path:?}"
    );
    assert!(
        many.recorder.fused_calls > 0,
        "{path:?}: nothing was replayed"
    );
    let sequential = one.recorder.fused_calls;
    assert!(many.recorder.fused_calls <= sequential, "{path:?}");
    // What the workers wrote and what the printer wrote are all of the output.
    assert!(
        many.recorder.accounted <= (y.len() - END_MARK) as u64,
        "{path:?}"
    );
    many.split_files
}

fn long_prefix() -> Recorder {
    plain_with(LONG_PREFIX, false, b'\n')
}

#[test]
fn a_chunk_that_writes_much_more_than_it_reads_goes_through_the_printer() {
    // About 37,000 lines of 7 bytes in a chunk, each with a 70-byte prefix: 2.7 MiB of output
    // for 256 KiB of file, past what one chunk may hold.
    let data = b"needle\n".repeat(3 * 1024 * 1024 / 7 + 1);
    let path = write("prefix-heavy", &data);
    let cfg = config(&["needle"]);
    assert_eq!(overflow_agrees(&cfg, &path, false, long_prefix), 1);
    // Staged under `Quit`, and written as it comes under `-a`.
    assert_eq!(overflow_agrees(&cfg, &path, true, long_prefix), 1);
    let mut text = config(&["needle"]);
    text.binary_mode = BinaryMode::Text;
    assert_eq!(overflow_agrees(&text, &path, false, long_prefix), 1);
}

#[test]
fn a_chunk_that_writes_too_much_after_the_stager_filled_goes_through_the_printer() {
    // Lines the workers write whole until the stager fills, then a dense tail of short ones.
    let mut data = chatty();
    data.extend_from_slice(&b"needle\n".repeat(2 * 1024 * 1024 / 7));
    let path = write("prefix-heavy-tail", &data);
    let cfg = config(&["needle|abcdefghij"]);
    assert_eq!(overflow_agrees(&cfg, &path, true, long_prefix), 1);
}

#[test]
fn a_nul_after_a_chunk_that_wrote_too_much_sends_the_file_to_the_sequential_loop() {
    let mut data = b"needle\n".repeat(3 * 1024 * 1024 / 7 + 1);
    let last = data.len() - 2;
    data[last] = 0;
    let path = write("prefix-heavy-nul", &data);
    let cfg = config(&["needle"]);
    assert_eq!(direct_agrees(&cfg, &path, true, long_prefix), 0);
}

/// Output of more than the stager holds, which every line of this file produces. Each line
/// carries its number, so a line that is lost, repeated, or out of order shows.
fn chatty() -> Vec<u8> {
    let pad = "abcdefghij".repeat(9);
    let mut data = Vec::with_capacity(21 * 1024 * 1024);
    let mut index = 0_u32;
    while data.len() < 20 * 1024 * 1024 {
        data.extend_from_slice(format!("{index:07} {pad}\n").as_bytes());
        index += 1;
    }
    data
}

#[test]
fn output_past_the_stager_limit_is_written_once_in_order() {
    let path = write("overflow-clean", &chatty());
    let cfg = config(&["abcdefghij"]);
    assert_eq!(direct_agrees(&cfg, &path, true, plain_named), 1);
    assert_eq!(direct_agrees(&cfg, &path, true, plain_bare), 1);
}

/// What a search with the probe on wrote, and how many lines the printer formatted itself.
fn probed(
    cfg: &SearchConfig,
    path: &std::path::Path,
    implicit: bool,
    threads: usize,
) -> (Vec<u8>, usize) {
    let (engine, mut context) = crate::support::worker(cfg);
    let mut runner = neog_search::SearchRunner::new(cfg, &engine).expect("runner");
    runner.set_file_threads(threads);
    runner.set_split_probe(true);
    let mut recorder = plain_named();
    let mut collector = crate::support::Collector::default();
    let target = if implicit {
        neog_common::SearchTarget::walked(path, None)
    } else {
        neog_common::SearchTarget::explicit(path)
    };
    context
        .search_target(&runner, target, &mut recorder, &mut collector)
        .expect("search");
    (collector.written, recorder.fused_calls)
}

/// A file whose output the probe expects to pass the stager is checked for NUL first, and the
/// workers then write its lines, so the printer is not called for them.
#[test]
fn a_dense_file_is_checked_for_nul_and_then_written_by_the_workers() {
    let cfg = config(&["abcdefghij"]);
    let clean = chatty();
    let path = write("probe-dense-clean", &clean);
    let (one, _) = probed(&cfg, &path, true, 1);
    let (many, fused) = probed(&cfg, &path, true, THREADS);
    assert!(one == many, "{} and {} bytes", one.len(), many.len());
    assert_eq!(fused, 0, "the printer is not called for lines");
    let mut data = clean;
    data[12 * 1024 * 1024 + 5] = 0;
    let path = write("probe-dense-nul", &data);
    let (one, _) = probed(&cfg, &path, true, 1);
    let (many, _) = probed(&cfg, &path, true, THREADS);
    assert!(one == many, "{} and {} bytes", one.len(), many.len());
}

#[test]
fn a_nul_after_the_stager_limit_sends_the_file_to_the_sequential_loop() {
    let clean = chatty();
    for (name, at, mode, implicit) in [
        ("early", 100, BinaryMode::Quit, true),
        (
            "past-limit",
            15 * 1024 * 1024 + 11,
            BinaryMode::Convert,
            false,
        ),
        (
            "past-limit-quit",
            15 * 1024 * 1024 + 11,
            BinaryMode::Quit,
            true,
        ),
        ("last-chunk", clean.len() - 2, BinaryMode::Quit, true),
    ] {
        let mut data = clean.clone();
        data[at] = 0;
        let path = write(&format!("overflow-nul-{name}"), &data);
        let mut cfg = config(&["abcdefghij"]);
        cfg.binary_mode = mode;
        assert_eq!(
            direct_agrees(&cfg, &path, implicit, plain_named),
            0,
            "{name}"
        );
    }
}
