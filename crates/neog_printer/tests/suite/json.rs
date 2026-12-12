//! `JsonPrinter` against `rg --json`.

use neog_common::{BinaryMode, PrinterConfig, ReplacementTemplate};
use neog_printer::JsonPrinter;

use crate::fixtures::{
    ESCAPES, INVALID, UTF8, a, b, bin, crlf, ctx, noeol, nul, walked_a, walked_bin,
};
use crate::harness::{Input, Search, assert_bytes_eq, golden, normalize_times, run};

fn check(name: &str, args: &[&str], inputs: &[Input], search: Search, config: &PrinterConfig) {
    let mut printer = JsonPrinter::new(config);
    let actual = normalize_times(&run(&mut printer, inputs, &search));
    let stdin = inputs
        .iter()
        .find(|input| input.stdin)
        .map(|input| input.bytes);
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    let expected = normalize_times(&golden(name, &full, stdin));
    assert_bytes_eq(&actual, &expected, name);
}

fn cfg(edit: impl FnOnce(&mut PrinterConfig)) -> PrinterConfig {
    let mut config = PrinterConfig {
        output_mode: neog_common::OutputMode::Json,
        ..PrinterConfig::default()
    };
    edit(&mut config);
    config
}

fn find(edit: impl FnOnce(&mut Search)) -> Search {
    let mut search = Search::default();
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

parity!(
    json_plain,
    ["foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(|_| {})
);
parity!(
    json_two_files,
    ["foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(|_| {})
);
parity!(
    json_no_match,
    ["qqqq", "b.txt"],
    [b()],
    find(|s| s.needle = "qqqq"),
    cfg(|_| {})
);
parity!(
    json_replace,
    ["-r", "[$0]", "foo", "b.txt"],
    [b()],
    find(|_| {}),
    cfg(|c| c.replacement = Some(ReplacementTemplate::parse(b"[$0]")))
);
parity!(
    json_replace_group,
    ["-r", "<$1>", "f(oo)", "a.txt"],
    [a()],
    find(|s| s.needle = "f(oo)"),
    cfg(|c| c.replacement = Some(ReplacementTemplate::parse(b"<$1>")))
);
parity!(
    json_context,
    ["-A1", "foo", "ctx.txt"],
    [ctx()],
    find(|s| s.after = 1),
    cfg(|_| {})
);
parity!(
    json_invert_passthru,
    ["-v", "--passthru", "foo", "b.txt"],
    [b()],
    find(|s| {
        s.invert = true;
        s.passthru = true;
    }),
    cfg(|_| {})
);
parity!(
    json_invert_passthru_replace,
    ["-v", "--passthru", "-r", "X", "foo", "b.txt"],
    [b()],
    find(|s| {
        s.invert = true;
        s.passthru = true;
    }),
    cfg(|c| c.replacement = Some(ReplacementTemplate::parse(b"X")))
);
parity!(
    json_invalid_utf8,
    ["foo", "inv.txt"],
    [Input::file("inv.txt", INVALID)],
    find(|_| {}),
    cfg(|_| {})
);
parity!(
    json_escapes,
    ["foo", "esc.txt"],
    [Input::file("esc.txt", ESCAPES)],
    find(|_| {}),
    cfg(|_| {})
);
parity!(
    json_utf8,
    ["foo", "utf8.txt"],
    [Input::file("utf8.txt", UTF8)],
    find(|_| {}),
    cfg(|_| {})
);
parity!(
    json_crlf,
    ["--crlf", "foo", "crlf.txt"],
    [crlf()],
    find(|_| {}),
    cfg(|c| c.crlf = true)
);
parity!(
    json_crlf_without_flag,
    ["foo", "crlf.txt"],
    [crlf()],
    find(|_| {}),
    cfg(|_| {})
);
parity!(
    json_null_data,
    ["--null-data", "foo", "nul.txt"],
    [nul()],
    find(|s| s.null_data = true),
    cfg(|c| c.null_data = true)
);
parity!(
    json_no_final_newline,
    ["foo", "noeol.txt"],
    [noeol()],
    find(|_| {}),
    cfg(|_| {})
);
parity!(
    json_stdin,
    ["hi"],
    [Input::stdin(b"hi\n")],
    find(|s| s.needle = "hi"),
    cfg(|_| {})
);
parity!(
    json_binary_explicit,
    ["foo", "bin.dat"],
    [bin()],
    find(|_| {}),
    cfg(|_| {})
);
parity!(
    json_binary_text,
    ["-a", "foo", "bin.dat"],
    [bin()],
    find(|s| s.binary = BinaryMode::Text),
    cfg(|c| c.binary_mode = BinaryMode::Text)
);
parity!(
    json_binary_walked_is_skipped,
    ["foo", "dir2"],
    [walked_a(), walked_bin()],
    find(|_| {}),
    cfg(|_| {})
);
