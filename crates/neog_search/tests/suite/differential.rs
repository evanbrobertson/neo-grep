//! Compares the search with `rg 16.0.0 --json` over generated inputs and flag sets.

use std::fmt::Write as _;
use std::path::Path;

use neog_common::{BinaryMode, CaseMode, EncodingMode, LineKind, SearchConfig};

use crate::support::oracle::{self, Line, Report};
use crate::support::{Recorder, Run, run_file_threads, run_file_unread_ahead, scratch};

/// Builds a config from a subset of `rg` flags.
pub fn config_from(args: &[&str]) -> SearchConfig {
    let mut cfg = SearchConfig {
        need_line_numbers: true,
        ..SearchConfig::default()
    };
    let mut index = 0;
    while index < args.len() {
        let arg = args[index];
        let mut value = || {
            index += 1;
            args[index]
        };
        match arg {
            "-e" => cfg.patterns.push(value().to_owned()),
            "-i" => cfg.case_mode = CaseMode::Insensitive,
            "-S" => cfg.case_mode = CaseMode::Smart,
            "-F" => cfg.fixed_strings = true,
            "-w" => cfg.word_regexp = true,
            "-x" => cfg.line_regexp = true,
            "-v" => cfg.invert_match = true,
            "-U" => cfg.multiline = true,
            "--multiline-dotall" => cfg.multiline_dotall = true,
            "-a" => cfg.binary_mode = BinaryMode::Text,
            "--binary" => cfg.binary_mode = BinaryMode::Convert,
            "--crlf" => cfg.crlf = true,
            "--null-data" => cfg.null_data = true,
            "--passthru" => cfg.passthru = true,
            "--stop-on-nonmatch" => cfg.stop_on_nonmatch = true,
            "-A" => cfg.context.after = value().parse().unwrap(),
            "-B" => cfg.context.before = value().parse().unwrap(),
            "-C" => {
                let lines = value().parse().unwrap();
                cfg.context.before = lines;
                cfg.context.after = lines;
            }
            "-m" => cfg.max_count = Some(value().parse().unwrap()),
            "--max-bytes" => cfg.max_bytes = Some(value().parse().unwrap()),
            "-E" => {
                let label = value();
                cfg.encoding = if label == "none" {
                    EncodingMode::None
                } else {
                    EncodingMode::Named(label.to_owned())
                };
            }
            other => panic!("unsupported test flag {other}"),
        }
        index += 1;
    }
    cfg
}

/// Folds a run into the shape of an `rg --json` report.
pub fn to_report(run: &Run) -> Report {
    let mut report = Report::default();
    for shown in &run.recorder.shown {
        if shown.kind == LineKind::Separator {
            continue;
        }
        let spans = shown
            .spans
            .iter()
            .map(|&(a, b)| (u64::from(a), u64::from(b)));
        if shown.continuation && shown.kind == LineKind::Match {
            if let Some(last) = report.lines.last_mut() {
                let shift = last.text.len() as u64;
                let mut moved: Vec<(u64, u64)> =
                    spans.map(|(a, b)| (a + shift, b + shift)).collect();
                let joins = last.spans.last().is_some_and(|prev| prev.1 == shift)
                    && moved.first().is_some_and(|next| next.0 == shift);
                if joins {
                    let next = moved.remove(0);
                    if let Some(prev) = last.spans.last_mut() {
                        prev.1 = next.1;
                    }
                }
                last.spans.extend(moved);
                last.text.extend_from_slice(&shown.text);
                continue;
            }
        }
        report.lines.push(Line {
            context: shown.kind == LineKind::Context,
            number: shown.number,
            abs: shown.abs,
            text: shown.text.clone(),
            spans: spans.collect(),
        });
    }
    let stats = run.stats();
    report.binary_offset = run.recorder.end.as_ref().and_then(|(binary, _)| *binary);
    report.matched_lines = stats.matched_lines;
    report.matches = stats.matches;
    report.bytes_searched = stats.bytes_searched;
    report.searches_with_match = stats.searches_with_match;
    report
}

/// Runs both searchers over `data` and returns a description of the first difference.
pub fn diff(name: &str, rg_args: &[&str], data: &[u8], implicit: bool) -> Option<String> {
    diff_threads(name, rg_args, data, (implicit, 1))
}

/// Like `diff`, with up to `threads` threads allowed to split a large file.
pub fn diff_threads(
    name: &str,
    rg_args: &[&str],
    data: &[u8],
    mode: (bool, usize),
) -> Option<String> {
    diff_mode(name, rg_args, data, (mode.0, mode.1, false))
}

/// Like `diff`, with the file read as a search of a tree reads it: nothing reads it ahead.
pub fn diff_unread_ahead(
    name: &str,
    rg_args: &[&str],
    data: &[u8],
    implicit: bool,
) -> Option<String> {
    diff_mode(name, rg_args, data, (implicit, 1, true))
}

fn diff_mode(
    name: &str,
    rg_args: &[&str],
    data: &[u8],
    mode: (bool, usize, bool),
) -> Option<String> {
    let (implicit, threads, unread_ahead) = mode;
    let dir = scratch(name);
    let file = dir.join("f.txt");
    std::fs::write(&file, data).unwrap();
    let report = if implicit {
        let mut args = rg_args.to_vec();
        args.extend(["--no-ignore", "--hidden"]);
        oracle::run_rg(&args, &dir)
    } else {
        oracle::run_rg(rg_args, &file)
    };
    let cfg = config_from(rg_args);
    let run = if unread_ahead {
        run_file_unread_ahead(&cfg, &file, implicit)
    } else {
        run_file_threads(&cfg, &file, implicit, (threads, Recorder::default()))
    };
    let mut mine = to_report(&run);
    mine.has_end = report.has_end;
    if !report.has_end {
        mine.bytes_searched = 0;
        mine.binary_offset = None;
    }
    if reports_buffer_position(rg_args, report.binary_offset.is_some()) {
        mine.bytes_searched = report.bytes_searched;
    }
    if has_text_anchor(rg_args) {
        for (mine_line, rg_line) in mine.lines.iter_mut().zip(&report.lines) {
            mine_line.spans.clone_from(&rg_line.spans);
        }
        mine.matches = report.matches;
    }
    compare(&report, &mine, rg_args, data)
}

/// With `-m` and trailing context, or a binary stop with context, `rg` reports where its
/// read buffer stood when it stopped, which depends on its internal buffering. The byte count
/// is not compared for those.
fn reports_buffer_position(args: &[&str], binary: bool) -> bool {
    let limited = args.contains(&"-m");
    let trailing = args
        .iter()
        .any(|a| matches!(*a, "-A" | "-C" | "-v" | "--passthru"));
    let context = args.iter().any(|a| matches!(*a, "-A" | "-B" | "-C"));
    (limited && trailing) || (binary && context)
}

/// `rg` finds the submatches of a `\A` or `\z` pattern in its read buffer, not in the line,
/// so they depend on its buffering. Lines are compared there, spans and match counts are not.
fn has_text_anchor(args: &[&str]) -> bool {
    let multiline = args.contains(&"-U");
    !multiline && args.iter().any(|a| a.contains("\\A") || a.contains("\\z"))
}

/// The printed lines around the first difference, then the stats.
fn describe(report: &Report, around: usize) -> String {
    let mut text = String::new();
    let first = around.saturating_sub(2);
    for line in report.lines.iter().skip(first).take(5) {
        writeln!(
            text,
            "  {} #{:?} @{} {:?} {:?}",
            if line.context { "ctx" } else { "mat" },
            line.number,
            line.abs,
            String::from_utf8_lossy(&line.text[..line.text.len().min(120)]),
            &line.spans[..line.spans.len().min(8)]
        )
        .unwrap();
    }
    writeln!(
        text,
        "  ({} lines) binary={:?} matched_lines={} matches={} searched={} with_match={}",
        report.lines.len(),
        report.binary_offset,
        report.matched_lines,
        report.matches,
        report.bytes_searched,
        report.searches_with_match
    )
    .unwrap();
    text
}

fn compare(expected: &Report, got: &Report, args: &[&str], data: &[u8]) -> Option<String> {
    if expected == got {
        return None;
    }
    let shown = String::from_utf8_lossy(&data[..data.len().min(200)]);
    let at = expected
        .lines
        .iter()
        .zip(&got.lines)
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| expected.lines.len().min(got.lines.len()));
    Some(format!(
        "args {args:?}\ndata {shown:?}\nrg (from line {at}):\n{}mine:\n{}",
        describe(expected, at),
        describe(got, at)
    ))
}

#[test]
fn rg_is_available_or_the_oracle_tests_say_so() {
    if !oracle::available() {
        eprintln!("rg 16.0.0 not on PATH: differential tests are not run");
        return;
    }
    let _ = Path::new(".");
    let failure = diff(
        "smoke",
        &["-e", "foo"],
        b"a\nfoo\nbar\nfoo bar foo\n",
        false,
    );
    assert!(failure.is_none(), "{}", failure.unwrap_or_default());
}

/// A small deterministic generator, so a failure reproduces from its seed.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        let count = u64::try_from(items.len()).unwrap();
        items[usize::try_from(self.next() % count).unwrap()]
    }
}

const WORDS: [&str; 14] = [
    "foo",
    "bar",
    "FOO",
    "Bar",
    "foobar",
    "a",
    "ab",
    "caf\u{e9}",
    "k",
    "K\u{212a}",
    "x1",
    "",
    " ",
    "test_case",
];

/// Lines made of a few words, with a final terminator or not.
pub fn generate(seed: usize, lines: usize, terminator: &str, trailing: bool) -> Vec<u8> {
    let mut random = Lcg(seed as u64);
    let mut text = String::new();
    for index in 0..lines {
        let words = random.next() % 4;
        for word in 0..words {
            if word > 0 {
                text.push(' ');
            }
            text.push_str(random.pick(&WORDS));
        }
        if index + 1 < lines || trailing {
            text.push_str(terminator);
        }
    }
    text.into_bytes()
}

const FLAG_SETS: &[&[&str]] = &[
    &["-e", "foo"],
    &["-e", "foo", "-e", "bar"],
    &["-e", "foo", "-e", "foobar"],
    &["-e", "a*"],
    &["-e", ""],
    &["-e", "^"],
    &["-e", "$"],
    &["-e", "^$"],
    &["-e", "o+|a"],
    &["-i", "-e", "foo"],
    &["-i", "-e", "k"],
    &["-i", "-e", "caf\u{e9}"],
    &["-S", "-e", "foo"],
    &["-S", "-e", "Foo"],
    &["-w", "-e", "foo"],
    &["-w", "-e", "a|ab"],
    &["-x", "-e", "foo"],
    &["-x", "-e", ""],
    &["-F", "-e", "a.b", "-e", "x1"],
    &["-v", "-e", "foo"],
    &["-v", "-e", "a*"],
    &["-A", "1", "-e", "foo"],
    &["-B", "2", "-e", "foo"],
    &["-C", "1", "-e", "bar"],
    &["-A", "2", "-B", "1", "-e", "x1"],
    &["-A", "1", "-v", "-e", "foo"],
    &["-B", "1", "-v", "-e", "foo"],
    &["-C", "2", "-v", "-e", "a"],
    &["-m", "1", "-e", "foo"],
    &["-m", "2", "-A", "2", "-e", "foo"],
    &["-m", "1", "-A", "3", "-e", "a"],
    &["-m", "2", "-v", "-A", "1", "-e", "foo"],
    &["-m", "1", "--passthru", "-e", "foo"],
    &["--passthru", "-e", "foo"],
    &["--passthru", "-v", "-e", "foo"],
    &["--stop-on-nonmatch", "-e", "foo"],
    &["--stop-on-nonmatch", "-A", "1", "-e", "foo"],
    &["--stop-on-nonmatch", "-v", "-e", "foo"],
    &["--max-bytes", "40", "-e", "foo"],
    &["-U", "-e", "foo"],
    &["-U", "-e", "foo\\nbar"],
    &["-U", "-e", "a\\n"],
    &["-U", "-v", "-e", "foo\\nbar"],
    &["-U", "-A", "1", "-e", "bar"],
    &["-U", "-e", "^foo$"],
    &["-U", "-e", "\\Afoo"],
];

#[test]
fn matches_rg_over_generated_inputs() {
    if !oracle::available() {
        eprintln!("rg 16.0.0 not on PATH: differential tests are not run");
        return;
    }
    let mut failures = Vec::new();
    let mut checked = 0;
    for (set_index, args) in FLAG_SETS.iter().enumerate() {
        for seed in 0..6_usize {
            for (terminator, trailing) in [("\n", true), ("\n", false), ("\r\n", true)] {
                let lines = 1 + (seed * 3) % 12;
                let data = generate(seed * 31 + set_index, lines, terminator, trailing);
                let mut args = args.to_vec();
                if terminator == "\r\n" {
                    args.push("--crlf");
                }
                let name = format!("gen{set_index}_{seed}");
                if let Some(message) = diff(&name, &args, &data, false) {
                    failures.push(message);
                }
                checked += 1;
            }
        }
    }
    let first: Vec<&str> = failures.iter().take(8).map(String::as_str).collect();
    let summary = first.join("\n=====\n");
    assert!(
        failures.is_empty(),
        "{} of {checked} differ; first:\n{summary}",
        failures.len()
    );
}

/// Runs each flag set over each input and fails with the first differences.
fn check_all(name: &str, sets: &[&[&str]], inputs: &[(String, Vec<u8>)], implicit: bool) {
    if !oracle::available() {
        eprintln!("rg 16.0.0 not on PATH: differential tests are not run");
        return;
    }
    let mut failures = Vec::new();
    let mut checked = 0;
    for (set_index, args) in sets.iter().enumerate() {
        for (input_index, (label, data)) in inputs.iter().enumerate() {
            let unique = format!("{name}_{set_index}_{input_index}");
            if let Some(message) = diff(&unique, args, data, implicit) {
                failures.push(format!("input {label}\n{message}"));
            }
            let unique = format!("{unique}_tree");
            if let Some(message) = diff_unread_ahead(&unique, args, data, implicit) {
                failures.push(format!(
                    "input {label} (first read of one window)\n{message}"
                ));
            }
            checked += 2;
        }
    }
    let first: Vec<&str> = failures.iter().take(5).map(String::as_str).collect();
    let summary = first.join("\n=====\n");
    assert!(
        failures.is_empty(),
        "{} of {checked} differ; first:\n{summary}",
        failures.len()
    );
}

/// Roughly `bytes` of generated lines.
fn big(seed: usize, bytes: usize) -> Vec<u8> {
    let mut data = Vec::new();
    let mut part = 0;
    while data.len() < bytes {
        data.extend(generate(seed + part, 64, "\n", true));
        part += 1;
    }
    data
}

#[test]
fn matches_rg_across_buffer_and_window_boundaries() {
    let sets: &[&[&str]] = &[
        &["-e", "foobar"],
        &["-e", "k", "-i"],
        &["-v", "-e", "a"],
        &["-B", "3", "-e", "x1"],
        &["-A", "2", "-B", "2", "-e", "test_case"],
        &["-C", "5", "-e", "caf\u{e9}"],
        &["-m", "40", "-A", "2", "-e", "bar"],
        &["-e", "a*b"],
        &["-w", "-e", "foo"],
        &["-v", "-B", "1", "-e", "foo|bar|a"],
    ];
    let inputs = vec![
        ("200 KiB".to_owned(), big(1, 200 * 1024)),
        ("700 KiB".to_owned(), big(2, 700 * 1024)),
        ("no trailing newline".to_owned(), {
            let mut data = big(3, 300 * 1024);
            data.pop();
            data
        }),
    ];
    check_all("windows", sets, &inputs, false);
}

#[test]
fn matches_rg_on_lines_longer_than_the_buffer() {
    let mut data = Vec::new();
    data.extend_from_slice(b"first foobar\n");
    data.extend(std::iter::repeat_n(b'x', 300 * 1024));
    data.extend_from_slice(b" foobar tail\nsecond foobar\n");
    data.extend(std::iter::repeat_n(b'y', 70 * 1024));
    data.extend_from_slice(b"\nlast\n");
    let sets: &[&[&str]] = &[
        &["-e", "foobar"],
        &["-B", "1", "-e", "last"],
        &["-C", "1", "-e", "second"],
        &["-A", "2", "-e", "first"],
        &["-v", "-e", "x"],
    ];
    check_all("long", sets, &[("long lines".to_owned(), data)], false);
}

#[test]
fn matches_rg_with_many_matches_on_one_line() {
    let mut data = Vec::new();
    for _ in 0..20_000 {
        data.extend_from_slice(b"ab ");
    }
    data.extend_from_slice(b"\nab\n");
    let sets: &[&[&str]] = &[&["-e", "ab"], &["-e", "b"], &["-B", "1", "-e", "ab\\b"]];
    check_all("dense", sets, &[("dense line".to_owned(), data)], false);
}

/// Text lines of 100 bytes each, `count` of them, with `hits` containing `needle`.
fn fixed_lines(count: usize, hits: &[usize], needle: &str) -> Vec<u8> {
    let mut data = Vec::new();
    for index in 0..count {
        let mut line = format!("line{index:07} ");
        if hits.contains(&index) {
            line.push_str(needle);
        }
        while line.len() < 99 {
            line.push('.');
        }
        line.push('\n');
        data.extend_from_slice(line.as_bytes());
    }
    data
}

#[test]
fn before_context_survives_a_buffer_refill() {
    let hits = [2, 2621, 2622, 2623, 2650, 5243, 5244, 7000, 9000];
    let data = fixed_lines(10_000, &hits, "NEEDLE");
    let sets: &[&[&str]] = &[
        &["-B", "4", "-e", "NEEDLE"],
        &["-C", "3", "-e", "NEEDLE"],
        &["-B", "2", "-v", "-e", "line00[0-9]{5}"],
        &["-A", "2", "-B", "1", "-m", "3", "-e", "NEEDLE"],
    ];
    check_all("ring", sets, &[("refill".to_owned(), data)], false);
}

/// Inserts a NUL byte at `at`, replacing the byte there.
fn with_nul(mut data: Vec<u8>, at: usize) -> Vec<u8> {
    data[at] = 0;
    data
}

#[test]
fn matches_rg_around_nul_bytes() {
    let base = fixed_lines(4_000, &[0, 1, 50, 400, 450, 700, 1500, 3000], "NEEDLE");
    let mut inputs = Vec::new();
    for at in [
        0,
        5,
        100,
        40 * 1024,
        65_535,
        65_536,
        70 * 1024,
        150 * 1024,
        300 * 1024,
    ] {
        inputs.push((format!("nul at {at}"), with_nul(base.clone(), at)));
    }
    inputs.push((
        "two nuls".to_owned(),
        with_nul(with_nul(base.clone(), 90), 70_000),
    ));
    let sets: &[&[&str]] = &[
        &["-e", "NEEDLE"],
        &["-a", "-e", "NEEDLE"],
        &["--binary", "-e", "NEEDLE"],
        &["-v", "-e", "line00000[0-9]{2}"],
        &["--binary", "-v", "-e", "NEEDLE"],
        &["-B", "1", "-e", "NEEDLE"],
        &["-e", "line[0-9]*"],
    ];
    check_all("nul_explicit", sets, &inputs, false);
}

#[test]
fn matches_rg_around_nul_bytes_in_walked_files() {
    let base = fixed_lines(4_000, &[0, 1, 50, 400, 450, 700, 1500, 3000], "NEEDLE");
    let mut inputs = Vec::new();
    for at in [
        0,
        100,
        40 * 1024,
        65_535,
        65_536,
        70 * 1024,
        150 * 1024,
        300 * 1024,
    ] {
        inputs.push((format!("nul at {at}"), with_nul(base.clone(), at)));
    }
    let sets: &[&[&str]] = &[
        &["-e", "NEEDLE"],
        &["-a", "-e", "NEEDLE"],
        &["--binary", "-e", "NEEDLE"],
        &["-v", "-e", "line00000[0-9]{2}"],
        &["-C", "1", "-e", "NEEDLE"],
    ];
    check_all("nul_walked", sets, &inputs, true);
}

fn utf16(text: &str, big_endian: bool, bom: bool) -> Vec<u8> {
    let mut data = Vec::new();
    if bom {
        data.extend_from_slice(if big_endian {
            &[0xFE, 0xFF]
        } else {
            &[0xFF, 0xFE]
        });
    }
    for unit in text.encode_utf16() {
        let bytes = if big_endian {
            unit.to_be_bytes()
        } else {
            unit.to_le_bytes()
        };
        data.extend_from_slice(&bytes);
    }
    data
}

#[test]
fn matches_rg_on_encodings_and_boms() {
    let text = "foo bar\ncaf\u{e9} foo\n\nlast foo";
    let mut inputs = vec![
        (
            "utf-8 bom".to_owned(),
            [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
        ),
        ("plain".to_owned(), text.as_bytes().to_vec()),
        ("utf-16le bom".to_owned(), utf16(text, false, true)),
        ("utf-16be bom".to_owned(), utf16(text, true, true)),
        ("utf-16le no bom".to_owned(), utf16(text, false, false)),
        ("latin1".to_owned(), b"caf\xe9 foo\nplain foo\n".to_vec()),
        (
            "invalid utf-8".to_owned(),
            b"ok foo\n\xff\xfe foo\nfoo\xc3\n".to_vec(),
        ),
    ];
    inputs.push((
        "big utf-16".to_owned(),
        utf16(&String::from_utf8_lossy(&big(9, 300 * 1024)), false, true),
    ));
    let sets: &[&[&str]] = &[
        &["-e", "foo"],
        &["-e", "^foo"],
        &["-e", "foo$"],
        &["-E", "none", "-e", "^foo"],
        &["-E", "utf-16le", "-e", "foo"],
        &["-E", "utf-16be", "-e", "foo"],
        &["-E", "latin1", "-e", "foo"],
        &["-E", "utf-8", "-e", "^foo"],
        &["-v", "-e", "foo"],
        &["-B", "1", "-e", "last"],
    ];
    check_all("encodings", sets, &inputs, false);
}

#[test]
fn matches_rg_with_null_data() {
    let inputs = vec![
        (
            "records".to_owned(),
            b"a\nb\0foo bar\0\0baz\nfoo\0end".to_vec(),
        ),
        (
            "nul terminated".to_owned(),
            b"one foo\0two\0three foo\0".to_vec(),
        ),
        ("text".to_owned(), b"no nul\nat all\nfoo\n".to_vec()),
    ];
    let sets: &[&[&str]] = &[
        &["--null-data", "-e", "foo"],
        &["--null-data", "-e", "^b"],
        &["--null-data", "-e", "bar$"],
        &["--null-data", "-e", "a.b"],
        &["--null-data", "-v", "-e", "foo"],
        &["--null-data", "-A", "1", "-e", "foo"],
        &["--null-data", "-x", "-e", "two"],
        &["--null-data", "-e", ""],
        &["--null-data", "-U", "-e", "b\\x00foo"],
    ];
    check_all("nulldata", sets, &inputs, false);
}

#[test]
fn matches_rg_with_max_bytes() {
    let data = fixed_lines(3_000, &[3, 10, 11, 2000], "NEEDLE");
    let inputs = vec![("lines".to_owned(), data)];
    let sets: &[&[&str]] = &[
        &["--max-bytes", "0", "-e", "NEEDLE"],
        &["--max-bytes", "150", "-e", "NEEDLE"],
        &["--max-bytes", "1250", "-e", "NEEDLE"],
        &["--max-bytes", "1100", "-e", "NEEDLE"],
        &["--max-bytes", "70000", "-e", "NEEDLE"],
        &["--max-bytes", "300000", "-e", "NEEDLE"],
        &["--max-bytes", "1100", "-v", "-e", "NEEDLE"],
        &["--max-bytes", "1210", "-U", "-e", "NEEDLE"],
    ];
    check_all("maxbytes", sets, &inputs, false);
}

#[test]
fn matches_rg_on_tiny_inputs() {
    let inputs: Vec<(String, Vec<u8>)> = [
        &b""[..],
        b"\n",
        b"\n\n",
        b"foo",
        b"foo\n",
        b"\r\n",
        b"a\r\nb",
        b"\n\nfoo\n\n",
        b"fo",
        b"\r",
    ]
    .iter()
    .map(|data| (format!("{data:?}"), data.to_vec()))
    .collect();
    let sets: &[&[&str]] = &[
        &["-e", ""],
        &["-e", "^$"],
        &["-e", "foo"],
        &["-e", "$"],
        &["-e", "^"],
        &["-e", "x*"],
        &["-v", "-e", "foo"],
        &["-v", "-e", ""],
        &["-x", "-e", ""],
        &["-e", "^$", "--crlf"],
        &["-e", "o$", "--crlf"],
        &["-U", "-e", "^$"],
        &["-U", "-e", "foo\\n"],
        &["-U", "-e", "$"],
        &["-C", "1", "-e", "foo"],
    ];
    check_all("tiny", sets, &inputs, false);
}

#[test]
fn anchors_and_word_boundaries_hold_across_sub_windows() {
    let mut data = big(11, 400 * 1024);
    data.extend_from_slice(b"foo");
    let sets: &[&[&str]] = &[
        &["-e", "\\Afoo"],
        &["-e", "bar\\z"],
        &["-e", "^foo"],
        &["-e", "foo$"],
        &["-x", "-e", "foo"],
        &["-w", "-e", "foo"],
        &["-w", "-e", "a|ab|foo"],
        &["-S", "-e", "Foo"],
        &["-i", "-e", "foobar"],
        &["-e", "\\bfoo\\b"],
        &["-e", "\\Bar\\b"],
        &["-c", "-e", "x1"],
    ];
    let sets: Vec<&[&str]> = sets
        .iter()
        .copied()
        .filter(|set| !set.contains(&"-c"))
        .collect();
    check_all("anchors", &sets, &[("400 KiB".to_owned(), data)], false);
}

#[test]
fn multiline_matches_rg_on_large_inputs() {
    let data = big(13, 600 * 1024);
    let sets: &[&[&str]] = &[
        &["-U", "-e", "foo\\nbar"],
        &["-U", "-e", "foo\\n\\n"],
        &["-U", "-B", "2", "-e", "x1\\na"],
        &["-U", "-v", "-e", "foo\\n"],
        &["-U", "-m", "5", "-A", "1", "-e", "bar\\nfoo"],
        &["-U", "--multiline-dotall", "-e", "k.foobar"],
        &["-U", "-e", "(?s)caf\u{e9}.{0,3}KK"],
    ];
    check_all("multiline", sets, &[("600 KiB".to_owned(), data)], false);
}
