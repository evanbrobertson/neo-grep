//! Files above the read-ahead threshold take another path through the feed. Every case
//! here searches the same file twice and requires the runs to agree: once as it is, read
//! ahead by helper threads, and once with a `--max-bytes` too large to bind, which keeps the
//! reads on the searching thread.

use std::path::PathBuf;

use neog_common::{BinaryMode, SearchConfig, SearchFastPath};

use crate::support::{Run, config, run_file, scratch};

/// Well above the 16 MiB read-ahead threshold.
const FILE_BYTES: usize = 33 * 1024 * 1024 + 4099;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// Lines of mixed length with a needle now and then, a few lines of over a MiB so that they
/// span chunks, and no final terminator when `unterminated`.
fn corpus(unterminated: bool) -> Vec<u8> {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut data = Vec::with_capacity(FILE_BYTES + 4096);
    let mut next_long = 4 * 1024 * 1024;
    while data.len() < FILE_BYTES {
        let roll = rng.next();
        let len = usize::try_from(roll % 200).unwrap_or(0);
        if data.len() > next_long {
            next_long += 5 * 1024 * 1024 + 4099;
            data.extend(std::iter::repeat_n(b'x', 1_200_000 + next_long % 7919));
            data.extend_from_slice(b" needle-in-the-long-line\n");
            continue;
        }
        data.extend((0..len).map(|i| b'a' + u8::try_from((roll >> (i % 40)) % 23).unwrap_or(0)));
        if roll.is_multiple_of(997) {
            data.extend_from_slice(b" needle-xyz ");
        }
        data.push(b'\n');
    }
    if unterminated {
        data.pop();
    }
    data
}

fn write(name: &str, data: &[u8]) -> PathBuf {
    let path = scratch("prefetch").join(name);
    std::fs::write(&path, data).expect("write corpus");
    path
}

/// What must be equal between the two runs.
#[derive(Debug, PartialEq, Eq)]
struct Summary {
    counts: [u64; 4],
    binary_detected: Option<u64>,
    binary_offset: Option<u64>,
}

fn summary(run: &Run) -> Summary {
    let stats = run.stats();
    Summary {
        counts: [
            stats.matched_lines,
            stats.matches,
            stats.bytes_searched,
            stats.searches_with_match,
        ],
        binary_detected: run.recorder.binary_detected,
        binary_offset: run.recorder.end.as_ref().and_then(|end| end.0),
    }
}

fn assert_same(cfg: &SearchConfig, data: &[u8], name: &str, implicit: bool) {
    assert!(
        data.len() > 16 * 1024 * 1024,
        "the file is above the threshold"
    );
    let path = write(name, data);
    let ahead = run_file(cfg, &path, implicit);
    let mut in_place = cfg.clone();
    in_place.max_bytes = Some(1 << 60);
    let reader = run_file(&in_place, &path, implicit);
    assert_eq!(summary(&ahead), summary(&reader), "{name}");
    let (shown, expected) = (ahead.rendered(), reader.rendered());
    let first = shown
        .bytes()
        .zip(expected.bytes())
        .position(|(x, y)| x != y);
    assert!(
        shown == expected,
        "{name}: {} and {} bytes differ at {first:?}",
        shown.len(),
        expected.len()
    );
}

#[test]
fn matches_line_numbers_and_offsets_agree() {
    let data = corpus(false);
    assert_same(&config(&["needle"]), &data, "plain", false);
    assert_same(&config(&["[a-c]{6}x+ needle"]), &data, "regex", false);
}

#[test]
fn an_unterminated_last_line_agrees() {
    let mut data = corpus(true);
    data.extend_from_slice(b"needle at the very end");
    assert_same(&config(&["needle"]), &data, "unterminated", false);
}

#[test]
fn summary_loops_agree() {
    let data = corpus(false);
    for (fast, name) in [
        (SearchFastPath::CountLines, "count-lines"),
        (SearchFastPath::CountMatches, "count-matches"),
        (SearchFastPath::Exists, "exists"),
    ] {
        let mut cfg = config(&["needle"]);
        cfg.fast_path = fast;
        assert_same(&cfg, &data, name, false);
    }
}

#[test]
fn a_nul_in_a_later_chunk_agrees_in_every_binary_mode() {
    let mut data = corpus(false);
    let at = 20 * 1024 * 1024 + 17;
    data[at] = 0;
    for (mode, implicit, name) in [
        (BinaryMode::Quit, true, "nul-quit"),
        (BinaryMode::Convert, false, "nul-convert"),
        (BinaryMode::Text, false, "nul-text"),
    ] {
        let mut cfg = config(&["needle"]);
        cfg.binary_mode = mode;
        assert_same(&cfg, &data, name, implicit);
    }
}

#[test]
fn a_nul_at_a_chunk_edge_is_found() {
    let mut data = corpus(false);
    for at in [524_287, 524_288, 1_048_575, 1_048_576, 2 * 524_288 + 3] {
        data[at] = 0;
    }
    let mut cfg = config(&["needle"]);
    cfg.binary_mode = BinaryMode::Convert;
    assert_same(&cfg, &data, "nul-edges", false);
}

#[test]
fn a_file_that_ends_in_the_middle_of_a_chunk_agrees() {
    let mut data = corpus(false);
    data.truncate(33 * 1024 * 1024 + 524_288);
    assert_same(&config(&["needle"]), &data, "exact-chunks", false);
}

#[test]
fn trailing_context_and_inversion_agree() {
    let data = corpus(false);
    let mut after = config(&["needle"]);
    after.context.after = 2;
    assert_same(&after, &data, "after-context", false);
    let mut invert = config(&["needle"]);
    invert.invert_match = true;
    invert.fast_path = SearchFastPath::InvertBulk;
    assert_same(&invert, &data, "invert-bulk", false);
}

#[test]
fn a_file_that_gets_three_helpers_agrees() {
    let mut data = corpus(false);
    let again = data.clone();
    data.extend_from_slice(&again);
    assert!(data.len() > 64 * 1024 * 1024);
    data[50 * 1024 * 1024 + 3] = 0;
    let mut cfg = config(&["needle"]);
    cfg.binary_mode = BinaryMode::Convert;
    assert_same(&cfg, &data, "three-helpers", false);
}

#[test]
fn a_file_searched_with_read_ahead_off_gives_the_same_output() {
    let data = corpus(false);
    let path = write("no-read-ahead", &data);
    let cfg = config(&["needle"]);
    let on = run_file(&cfg, &path, false);
    let (engine, mut context) = crate::support::worker(&cfg);
    let mut runner = neog_search::SearchRunner::new(&cfg, &engine).expect("runner");
    runner.set_allow_prefetch(false);
    let mut recorder = crate::support::Recorder::default();
    let mut collector = crate::support::Collector::default();
    let target = neog_common::SearchTarget::explicit(&path);
    let stats = context
        .search_target(&runner, target, &mut recorder, &mut collector)
        .expect("search");
    assert_eq!(stats.matched_lines, on.stats().matched_lines);
    assert_eq!(stats.bytes_searched, on.stats().bytes_searched);
    assert_eq!(recorder.shown, on.recorder.shown);
}
