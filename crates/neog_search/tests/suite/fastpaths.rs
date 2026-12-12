//! The four fast paths against `rg`'s own summary output, and against the general loop.

use neog_common::SearchFastPath;

use crate::differential::{config_from, generate};
use crate::support::oracle::{self, run_rg_plain};
use crate::support::{Recorder, run_file_with, scratch, worker};

/// What each fast path must reproduce, and the flag that asks `rg` for it.
fn rg_flag(kind: SearchFastPath) -> &'static str {
    match kind {
        SearchFastPath::Exists => "-l",
        SearchFastPath::CountMatches => "--count-matches",
        SearchFastPath::CountLines => "-c",
        SearchFastPath::InvertBulk => "-v",
        SearchFastPath::General => unreachable!("not a fast path"),
    }
}

fn parse_count(stdout: &[u8]) -> u64 {
    String::from_utf8_lossy(stdout).trim().parse().unwrap_or(0)
}

/// Runs one fast path and `rg` over `data`. Returns the mode used and a difference, if any.
fn check(name: &str, kind: SearchFastPath, args: &[&str], data: &[u8]) -> (String, Option<String>) {
    let dir = scratch(name);
    let file = dir.join("f.txt");
    std::fs::write(&file, data).unwrap();
    let mut cfg = config_from(args);
    cfg.fast_path = kind;
    cfg.need_line_numbers = false;
    cfg.invert_match = kind == SearchFastPath::InvertBulk;
    let (engine, _) = worker(&cfg);
    let mode = neog_search::SearchRunner::new(&cfg, &engine)
        .unwrap()
        .mode_name()
        .to_owned();
    let binary = data.contains(&0);
    let stops = binary && kind == SearchFastPath::InvertBulk;
    let recorder = Recorder {
        stop_after_binary: stops,
        ..Recorder::default()
    };
    let run = run_file_with(&cfg, &file, false, recorder);
    let stats = run.stats();
    let mut rg_args = vec![rg_flag(kind)];
    rg_args.extend_from_slice(args);
    let mut expected = run_rg_plain(&rg_args, &file);
    if stops {
        expected = strip_binary_message(expected);
    }
    let failure = match kind {
        SearchFastPath::Exists => {
            (stats.has_match() == expected.is_empty()).then(|| format!("rg printed {expected:?}"))
        }
        SearchFastPath::CountLines => {
            let want = parse_count(&expected);
            (stats.matched_lines != want).then(|| format!("rg {want} mine {}", stats.matched_lines))
        }
        SearchFastPath::CountMatches => {
            let want = parse_count(&expected);
            (stats.matches != want).then(|| format!("rg {want} mine {}", stats.matches))
        }
        SearchFastPath::InvertBulk => {
            let written = &run.collector.written;
            let got = written.strip_suffix(b"<end>").unwrap_or(written);
            (got != expected.as_slice()).then(|| {
                format!(
                    "rg {:?} mine {:?}",
                    String::from_utf8_lossy(&expected),
                    String::from_utf8_lossy(got)
                )
            })
        }
        SearchFastPath::General => None,
    };
    let message = failure.map(|why| format!("{kind:?} {args:?} mode {mode}: {why}\ndata {data:?}"));
    (mode, message)
}

/// Drops the `binary file matches` line, which the printer writes and this loop does not.
fn strip_binary_message(output: Vec<u8>) -> Vec<u8> {
    let text = String::from_utf8_lossy(&output).into_owned();
    match text.find("binary file matches") {
        Some(at) => text.as_bytes()[..at].to_vec(),
        None => output,
    }
}

const PATTERNS: &[&[&str]] = &[
    &["-e", "foo"],
    &["-e", "foo", "-e", "bar"],
    &["-i", "-e", "k"],
    &["-e", "o+"],
    &["-w", "-e", "foo"],
    &["-x", "-e", "foo"],
    &["-e", "^foo"],
    &["-e", "foo$"],
    &["-e", "a*"],
    &["-e", ""],
    &["-e", "^$"],
    &["-e", "\\bfoo\\b"],
    &["-S", "-e", "Foo"],
];

#[test]
fn fast_paths_match_rg() {
    if !oracle::available() {
        eprintln!("rg 16.0.0 not on PATH: fast path tests are not run");
        return;
    }
    let mut failures = Vec::new();
    let mut taken = std::collections::BTreeMap::<String, usize>::new();
    for (index, args) in PATTERNS.iter().enumerate() {
        for seed in 0..5_usize {
            let (terminator, trailing) = [("\n", true), ("\n", false), ("\r\n", true)][seed % 3];
            let data = generate(seed * 7 + index, 3 + seed * 5, terminator, trailing);
            let mut args = args.to_vec();
            if terminator == "\r\n" {
                args.push("--crlf");
            }
            for kind in [
                SearchFastPath::Exists,
                SearchFastPath::CountMatches,
                SearchFastPath::CountLines,
                SearchFastPath::InvertBulk,
            ] {
                let (mode, failure) = check(&format!("fast{index}_{seed}"), kind, &args, &data);
                *taken.entry(mode).or_default() += 1;
                failures.extend(failure);
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} differ; first:\n{}",
        failures.len(),
        failures[0]
    );
    for mode in [
        "exists",
        "count-matches",
        "count-lines",
        "invert-bulk",
        "general",
    ] {
        assert!(
            taken.get(mode).copied().unwrap_or(0) > 0,
            "no case used {mode}: {taken:?}"
        );
    }
}

#[test]
fn fast_paths_bail_out_on_nul_under_convert() {
    if !oracle::available() {
        return;
    }
    let mut data = generate(5, 4000, "\n", true);
    let at = data.len() * 3 / 4;
    data[at] = 0;
    let mut failures = Vec::new();
    for kind in [
        SearchFastPath::Exists,
        SearchFastPath::CountMatches,
        SearchFastPath::CountLines,
        SearchFastPath::InvertBulk,
    ] {
        let (_, failure) = check("fast_nul", kind, &["-e", "foo", "--binary"], &data);
        failures.extend(failure);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn ineligible_patterns_use_the_general_loop() {
    let modes = |kind: SearchFastPath, args: &[&str]| -> String {
        let mut cfg = config_from(args);
        cfg.fast_path = kind;
        let (engine, _) = worker(&cfg);
        neog_search::SearchRunner::new(&cfg, &engine)
            .unwrap()
            .mode_name()
            .to_owned()
    };
    assert_eq!(modes(SearchFastPath::Exists, &["-e", "foo"]), "exists");
    assert_eq!(modes(SearchFastPath::Exists, &["-e", "^foo"]), "general");
    assert_eq!(
        modes(SearchFastPath::Exists, &["-e", "foo", "-U"]),
        "general"
    );
    assert_eq!(
        modes(SearchFastPath::CountMatches, &["-e", "a+"]),
        "count-matches"
    );
    assert_eq!(
        modes(SearchFastPath::CountMatches, &["-e", "a*"]),
        "general"
    );
    assert_eq!(
        modes(SearchFastPath::CountMatches, &["-e", "a", "-m", "3"]),
        "general"
    );
    assert_eq!(
        modes(SearchFastPath::CountLines, &["-e", "^a"]),
        "count-lines"
    );
    assert_eq!(
        modes(SearchFastPath::CountLines, &["-e", "\\Aa", "-U"]),
        "general"
    );
    assert_eq!(
        modes(SearchFastPath::InvertBulk, &["-e", "a", "-v"]),
        "invert-bulk"
    );
    assert_eq!(
        modes(SearchFastPath::InvertBulk, &["-e", "a", "-v", "-C", "1"]),
        "general"
    );
    assert_eq!(
        modes(SearchFastPath::InvertBulk, &["-e", "a", "-v", "-m", "2"]),
        "general"
    );
    assert_eq!(modes(SearchFastPath::General, &["-e", "a"]), "general");
}
