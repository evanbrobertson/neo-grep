//! Printer settings: output modes, separators, colours, hyperlinks, replacements.

use neog_common::{
    ColorScope, ColorSpec, ColorValue, HyperlinkSegment, HyperlinkVariable, OutputMode, SummaryKind,
};

use crate::common::{TempDir, parse};

fn mode_of(args: &[&str]) -> OutputMode {
    let mut all = args.to_vec();
    all.push("x");
    parse(&all).printer.output_mode
}

#[test]
fn output_modes_map_to_printers() {
    assert_eq!(mode_of(&[]), OutputMode::Standard);
    assert_eq!(mode_of(&["-c"]), OutputMode::Summary(SummaryKind::Count));
    assert_eq!(
        mode_of(&["--count-matches"]),
        OutputMode::Summary(SummaryKind::CountMatches)
    );
    assert_eq!(
        mode_of(&["-l"]),
        OutputMode::Summary(SummaryKind::FilesWithMatches)
    );
    assert_eq!(
        mode_of(&["--files-without-match"]),
        OutputMode::Summary(SummaryKind::FilesWithoutMatch)
    );
    assert_eq!(mode_of(&["-q"]), OutputMode::Summary(SummaryKind::Quiet));
    assert_eq!(mode_of(&["--json"]), OutputMode::Json);
}

#[test]
fn count_modes_adjust_to_other_flags() {
    assert_eq!(
        mode_of(&["-c", "-o"]),
        OutputMode::Summary(SummaryKind::CountMatches)
    );
    assert_eq!(
        mode_of(&["-o", "-c"]),
        OutputMode::Summary(SummaryKind::CountMatches)
    );
    assert_eq!(
        mode_of(&["--count-matches", "-v"]),
        OutputMode::Summary(SummaryKind::Count)
    );
    assert_eq!(
        mode_of(&["-c", "-v"]),
        OutputMode::Summary(SummaryKind::Count)
    );
    for flags in [
        ["-c", "-v", "-o"],
        ["-o", "-v", "-c"],
        ["-v", "--count-matches", "-o"],
        ["-o", "--count-matches", "-v"],
    ] {
        assert_eq!(
            mode_of(&flags),
            OutputMode::Summary(SummaryKind::Count),
            "{flags:?}"
        );
    }
    assert_eq!(
        mode_of(&["-q", "-c"]),
        OutputMode::Summary(SummaryKind::Quiet)
    );
    assert_eq!(
        mode_of(&["-q", "--json"]),
        OutputMode::Summary(SummaryKind::Quiet)
    );
}

#[test]
fn stats_come_from_the_flag_or_json_in_a_search() {
    assert!(!parse(&["x"]).printer.stats);
    assert!(parse(&["--stats", "x"]).printer.stats);
    assert!(!parse(&["--stats", "--no-stats", "x"]).printer.stats);
    assert!(parse(&["--json", "x"]).printer.stats);
    assert!(!parse(&["--files", "--stats"]).printer.stats);
    assert!(parse(&["-l", "--stats", "x"]).printer.stats);
}

#[test]
fn line_number_need_follows_the_printer() {
    assert!(!parse(&["x"]).search.need_line_numbers);
    assert!(parse(&["-n", "x"]).search.need_line_numbers);
    assert!(parse(&["--vimgrep", "x"]).search.need_line_numbers);
    assert!(!parse(&["-c", "-n", "x"]).search.need_line_numbers);
    assert!(parse(&["--json", "x"]).search.need_line_numbers);
}

#[test]
fn the_arena_is_sized_by_the_output_mode() {
    let arena = |args: &[&str]| {
        let mut all = args.to_vec();
        all.push("x");
        parse(&all).search.io_arena_config()
    };
    for flags in [&["-l"][..], &["-c"], &["-q"], &["--files-without-match"]] {
        let config = arena(flags);
        assert!(config.is_summary && !config.needs_spans, "{flags:?}");
    }
    assert!(arena(&["--count-matches"]).needs_spans);
    for flags in [
        &["--json"][..],
        &["-o"],
        &["--vimgrep"],
        &["--column"],
        &["--color=always"],
    ] {
        let config = arena(flags);
        assert!(!config.is_summary && config.needs_spans, "{flags:?}");
    }
    assert!(arena(&["-r", "<$1>"]).needs_spans);
    let plain = arena(&["-n"]);
    assert!(!plain.is_summary && !plain.needs_spans);
}

#[test]
fn replacement_needs_captures_only_when_it_uses_them() {
    let parsed = parse(&["-r", "$1-$name", "x"]);
    assert!(parsed.search.need_captures && parsed.printer.replacement.is_some());
    assert!(!parse(&["-r", "plain", "x"]).search.need_captures);
    assert!(!parse(&["-r", "$$1", "x"]).search.need_captures);
    assert!(!parse(&["-r", "$1", "-c", "x"]).search.need_captures);
    for mode in ["--json", "--stats"] {
        assert!(
            parse(&["-r", "<$1>", mode, "x"]).search.need_captures,
            "{mode}"
        );
    }
    assert!(
        !parse(&["-r", "<$1>", "--json", "-c", "x"])
            .search
            .need_captures
    );
    assert!(!parse(&["x"]).search.need_captures && parse(&["x"]).printer.replacement.is_none());
}

#[test]
fn separators_are_unescaped() {
    let printer = parse(&[
        "--field-match-separator",
        "\\x41\\t",
        "--field-context-separator=",
        "--context-separator",
        "\\n==",
        "x",
    ])
    .printer;
    assert_eq!(printer.field_match_separator, b"A\t");
    assert!(printer.field_context_separator.is_empty());
    assert_eq!(printer.context_separator.as_deref(), Some(&b"\n=="[..]));
    let printer = parse(&["--no-context-separator", "x"]).printer;
    assert_eq!(printer.context_separator, None);
    let printer = parse(&["--no-context-separator", "--context-separator=--", "x"]).printer;
    assert_eq!(printer.context_separator.as_deref(), Some(&b"--"[..]));
    let printer = parse(&["--context-separator", "", "x"]).printer;
    assert_eq!(printer.context_separator.as_deref(), Some(&b""[..]));
}

#[test]
fn simple_printer_flags() {
    let printer = parse(&[
        "-b",
        "-o",
        "-0",
        "--trim",
        "--include-zero",
        "--max-columns-preview",
        "x",
    ])
    .printer;
    assert!(printer.byte_offset && printer.only_matching && printer.null_path_separator);
    assert!(printer.trim_ascii && printer.include_zero && printer.max_columns_preview);
    let printer = parse(&["-b", "--no-byte-offset", "--trim", "--no-trim", "x"]).printer;
    assert!(!printer.byte_offset && !printer.trim_ascii);
    assert_eq!(parse(&["-M", "80", "x"]).printer.max_columns, Some(80));
    assert_eq!(parse(&["-M", "0", "x"]).printer.max_columns, None);
    assert_eq!(
        parse(&["-M", "80", "-M", "0", "x"]).printer.max_columns,
        None
    );
    let printer = parse(&["--no-messages", "--no-ignore-messages", "x"]).printer;
    assert!(printer.no_messages && printer.no_ignore_messages);
    assert!(
        !parse(&["--no-messages", "--messages", "x"])
            .printer
            .no_messages
    );
}

fn spec_for(args: &[&str], scope: ColorScope) -> Option<ColorSpec> {
    let mut all = args.to_vec();
    all.push("x");
    parse(&all)
        .printer
        .color_specs
        .into_iter()
        .find(|spec| spec.scope == scope)
}

#[test]
fn colours_report_only_what_differs_from_the_defaults() {
    assert!(parse(&["x"]).printer.color_specs.is_empty());
    assert!(
        parse(&["--colors", "match:fg:red", "x"])
            .printer
            .color_specs
            .is_empty()
    );
    let spec = spec_for(&["--colors", "match:fg:blue"], ColorScope::Match).unwrap();
    assert_eq!(spec.foreground, ColorValue::Ansi(4));
    assert!(spec.bold, "the default bold stays");
    let spec = spec_for(&["--colors", "match:none"], ColorScope::Match).unwrap();
    assert_eq!(spec, ColorSpec::plain(ColorScope::Match));
}

#[test]
fn colour_arguments_accumulate_in_order() {
    let args = [
        "--colors",
        "line:fg:0x10",
        "--colors",
        "line:bg:1,2,3",
        "--colors",
        "line:style:underline",
        "--colors",
        "line:style:italic",
        "--colors",
        "line:style:noitalic",
        "--colors",
        "highlight:bg:yellow",
        "--colors",
        "highlight:fg:black",
    ];
    let line = spec_for(&args, ColorScope::Line).unwrap();
    assert_eq!(line.foreground, ColorValue::Ansi(16));
    assert_eq!(line.background, ColorValue::Rgb(1, 2, 3));
    assert!(line.underline && !line.italic);
    let highlight = spec_for(&args, ColorScope::Highlight).unwrap();
    assert_eq!(highlight.foreground, ColorValue::Ansi(0));
    assert_eq!(highlight.background, ColorValue::Ansi(3));
    let path = spec_for(
        &["--colors", "path:none", "--colors", "path:fg:green"],
        ColorScope::Path,
    );
    assert_eq!(path.unwrap().foreground, ColorValue::Ansi(2));
}

fn format_of(value: &str) -> Vec<HyperlinkSegment> {
    parse(&["--hyperlink-format", value, "x"])
        .printer
        .hyperlink_format
        .segments
}

#[test]
fn hyperlink_aliases_expand() {
    use HyperlinkSegment::{Literal, Variable};
    use HyperlinkVariable::{Column, Line, Path};
    assert_eq!(
        format_of("zed"),
        [
            Literal(b"zed://file".to_vec()),
            Variable(Path),
            Literal(b":".to_vec()),
            Variable(Line),
            Literal(b":".to_vec()),
            Variable(Column)
        ]
    );
    for alias in [
        "default",
        "file",
        "grep+",
        "kitty",
        "macvim",
        "textmate",
        "vscode",
        "vscode-insiders",
        "vscodium",
        "cursor",
        "zed",
    ] {
        assert!(!format_of(alias).is_empty(), "{alias}");
    }
    assert!(format_of("none").is_empty());
    assert!(format_of("").is_empty());
    assert!(parse(&["x"]).printer.hyperlink_format.segments.is_empty());
}

#[test]
fn custom_hyperlink_formats_parse_variables_and_escapes() {
    use HyperlinkSegment::{Literal, Variable};
    use HyperlinkVariable::{Host, Path};
    assert_eq!(
        format_of("file://{host}{path}{{}}"),
        [
            Literal(b"file://".to_vec()),
            Variable(Host),
            Variable(Path),
            Literal(b"{}".to_vec())
        ]
    );
}

#[cfg(unix)]
#[test]
fn the_hostname_comes_from_the_program_and_only_for_formats_that_use_it() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("hostname");
    let script = dir.write("host.sh", b"#!/bin/sh\necho '  myhost.example  '\n");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bin = format!("--hostname-bin={script}");
    let parsed = parse(&["--hyperlink-format=file", &bin, "x"]);
    assert_eq!(parsed.printer.hyperlink_hostname, b"myhost.example");
    let parsed = parse(&["--hyperlink-format=zed", &bin, "x"]);
    assert!(
        parsed.printer.hyperlink_hostname.is_empty(),
        "zed has no host variable"
    );
    let parsed = parse(&[
        "--hyperlink-format=file",
        "--hostname-bin=/nonexistent/prog",
        "x",
    ]);
    assert!(
        parsed.printer.hyperlink_format.is_enabled(),
        "a bad program falls back"
    );
}
