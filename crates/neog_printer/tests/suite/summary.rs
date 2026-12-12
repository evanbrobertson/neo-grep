//! `SummaryPrinter` against `rg`.

use neog_common::{BinaryMode, ColorChoice, PrinterConfig, SummaryKind};
use neog_printer::SummaryPrinter;

use crate::fixtures::{a, b, bin, noeol, nul, walked_a, walked_bin};
use crate::harness::{Input, Search, assert_bytes_eq, golden, normalize_times, run};

fn check(name: &str, args: &[&str], inputs: &[Input], search: Search, config: &PrinterConfig) {
    let SummaryOutput(kind) = SummaryOutput::of(config);
    let mut printer = SummaryPrinter::new(config, kind);
    let actual = normalize_times(&run(&mut printer, inputs, &search));
    let stdin = inputs
        .iter()
        .find(|input| input.stdin)
        .map(|input| input.bytes);
    let expected = normalize_times(&golden(name, args, stdin));
    assert_bytes_eq(&actual, &expected, name);
}

/// The summary kind that a config selects.
struct SummaryOutput(SummaryKind);

impl SummaryOutput {
    fn of(config: &PrinterConfig) -> Self {
        match config.output_mode {
            neog_common::OutputMode::Summary(kind) => Self(kind),
            other => panic!("not a summary config: {other:?}"),
        }
    }
}

fn cfg(kind: SummaryKind, edit: impl FnOnce(&mut PrinterConfig)) -> PrinterConfig {
    let mut config = PrinterConfig {
        output_mode: neog_common::OutputMode::Summary(kind),
        ..PrinterConfig::default()
    };
    edit(&mut config);
    config
}

fn find(edit: impl FnOnce(&mut Search)) -> Search {
    let mut search = Search {
        at_least_one: true,
        ..Search::default()
    };
    edit(&mut search);
    search
}

macro_rules! parity {
    ($name:ident, [$($arg:expr),+], [$($input:expr),+], $search:expr, $config:expr) => {
        #[test]
        fn $name() {
            check(stringify!($name), &[$($arg),+], &[$($input),+], $search, &$config);
        }
    };
}

use SummaryKind::{Count, CountMatches, FilesWithMatches, FilesWithoutMatch, Quiet};

parity!(
    sum_count_multi,
    ["-c", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(Count, |c| c.with_filename = true)
);
parity!(
    sum_count_single,
    ["-c", "foo", "noeol.txt"],
    [noeol()],
    find(|_| {}),
    cfg(Count, |_| {})
);
parity!(
    sum_count_null_path,
    ["-0", "-c", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(Count, |c| {
        c.with_filename = true;
        c.null_path_separator = true;
    })
);
parity!(
    sum_count_color,
    ["--color=always", "-c", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(Count, |c| {
        c.with_filename = true;
        c.color_choice = ColorChoice::Always;
    })
);
parity!(
    sum_count_zero_hidden,
    ["-c", "zzz", "a.txt"],
    [a()],
    find(|s| s.needle = "zzz"),
    cfg(Count, |_| {})
);
parity!(
    sum_count_include_zero,
    ["-c", "--include-zero", "zzz", "a.txt"],
    [a()],
    find(|s| s.needle = "zzz"),
    cfg(Count, |c| c.include_zero = true)
);
parity!(
    sum_count_invert,
    ["-c", "-v", "foo", "a.txt"],
    [a()],
    find(|s| s.invert = true),
    cfg(Count, |_| {})
);
parity!(
    sum_count_matches,
    ["--count-matches", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(CountMatches, |c| c.with_filename = true)
);
parity!(
    sum_count_matches_invert,
    ["--count-matches", "-v", "foo", "a.txt"],
    [a()],
    find(|s| s.invert = true),
    cfg(CountMatches, |_| {})
);
parity!(
    sum_files_with_matches,
    ["-l", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(FilesWithMatches, |_| {})
);
parity!(
    sum_files_with_matches_color,
    ["--color=always", "-l", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(FilesWithMatches, |c| c.color_choice = ColorChoice::Always)
);
parity!(
    sum_files_with_matches_null,
    ["-0", "-l", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(FilesWithMatches, |c| c.null_path_separator = true)
);
parity!(
    sum_files_without_match,
    ["--files-without-match", "zzz", "a.txt", "b.txt"],
    [a(), b()],
    find(|s| s.needle = "zzz"),
    cfg(FilesWithoutMatch, |_| {})
);
parity!(
    sum_files_without_match_none,
    ["--files-without-match", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(FilesWithoutMatch, |_| {})
);
parity!(
    sum_quiet,
    ["-q", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(Quiet, |_| {})
);
parity!(
    sum_crlf_files,
    ["--crlf", "-l", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(FilesWithMatches, |c| c.crlf = true)
);
parity!(
    sum_crlf_count,
    ["--crlf", "-c", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(Count, |c| {
        c.crlf = true;
        c.with_filename = true;
    })
);
parity!(
    sum_null_data_count,
    ["--null-data", "-c", "foo", "a.txt", "nul.txt"],
    [a(), nul()],
    find(|s| s.null_data = true),
    cfg(Count, |c| {
        c.null_data = true;
        c.with_filename = true;
    })
);
parity!(
    sum_stats_files,
    ["--stats", "-l", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(FilesWithMatches, |c| c.stats = true)
);
parity!(
    sum_stats_quiet,
    ["--stats", "-q", "foo", "b.txt"],
    [b()],
    find(|_| {}),
    cfg(Quiet, |c| c.stats = true)
);
parity!(
    sum_stats_no_match,
    ["--stats", "-c", "zzz", "b.txt"],
    [b()],
    find(|s| s.needle = "zzz"),
    cfg(Count, |c| c.stats = true)
);
parity!(
    sum_stats_count,
    ["--stats", "-c", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(Count, |c| c.stats = true)
);
parity!(
    sum_binary_explicit_count,
    ["-c", "foo", "bin.dat"],
    [bin()],
    find(|_| {}),
    cfg(Count, |_| {})
);
parity!(
    sum_binary_explicit_files,
    ["-l", "foo", "bin.dat"],
    [bin()],
    find(|_| {}),
    cfg(FilesWithMatches, |_| {})
);
parity!(
    sum_binary_explicit_without_match,
    ["--files-without-match", "foo", "bin.dat"],
    [bin()],
    find(|_| {}),
    cfg(FilesWithoutMatch, |_| {})
);
parity!(
    sum_binary_walked_is_skipped_with_zero,
    ["-c", "--include-zero", "foo", "dir2"],
    [walked_a(), walked_bin()],
    find(|_| {}),
    cfg(Count, |c| {
        c.with_filename = true;
        c.include_zero = true;
    })
);
parity!(
    sum_binary_walked_files_without_match,
    ["--files-without-match", "zzz", "dir2"],
    [walked_a(), walked_bin()],
    find(|s| s.needle = "zzz"),
    cfg(FilesWithoutMatch, |_| {})
);
parity!(
    sum_binary_text_mode,
    ["-a", "-c", "foo", "bin.dat"],
    [bin()],
    find(|s| s.binary = BinaryMode::Text),
    cfg(Count, |c| c.binary_mode = BinaryMode::Text)
);
parity!(
    sum_stdin_count,
    ["-c", "-H", "hi"],
    [Input::stdin(b"hi\nhi\n")],
    find(|s| s.needle = "hi"),
    cfg(Count, |c| c.with_filename = true)
);
parity!(
    sum_stdin_files,
    ["-l", "hi"],
    [Input::stdin(b"hi\n")],
    find(|s| s.needle = "hi"),
    cfg(FilesWithMatches, |_| {})
);
parity!(
    sum_path_separator,
    ["--path-separator=@", "-l", "foo", "dir/a.txt"],
    [crate::fixtures::dir_a()],
    find(|_| {}),
    cfg(FilesWithMatches, |c| c.path_separator = Some(b'@'))
);
