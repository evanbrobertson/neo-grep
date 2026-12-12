//! Sampled flag combinations for the summary and JSON printers, compared with `rg`.

use neog_common::SummaryKind;
use neog_common::{ColorChoice, OutputMode, PrinterConfig, ReplacementTemplate};
use neog_printer::{JsonPrinter, SummaryPrinter};

use crate::harness::{Search, assert_bytes_eq, golden_path, must, normalize_times, ok, run};
use crate::matrix::{Lcg, decode, encode, file_input, run_rg};

const NEEDLES: &[&str] = &["foo", "foo", "o", "ba", "zzz", "e"];

fn sample(groups: &[&[&str]], file_sets: &[&[&str]], seed: u64, count: usize) -> Vec<Vec<String>> {
    let mut rng = Lcg(seed);
    let mut all = Vec::new();
    for files in file_sets {
        for _ in 0..count {
            let mut args: Vec<String> = Vec::new();
            for group in groups {
                let choice = group[rng.next(group.len())];
                args.extend(
                    choice
                        .split(' ')
                        .filter(|word| !word.is_empty())
                        .map(str::to_owned),
                );
            }
            args.push(NEEDLES[rng.next(NEEDLES.len())].to_owned());
            args.extend(files.iter().map(|file| (*file).to_owned()));
            all.push(args);
        }
    }
    all.sort();
    all.dedup();
    all
}

/// Compares `print` with the golden file `name`, regenerating it from `rg` when asked.
fn check(name: &str, combos: &[Vec<String>], print: fn(&[String]) -> Vec<u8>) {
    let path = golden_path(name);
    if std::env::var_os("NEOG_REGEN_GOLDEN").is_some() {
        let mut golden = Vec::new();
        for args in combos {
            if let Some(output) = run_rg(args) {
                golden.extend(encode(args, &output));
            }
        }
        ok(std::fs::write(&path, golden), "write the golden");
    }
    let entries = decode(&ok(std::fs::read(&path), "read the golden"));
    assert!(
        entries.len() > 100,
        "{name} keeps at least 100 combinations"
    );
    for (args, expected) in &entries {
        let actual = normalize_times(&print(args));
        let what = format!("rg {}", args.join(" "));
        assert_bytes_eq(&actual, &normalize_times(expected), &what);
    }
}

fn inputs_of(args: &[String]) -> Vec<crate::harness::Input> {
    args.iter()
        .filter(|word| word.contains('.'))
        .map(|word| file_input(word))
        .collect()
}

fn needle_of(args: &[String]) -> &'static str {
    let word = must(
        args.iter()
            .rev()
            .find(|word| NEEDLES.contains(&word.as_str())),
        "a needle",
    );
    must(
        NEEDLES
            .iter()
            .copied()
            .find(|needle| *needle == word.as_str()),
        "a known needle",
    )
}

const SUMMARY_GROUPS: &[&[&str]] = &[
    &[
        "-c",
        "--count-matches",
        "-l",
        "--files-without-match",
        "-q",
        "-c",
    ],
    &["", "--include-zero", "-H"],
    &["", "-0", "--crlf"],
    &["", "--color=always"],
    &["", "-v"],
    &["", "--stats"],
];

fn summary(args: &[String]) -> Vec<u8> {
    let mut config = PrinterConfig::default();
    let mut kind = SummaryKind::Count;
    let mut search = Search {
        at_least_one: true,
        needle: needle_of(args),
        ..Search::default()
    };
    for word in args {
        match word.as_str() {
            "-c" => kind = SummaryKind::Count,
            "--count-matches" => kind = SummaryKind::CountMatches,
            "-l" => kind = SummaryKind::FilesWithMatches,
            "--files-without-match" => kind = SummaryKind::FilesWithoutMatch,
            "-q" => kind = SummaryKind::Quiet,
            "--include-zero" => config.include_zero = true,
            "-H" => config.with_filename = true,
            "-0" => config.null_path_separator = true,
            "--crlf" => config.crlf = true,
            "--color=always" => config.color_choice = ColorChoice::Always,
            "-v" => search.invert = true,
            "--stats" => config.stats = true,
            _ => {}
        }
    }
    let inputs = inputs_of(args);
    config.with_filename |= inputs.len() > 1;
    config.output_mode = OutputMode::Summary(kind);
    search.at_least_one = true;
    run(&mut SummaryPrinter::new(&config, kind), &inputs, &search)
}

#[test]
fn sampled_summary_combinations_match_rg() {
    let files: &[&[&str]] = &[
        &["a.txt", "b.txt"],
        &["ctx.txt"],
        &["long.txt", "noeol.txt"],
        &["bin.dat", "a.txt"],
        &["crlf.txt"],
    ];
    check(
        "matrix_summary",
        &sample(SUMMARY_GROUPS, files, 0x51, 90),
        summary,
    );
}

const JSON_GROUPS: &[&[&str]] = &[
    &["", "-v", "-A1", "-B1", "-C1", "--passthru", "-v --passthru"],
    &["", "-r X", "-r [$0]"],
    &["", "--crlf"],
];

fn json(args: &[String]) -> Vec<u8> {
    let mut config = PrinterConfig {
        output_mode: OutputMode::Json,
        ..PrinterConfig::default()
    };
    let mut search = Search {
        needle: needle_of(args),
        ..Search::default()
    };
    let mut words = args.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            "-v" => search.invert = true,
            "-A1" => search.after = 1,
            "-B1" => search.before = 1,
            "-C1" => {
                search.before = 1;
                search.after = 1;
            }
            "--passthru" => search.passthru = true,
            "--crlf" => config.crlf = true,
            "-r" => {
                let template = must(words.next(), "a template");
                config.replacement = Some(ReplacementTemplate::parse(template.as_bytes()));
            }
            _ => {}
        }
    }
    run(&mut JsonPrinter::new(&config), &inputs_of(args), &search)
}

#[test]
fn sampled_json_combinations_match_rg() {
    let files: &[&[&str]] = &[
        &["a.txt", "b.txt"],
        &["ctx.txt"],
        &["inv.txt", "esc.txt"],
        &["utf8.txt", "crlf.txt"],
        &["bin.dat", "a.txt"],
        &["long.txt", "noeol.txt"],
    ];
    let mut combos = sample(JSON_GROUPS, files, 0x77, 60);
    for combo in &mut combos {
        combo.insert(0, "--json".to_owned());
    }
    check("matrix_json", &combos, json);
}
