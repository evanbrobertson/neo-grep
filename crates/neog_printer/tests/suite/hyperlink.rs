//! `--hyperlink-format` output against `rg`. The golden files hold `@ROOT@` where `rg` wrote
//! the absolute path of the package directory.

use neog_common::{
    ColorChoice, ContextConfig, HyperlinkFormat, HyperlinkSegment, HyperlinkVariable, OutputMode,
    PrinterConfig, SummaryKind,
};
use neog_printer::{StandardPrinter, SummaryPrinter};

use crate::fixtures::{root_a, root_b, root_bin, root_ctx};
use crate::harness::{Input, Search, assert_bytes_eq, golden, normalize_times, run, to_u64};

/// The format that `--hyperlink-format=<name>` stands for.
fn format(name: &str) -> HyperlinkFormat {
    let template = match name {
        "zed" => "zed://file{path}:{line}:{column}",
        "vscode" => "vscode://file{path}:{line}:{column}",
        other => other,
    };
    let mut segments = Vec::new();
    for (index, piece) in template.split('{').enumerate() {
        let (variable, literal) = match (index, piece.split_once('}')) {
            (0, _) | (_, None) => (None, piece),
            (_, Some((variable, rest))) => (Some(variable), rest),
        };
        segments.extend(variable.map(|name| {
            HyperlinkSegment::Variable(match name {
                "path" => HyperlinkVariable::Path,
                "line" => HyperlinkVariable::Line,
                "column" => HyperlinkVariable::Column,
                "host" => HyperlinkVariable::Host,
                _ => HyperlinkVariable::WslPrefix,
            })
        }));
        if !literal.is_empty() {
            segments.push(HyperlinkSegment::Literal(literal.as_bytes().to_vec()));
        }
    }
    HyperlinkFormat { segments }
}

fn linked(name: &str, edit: impl FnOnce(&mut PrinterConfig)) -> PrinterConfig {
    let mut config = PrinterConfig {
        color_choice: ColorChoice::Always,
        hyperlink_format: format(name),
        with_filename: true,
        ..PrinterConfig::default()
    };
    edit(&mut config);
    config
}

fn check(name: &str, args: &[&str], inputs: &[Input], config: &PrinterConfig, search: Search) {
    let context = ContextConfig {
        before: to_u64(search.before),
        after: to_u64(search.after),
    };
    let actual = match config.output_mode {
        OutputMode::Summary(kind) => run(&mut SummaryPrinter::new(config, kind), inputs, &search),
        _ => run(&mut StandardPrinter::new(config, &context), inputs, &search),
    };
    let expected = golden(name, args, None);
    assert_bytes_eq(&normalize_times(&actual), &normalize_times(&expected), name);
}

const A: &str = "tests/fixtures/a.txt";
const B: &str = "tests/fixtures/b.txt";

#[test]
fn zed_links_every_line_prelude() {
    let args = [
        "--color=always",
        "--hyperlink-format=zed",
        "-n",
        "--column",
        "foo",
        A,
        B,
    ];
    let config = linked("zed", |c| {
        c.line_number = true;
        c.column = true;
    });
    check(
        "link_zed_lines",
        &args,
        &[root_a(), root_b()],
        &config,
        Search::default(),
    );
}

#[test]
fn zed_with_heading_links_heading_and_line_numbers() {
    let args = [
        "--color=always",
        "--hyperlink-format=zed",
        "-n",
        "--heading",
        "foo",
        A,
        B,
    ];
    let config = linked("zed", |c| {
        c.line_number = true;
        c.heading = true;
    });
    check(
        "link_zed_heading",
        &args,
        &[root_a(), root_b()],
        &config,
        Search::default(),
    );
}

#[test]
fn line_independent_format_links_only_the_heading() {
    let args = [
        "--color=always",
        "--hyperlink-format=file://{path}",
        "-n",
        "--heading",
        "-H",
        "foo",
        A,
    ];
    let config = linked("file://{path}", |c| {
        c.line_number = true;
        c.heading = true;
    });
    check(
        "link_file_heading",
        &args,
        &[root_a()],
        &config,
        Search::default(),
    );
}

#[test]
fn line_independent_format_links_the_whole_prelude() {
    let args = [
        "--color=always",
        "--hyperlink-format=file://{path}",
        "-n",
        "foo",
        A,
        B,
    ];
    let config = linked("file://{path}", |c| c.line_number = true);
    check(
        "link_file_lines",
        &args,
        &[root_a(), root_b()],
        &config,
        Search::default(),
    );
}

#[test]
fn only_matching_links_the_match_offset_prelude() {
    let args = [
        "--color=always",
        "--hyperlink-format=zed",
        "-o",
        "-b",
        "-H",
        "foo",
        A,
    ];
    let config = linked("zed", |c| {
        c.only_matching = true;
        c.byte_offset = true;
    });
    check(
        "link_zed_only_matching",
        &args,
        &[root_a()],
        &config,
        Search::default(),
    );
}

#[test]
fn vimgrep_links_each_match() {
    let args = [
        "--color=always",
        "--hyperlink-format=zed",
        "--vimgrep",
        "foo",
        A,
    ];
    let config = linked("zed", |c| {
        c.vimgrep = true;
        c.column = true;
        c.line_number = true;
    });
    check(
        "link_zed_vimgrep",
        &args,
        &[root_a()],
        &config,
        Search::default(),
    );
}

#[test]
fn context_lines_link_too() {
    let args = [
        "--color=always",
        "--hyperlink-format=zed",
        "-A1",
        "-n",
        "-H",
        "foo",
        "tests/fixtures/ctx.txt",
    ];
    let config = linked("zed", |c| c.line_number = true);
    let search = Search {
        after: 1,
        ..Search::default()
    };
    check("link_zed_context", &args, &[root_ctx()], &config, search);
}

#[test]
fn null_path_terminator_follows_the_link() {
    let args = [
        "--color=always",
        "--hyperlink-format=zed",
        "-0",
        "-n",
        "-H",
        "foo",
        B,
    ];
    let config = linked("zed", |c| {
        c.null_path_separator = true;
        c.line_number = true;
    });
    check(
        "link_zed_null_path",
        &args,
        &[root_b()],
        &config,
        Search::default(),
    );
}

#[test]
fn binary_message_links_the_path() {
    let args = [
        "--color=always",
        "--hyperlink-format=zed",
        "-H",
        "foo",
        "tests/fixtures/bin.dat",
    ];
    let config = linked("zed", |_| {});
    check(
        "link_zed_binary",
        &args,
        &[root_bin()],
        &config,
        Search::default(),
    );
}

#[test]
fn a_replaced_path_separator_breaks_the_link() {
    let args = [
        "--color=always",
        "--hyperlink-format=zed",
        "--path-separator=@",
        "-H",
        "foo",
        A,
    ];
    let config = linked("zed", |c| c.path_separator = Some(b'@'));
    check(
        "link_zed_path_separator",
        &args,
        &[root_a()],
        &config,
        Search::default(),
    );
}

#[test]
fn stats_do_not_count_escapes() {
    let args = [
        "--color=always",
        "--hyperlink-format=zed",
        "--stats",
        "-n",
        "foo",
        A,
        B,
    ];
    let config = linked("zed", |c| {
        c.stats = true;
        c.line_number = true;
    });
    check(
        "link_zed_stats",
        &args,
        &[root_a(), root_b()],
        &config,
        Search::default(),
    );
}

#[test]
fn count_and_files_link_the_path() {
    let counted = linked("zed", |c| {
        c.output_mode = OutputMode::Summary(SummaryKind::Count);
    });
    let args = [
        "--color=always",
        "--hyperlink-format=zed",
        "-c",
        "foo",
        A,
        B,
    ];
    check(
        "link_zed_count",
        &args,
        &[root_a(), root_b()],
        &counted,
        Search::default(),
    );
    let listed = linked("zed", |c| {
        c.output_mode = OutputMode::Summary(SummaryKind::FilesWithMatches);
    });
    let args = [
        "--color=always",
        "--hyperlink-format=zed",
        "-l",
        "foo",
        A,
        B,
    ];
    check(
        "link_zed_files",
        &args,
        &[root_a(), root_b()],
        &listed,
        Search::default(),
    );
}

#[test]
fn no_colour_means_no_link() {
    let args = ["--color=never", "--hyperlink-format=zed", "-n", "foo", A, B];
    let config = linked("zed", |c| {
        c.line_number = true;
        c.color_choice = ColorChoice::Never;
    });
    check(
        "link_zed_never",
        &args,
        &[root_a(), root_b()],
        &config,
        Search::default(),
    );
}

#[test]
fn files_mode_prints_coloured_linked_paths() {
    let config = linked("zed", |_| {});
    let mut out = Vec::new();
    let mut printer = neog_printer::FilesPrinter::new(&config);
    printer.write_entry(std::path::Path::new(A), &mut out);
    printer.write_entry(std::path::Path::new(B), &mut out);
    let args = ["--files", "--color=always", "--hyperlink-format=zed", A, B];
    assert_bytes_eq(&out, &golden("link_files", &args, None), "link_files");
    let null = PrinterConfig {
        null_path_separator: true,
        color_choice: ColorChoice::Always,
        ..PrinterConfig::default()
    };
    let mut out = Vec::new();
    neog_printer::FilesPrinter::new(&null).write_entry(std::path::Path::new(A), &mut out);
    let args = ["--files", "-0", "--color=always", A];
    assert_bytes_eq(&out, &golden("files_null", &args, None), "files_null");
}
