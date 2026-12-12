//! A sampled matrix of flag combinations, each compared with `rg`.
//!
//! `tests/golden/matrix.out` holds the `rg` output of every sampled combination. Regenerate it
//! with `NEOG_REGEN_GOLDEN=1`, which runs `/usr/bin/rg` for each one and keeps the combinations
//! that rg accepts.

use std::process::{Command, Stdio};

use neog_common::ReplacementTemplate;
use neog_common::{ColorChoice, ColorScope, ColorSpec, ColorValue, ContextConfig, PrinterConfig};
use neog_printer::StandardPrinter;

use crate::fixtures::{A, B, BIN, CTX, ESCAPES, INVALID, LONG};
use crate::harness::{Input, Search, fixtures_dir, golden_path, must, ok, run, to_u64};

const GROUPS: &[&[&str]] = &[
    &["", "-n", "-n -b", "--column", "-n --column -b"],
    &["", "--heading", "-0", "--heading -0"],
    &["", "-o", "--vimgrep"],
    &["", "-v", "-A1", "-B1", "-C1", "--passthru", "-v --passthru"],
    &[
        "",
        "--color=always",
        "--color=always --colors match:bg:blue",
    ],
    &["", "-r X", "-r [$0]"],
    &["", "-M 12", "-M 12 --max-columns-preview", "--trim"],
];

const FILE_SETS: &[&[&str]] = &[
    &["a.txt", "ctx.txt"],
    &["long.txt"],
    &["b.txt", "long.txt"],
    &["ctx.txt"],
    &["crlf.txt", "noeol.txt"],
    &["utf8.txt", "a.txt"],
];

const NEEDLES: &[&str] = &["foo", "foo", "o", "ba", "e"];

pub fn file_input(name: &str) -> Input {
    match name {
        "a.txt" => Input::file("a.txt", A),
        "crlf.txt" => Input::file("crlf.txt", crate::fixtures::CRLF),
        "noeol.txt" => Input::file("noeol.txt", crate::fixtures::NOEOL),
        "utf8.txt" => Input::file("utf8.txt", crate::fixtures::UTF8),
        "inv.txt" => Input::file("inv.txt", INVALID),
        "esc.txt" => Input::file("esc.txt", ESCAPES),
        "bin.dat" => Input::file("bin.dat", BIN),
        "b.txt" => Input::file("b.txt", B),
        "ctx.txt" => Input::file("ctx.txt", CTX),
        _ => Input::file("long.txt", LONG),
    }
}

/// A small deterministic generator, so every run samples the same combinations.
pub struct Lcg(pub u64);

impl Lcg {
    pub fn next(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ok(usize::try_from(self.0 >> 33), "fits") % bound
    }
}

/// The sampled argument lists, each ending in the needle and its files.
fn combinations() -> Vec<Vec<String>> {
    let mut rng = Lcg(0x5eed);
    let mut all = Vec::new();
    for files in FILE_SETS {
        for _ in 0..170 {
            let mut args: Vec<String> = Vec::new();
            for group in GROUPS {
                let choice = group[rng.next(group.len())];
                args.extend(
                    choice
                        .split(' ')
                        .filter(|word| !word.is_empty())
                        .map(str::to_owned),
                );
            }
            if files.len() == 1 && rng.next(2) == 0 {
                args.push("-H".to_owned());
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

/// The printer configuration and search that `args` ask for.
fn setup(args: &[String]) -> (PrinterConfig, Search, Vec<Input>) {
    let mut config = PrinterConfig::default();
    let mut search = Search::default();
    let mut inputs = Vec::new();
    let mut words = args.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            "-n" => config.line_number = true,
            "-b" => config.byte_offset = true,
            "--column" => {
                config.column = true;
                config.line_number = true;
            }
            "--heading" => config.heading = !config.vimgrep,
            "-H" => config.with_filename = true,
            "-0" => config.null_path_separator = true,
            "--crlf" => config.crlf = true,
            "--context-separator=XX" => config.context_separator = Some(b"XX".to_vec()),
            "--no-context-separator" => config.context_separator = None,
            "--field-match-separator=|" => config.field_match_separator = b"|".to_vec(),
            "--field-context-separator=~" => config.field_context_separator = b"~".to_vec(),
            "-o" => config.only_matching = true,
            "--vimgrep" => {
                config.vimgrep = true;
                config.heading = false;
                config.column = true;
                config.line_number = true;
                config.with_filename = true;
            }
            "-v" => search.invert = true,
            "-A1" => search.after = 1,
            "-B1" => search.before = 1,
            "-C1" => {
                search.before = 1;
                search.after = 1;
            }
            "--passthru" => search.passthru = true,
            "--color=always" => config.color_choice = ColorChoice::Always,
            "--colors" => {
                words.next();
                let mut spec = ColorSpec::plain(ColorScope::Match);
                spec.foreground = ColorValue::Ansi(1);
                spec.bold = true;
                spec.background = ColorValue::Ansi(4);
                config.color_specs.push(spec);
            }
            "-r" => {
                let template = must(words.next(), "a template");
                config.replacement = Some(ReplacementTemplate::parse(template.as_bytes()));
            }
            "-M" => {
                let limit = must(words.next(), "a limit");
                config.max_columns = Some(ok(limit.parse(), "a number"));
            }
            "--max-columns-preview" => config.max_columns_preview = true,
            "--trim" => config.trim_ascii = true,
            needle if NEEDLES.contains(&needle) => {
                search.needle = must(NEEDLES.iter().copied().find(|n| *n == needle), "a needle");
            }
            file => inputs.push(file_input(file)),
        }
    }
    if inputs.len() > 1 {
        config.with_filename = true;
    }
    (config, search, inputs)
}

fn print(args: &[String]) -> Vec<u8> {
    let (config, search, inputs) = setup(args);
    let context = ContextConfig {
        before: to_u64(search.before),
        after: to_u64(search.after),
    };
    run(
        &mut StandardPrinter::new(&config, &context),
        &inputs,
        &search,
    )
}

pub fn run_rg(args: &[String]) -> Option<Vec<u8>> {
    let output = ok(
        Command::new("/usr/bin/rg")
            .args(["--no-config", "-j1", "--sort", "path"])
            .args(args)
            .current_dir(fixtures_dir())
            .stdin(Stdio::null())
            .output(),
        "run rg",
    );
    (output.status.code().is_some_and(|code| code <= 1)).then_some(output.stdout)
}

/// One golden entry: `@@ <args joined by tab> <length>\n<output>\n`.
pub fn encode(args: &[String], output: &[u8]) -> Vec<u8> {
    let mut entry = format!("@@ {} {}\n", args.join("\t"), output.len()).into_bytes();
    entry.extend_from_slice(output);
    entry.push(b'\n');
    entry
}

pub fn decode(mut data: &[u8]) -> Vec<(Vec<String>, Vec<u8>)> {
    let mut entries = Vec::new();
    while !data.is_empty() {
        let newline = must(data.iter().position(|&byte| byte == b'\n'), "a header line");
        let header = ok(std::str::from_utf8(&data[3..newline]), "utf8 header");
        let (joined, length) = must(header.rsplit_once(' '), "a length");
        let length: usize = ok(length.parse(), "a number");
        let body = &data[newline + 1..newline + 1 + length];
        entries.push((
            joined.split('\t').map(str::to_owned).collect(),
            body.to_vec(),
        ));
        data = &data[newline + 2 + length..];
    }
    entries
}

#[test]
fn sampled_flag_combinations_match_rg() {
    let path = golden_path("matrix");
    if std::env::var_os("NEOG_REGEN_GOLDEN").is_some() {
        let mut golden = Vec::new();
        for args in combinations() {
            if let Some(output) = run_rg(&args) {
                golden.extend(encode(&args, &output));
            }
        }
        ok(std::fs::write(&path, golden), "write the matrix golden");
    }
    let entries = decode(&ok(std::fs::read(&path), "read the matrix golden"));
    assert!(
        entries.len() > 200,
        "the matrix keeps at least 200 combinations"
    );
    let mut failures = Vec::new();
    for (args, expected) in &entries {
        let actual = print(args);
        if actual != *expected {
            failures.push(format!(
                "rg {}\n--- actual\n{:?}\n--- expected\n{:?}\n",
                args.join(" "),
                String::from_utf8_lossy(&actual),
                String::from_utf8_lossy(expected)
            ));
        }
    }
    let shown: Vec<_> = failures.iter().take(8).cloned().collect();
    assert!(
        failures.is_empty(),
        "{} of {} combinations differ\n{}",
        failures.len(),
        entries.len(),
        shown.join("\n")
    );
}
