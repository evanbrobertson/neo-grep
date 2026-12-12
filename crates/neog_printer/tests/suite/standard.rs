//! `StandardPrinter` against `rg`. Every case names the `rg` arguments its golden file holds.

use neog_common::{BinaryMode, ColorChoice, ColorScope, ColorSpec, ColorValue, ContextConfig};
use neog_common::{PrinterConfig, ReplacementTemplate};
use neog_printer::StandardPrinter;

use crate::fixtures::{a, b, bin, crlf, ctx, dir_a, long, mixed, noeol, nul, walked_a, walked_bin};
use crate::harness::{Input, Search, assert_bytes_eq, golden, normalize_times, run, to_u64};

/// Runs the case and compares with the golden output of `rg <args>`.
fn check(name: &str, args: &[&str], inputs: &[Input], search: Search, config: &PrinterConfig) {
    let context = ContextConfig {
        before: to_u64(search.before),
        after: to_u64(search.after),
    };
    let mut printer = StandardPrinter::new(config, &context);
    let actual = normalize_times(&run(&mut printer, inputs, &search));
    let stdin = inputs
        .iter()
        .find(|input| input.stdin)
        .map(|input| input.bytes);
    let expected = normalize_times(&golden(name, args, stdin));
    assert_bytes_eq(&actual, &expected, name);
}

fn cfg(edit: impl FnOnce(&mut PrinterConfig)) -> PrinterConfig {
    let mut config = PrinterConfig::default();
    edit(&mut config);
    config
}

fn find(edit: impl FnOnce(&mut Search)) -> Search {
    let mut search = Search::default();
    edit(&mut search);
    search
}

fn spec(scope: ColorScope, edit: impl FnOnce(&mut ColorSpec)) -> ColorSpec {
    let mut spec = ColorSpec::plain(scope);
    edit(&mut spec);
    spec
}

/// Defines a test named `$name` that compares `$inputs` printed under `$config` with the
/// golden output of `rg $args`.
macro_rules! parity {
    ($name:ident, [$($arg:expr),+], [$($input:expr),+], $search:expr, $config:expr) => {
        #[test]
        fn $name() {
            check(stringify!($name), &[$($arg),+], &[$($input),+], $search, &$config);
        }
    };
}

parity!(
    std_plain,
    ["foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(|_| {})
);
parity!(
    std_multi,
    ["foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(|c| c.with_filename = true)
);
/// The configuration of a search that names its files: `path:text`, or `path:number:text`.
fn path_cfg(numbers: bool, edit: impl FnOnce(&mut PrinterConfig)) -> PrinterConfig {
    cfg(|c| {
        c.with_filename = true;
        c.line_number = numbers;
        edit(c);
    })
}

parity!(
    std_path_numbers,
    ["-n", "-H", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    path_cfg(true, |_| {})
);
parity!(
    std_path_mixed_line_ends,
    ["--crlf", "-H", "foo", "mixed.txt", "a.txt"],
    [mixed(), a()],
    find(|_| {}),
    path_cfg(false, |c| c.crlf = true)
);
parity!(
    std_path_mixed_line_ends_numbers,
    ["--crlf", "-n", "-H", "foo", "mixed.txt", "a.txt"],
    [mixed(), a()],
    find(|_| {}),
    path_cfg(true, |c| c.crlf = true)
);
parity!(
    std_path_mixed_line_ends_without_crlf_flag,
    ["-H", "foo", "mixed.txt", "crlf.txt"],
    [mixed(), crlf()],
    find(|_| {}),
    path_cfg(false, |_| {})
);
parity!(
    std_path_null_data,
    ["--null-data", "-H", "foo", "nul.txt", "a.txt"],
    [nul(), a()],
    find(|s| s.null_data = true),
    path_cfg(false, |c| c.null_data = true)
);
parity!(
    std_path_null_data_numbers,
    ["--null-data", "-n", "-H", "foo", "nul.txt", "a.txt"],
    [nul(), a()],
    find(|s| s.null_data = true),
    path_cfg(true, |c| c.null_data = true)
);
parity!(
    std_path_no_final_newline,
    ["-H", "foo", "noeol.txt", "a.txt"],
    [noeol(), a()],
    find(|_| {}),
    path_cfg(false, |_| {})
);
parity!(
    std_path_no_final_newline_numbers,
    ["-n", "-H", "foo", "noeol.txt", "a.txt"],
    [noeol(), a()],
    find(|_| {}),
    path_cfg(true, |_| {})
);
parity!(
    std_path_one_file_with_and_without_numbers,
    ["-H", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    path_cfg(false, |_| {})
);
parity!(
    std_path_field_separator,
    [
        "--field-match-separator",
        "=",
        "-n",
        "foo",
        "a.txt",
        "b.txt"
    ],
    [a(), b()],
    find(|_| {}),
    path_cfg(true, |c| c.field_match_separator = b"=".to_vec())
);
parity!(
    std_path_field_separator_without_numbers,
    ["--field-match-separator", "=>", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    path_cfg(false, |c| c.field_match_separator = b"=>".to_vec())
);
parity!(
    std_path_separator_replaced,
    ["--path-separator", "#", "-n", "foo", "dir/a.txt", "b.txt"],
    [dir_a(), b()],
    find(|_| {}),
    path_cfg(true, |c| c.path_separator = Some(b'#'))
);
parity!(
    std_heading_lines_after_the_first,
    ["--heading", "-H", "foo", "a.txt", "mixed.txt"],
    [a(), mixed()],
    find(|_| {}),
    path_cfg(false, |c| c.heading = true)
);
parity!(
    std_heading_mixed_line_ends_numbers,
    [
        "--crlf",
        "--heading",
        "-n",
        "-H",
        "foo",
        "mixed.txt",
        "noeol.txt"
    ],
    [mixed(), noeol()],
    find(|_| {}),
    path_cfg(true, |c| {
        c.heading = true;
        c.crlf = true;
    })
);
parity!(
    std_binary_flag_with_path,
    ["--binary", "-H", "foo", "bin.dat"],
    [bin()],
    find(|s| s.binary = BinaryMode::Convert),
    path_cfg(false, |c| c.binary_mode = BinaryMode::Convert)
);
parity!(
    std_binary_flag_with_path_after_text_file,
    ["--binary", "-n", "-H", "foo", "a.txt", "bin.dat"],
    [a(), bin()],
    find(|s| s.binary = BinaryMode::Convert),
    path_cfg(true, |c| c.binary_mode = BinaryMode::Convert)
);

parity!(
    std_heading_numbers,
    ["-n", "--heading", "-H", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(|c| {
        c.with_filename = true;
        c.heading = true;
        c.line_number = true;
    })
);
parity!(
    std_column_offset,
    ["-n", "-b", "--column", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(|c| {
        c.line_number = true;
        c.byte_offset = true;
        c.column = true;
    })
);
parity!(
    std_only_matching,
    ["-o", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(|c| c.only_matching = true)
);
parity!(
    std_only_matching_offsets,
    ["-n", "-b", "-o", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(|c| {
        c.only_matching = true;
        c.line_number = true;
        c.byte_offset = true;
    })
);
parity!(
    std_column_only_matching,
    ["--column", "-o", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(|c| {
        c.only_matching = true;
        c.column = true;
        c.line_number = true;
    })
);
parity!(
    std_color_default,
    ["--color=always", "-H", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(|c| {
        c.with_filename = true;
        c.color_choice = ColorChoice::Always;
    })
);
parity!(
    std_color_heading,
    [
        "--color=always",
        "-n",
        "--heading",
        "-H",
        "foo",
        "a.txt",
        "b.txt"
    ],
    [a(), b()],
    find(|_| {}),
    cfg(|c| {
        c.with_filename = true;
        c.heading = true;
        c.line_number = true;
        c.color_choice = ColorChoice::Always;
    })
);
parity!(
    std_color_numbers_offsets,
    ["--color=always", "-n", "-b", "--column", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(|c| {
        c.line_number = true;
        c.byte_offset = true;
        c.column = true;
        c.color_choice = ColorChoice::Always;
    })
);
parity!(
    std_color_only_matching,
    ["--color=always", "-o", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(|c| {
        c.only_matching = true;
        c.color_choice = ColorChoice::Always;
    })
);
parity!(
    std_color_background_reset,
    [
        "--color=always",
        "--colors",
        "match:bg:blue",
        "foo",
        "a.txt"
    ],
    [a()],
    find(|_| {}),
    cfg(|c| {
        c.color_choice = ColorChoice::Always;
        c.color_specs = vec![spec(ColorScope::Match, |s| {
            s.foreground = ColorValue::Ansi(1);
            s.bold = true;
            s.background = ColorValue::Ansi(4);
        })];
    })
);
parity!(
    std_color_scopes_cleared,
    [
        "--color=always",
        "--colors",
        "match:bg:blue",
        "--colors",
        "path:none",
        "--colors",
        "line:none",
        "-n",
        "foo",
        "a.txt"
    ],
    [a()],
    find(|_| {}),
    cfg(|c| {
        c.line_number = true;
        c.color_choice = ColorChoice::Always;
        c.color_specs = vec![
            spec(ColorScope::Match, |s| {
                s.foreground = ColorValue::Ansi(1);
                s.bold = true;
                s.background = ColorValue::Ansi(4);
            }),
            ColorSpec::plain(ColorScope::Path),
            ColorSpec::plain(ColorScope::Line),
        ];
    })
);
parity!(
    std_color_line_and_column,
    [
        "--color=always",
        "--colors",
        "line:bg:red",
        "--colors",
        "column:fg:yellow",
        "--column",
        "-n",
        "foo",
        "a.txt"
    ],
    [a()],
    find(|_| {}),
    cfg(|c| {
        c.line_number = true;
        c.column = true;
        c.color_choice = ColorChoice::Always;
        c.color_specs = vec![
            spec(ColorScope::Line, |s| {
                s.foreground = ColorValue::Ansi(2);
                s.background = ColorValue::Ansi(1);
            }),
            spec(ColorScope::Column, |s| s.foreground = ColorValue::Ansi(3)),
        ];
    })
);
parity!(
    std_color_highlight,
    [
        "--color=always",
        "--colors",
        "highlight:bg:yellow",
        "foo",
        "a.txt"
    ],
    [a()],
    find(|_| {}),
    cfg(|c| {
        c.color_choice = ColorChoice::Always;
        c.color_specs = vec![spec(ColorScope::Highlight, |s| {
            s.background = ColorValue::Ansi(3);
        })];
    })
);
parity!(
    std_color_rgb_and_styles,
    [
        "--color=always",
        "--colors",
        "match:style:intense",
        "--colors",
        "match:fg:0,255,0",
        "--colors",
        "path:fg:blue",
        "--colors",
        "path:style:underline",
        "--colors",
        "path:style:italic",
        "--colors",
        "match:bg:0x10,0x20,0x30",
        "-H",
        "-n",
        "foo",
        "b.txt"
    ],
    [b()],
    find(|_| {}),
    cfg(|c| {
        c.with_filename = true;
        c.line_number = true;
        c.color_choice = ColorChoice::Always;
        c.color_specs = vec![
            spec(ColorScope::Match, |s| {
                s.intense = true;
                s.bold = true;
                s.foreground = ColorValue::Rgb(0, 255, 0);
                s.background = ColorValue::Rgb(16, 32, 48);
            }),
            spec(ColorScope::Path, |s| {
                s.foreground = ColorValue::Ansi(4);
                s.underline = true;
                s.italic = true;
            }),
        ];
    })
);
parity!(
    std_color_match_none,
    ["--color=always", "--colors", "match:none", "foo", "b.txt"],
    [b()],
    find(|_| {}),
    cfg(|c| {
        c.color_choice = ColorChoice::Always;
        c.color_specs = vec![ColorSpec::plain(ColorScope::Match)];
    })
);

fn ctx_cfg(edit: impl FnOnce(&mut PrinterConfig)) -> PrinterConfig {
    cfg(|c| {
        c.line_number = true;
        edit(c);
    })
}

parity!(
    std_context_after,
    ["-n", "-A1", "foo", "ctx.txt"],
    [ctx()],
    find(|s| s.after = 1),
    ctx_cfg(|_| {})
);
parity!(
    std_context_before_multi,
    ["-n", "-B1", "foo", "a.txt", "ctx.txt"],
    [a(), ctx()],
    find(|s| s.before = 1),
    ctx_cfg(|c| c.with_filename = true)
);
parity!(
    std_context_after_multi,
    ["-A1", "foo", "a.txt", "ctx.txt"],
    [a(), ctx()],
    find(|s| s.after = 1),
    cfg(|c| c.with_filename = true)
);
parity!(
    std_context_heading,
    ["-A1", "--heading", "-H", "foo", "a.txt", "ctx.txt"],
    [a(), ctx()],
    find(|s| s.after = 1),
    cfg(|c| {
        c.with_filename = true;
        c.heading = true;
    })
);
parity!(
    std_context_no_separator,
    ["-A1", "--no-context-separator", "foo", "a.txt", "ctx.txt"],
    [a(), ctx()],
    find(|s| s.after = 1),
    cfg(|c| {
        c.with_filename = true;
        c.context_separator = None;
    })
);
parity!(
    std_context_custom_separator,
    ["-A1", "--context-separator=XX", "foo", "a.txt", "ctx.txt"],
    [a(), ctx()],
    find(|s| s.after = 1),
    cfg(|c| {
        c.with_filename = true;
        c.context_separator = Some(b"XX".to_vec());
    })
);
parity!(
    std_context_around,
    ["-C2", "-n", "foo", "ctx.txt"],
    [ctx()],
    find(|s| {
        s.before = 2;
        s.after = 2;
    }),
    ctx_cfg(|_| {})
);
parity!(
    std_passthru,
    ["--passthru", "-n", "foo", "ctx.txt"],
    [ctx()],
    find(|s| s.passthru = true),
    ctx_cfg(|_| {})
);
parity!(
    std_passthru_multi,
    ["--passthru", "foo", "a.txt", "ctx.txt"],
    [a(), ctx()],
    find(|s| s.passthru = true),
    cfg(|c| c.with_filename = true)
);
parity!(
    std_invert_passthru,
    ["-v", "--passthru", "-n", "foo", "a.txt"],
    [a()],
    find(|s| {
        s.invert = true;
        s.passthru = true;
    }),
    ctx_cfg(|_| {})
);
parity!(
    std_invert,
    ["-n", "-v", "foo", "a.txt"],
    [a()],
    find(|s| s.invert = true),
    ctx_cfg(|_| {})
);
parity!(
    std_context_only_matching,
    ["-n", "-A1", "-o", "foo", "ctx.txt"],
    [ctx()],
    find(|s| s.after = 1),
    ctx_cfg(|c| c.only_matching = true)
);
parity!(
    std_context_color_heading,
    ["--color=always", "--heading", "-A1", "-n", "foo", "ctx.txt"],
    [ctx()],
    find(|s| s.after = 1),
    ctx_cfg(|c| {
        c.heading = true;
        c.color_choice = ColorChoice::Always;
    })
);
parity!(
    std_invert_passthru_color,
    ["--color=always", "-v", "--passthru", "-n", "foo", "a.txt"],
    [a()],
    find(|s| {
        s.invert = true;
        s.passthru = true;
    }),
    ctx_cfg(|c| c.color_choice = ColorChoice::Always)
);

parity!(
    std_crlf_on_lf_input,
    ["--crlf", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(|c| c.crlf = true)
);
parity!(
    std_crlf_on_lf_input_numbers,
    ["--crlf", "-n", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(|c| {
        c.crlf = true;
        c.with_filename = true;
        c.line_number = true;
    })
);

fn vim(c: &mut PrinterConfig) {
    c.vimgrep = true;
    c.column = true;
    c.line_number = true;
    c.with_filename = true;
}

fn replace(c: &mut PrinterConfig, template: &[u8]) {
    c.replacement = Some(ReplacementTemplate::parse(template));
}

parity!(
    std_vimgrep,
    ["--vimgrep", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(vim)
);
parity!(
    std_vimgrep_replace,
    ["--vimgrep", "-r", "X", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(|c| {
        vim(c);
        replace(c, b"X");
    })
);
parity!(
    std_vimgrep_color,
    ["--vimgrep", "--color=always", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(|c| {
        vim(c);
        c.color_choice = ColorChoice::Always;
    })
);
parity!(
    std_replace_only_matching,
    ["-r", "[$0]", "-o", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(|c| {
        c.only_matching = true;
        replace(c, b"[$0]");
    })
);
parity!(
    std_replace_line,
    ["-r", "[$0]", "foo", "a.txt"],
    [a()],
    find(|_| {}),
    cfg(|c| replace(c, b"[$0]"))
);
parity!(
    std_replace_group,
    ["-r", "<$1>", "f(oo)", "a.txt"],
    [a()],
    find(|s| s.needle = "f(oo)"),
    cfg(|c| replace(c, b"<$1>"))
);
parity!(
    std_replace_color,
    ["--color=always", "-n", "-r", "<$1>", "f(oo)", "a.txt"],
    [a()],
    find(|s| s.needle = "f(oo)"),
    cfg(|c| {
        c.line_number = true;
        c.color_choice = ColorChoice::Always;
        replace(c, b"<$1>");
    })
);
parity!(
    std_replace_context,
    ["-A1", "-n", "-r", "X", "foo", "ctx.txt"],
    [ctx()],
    find(|s| s.after = 1),
    ctx_cfg(|c| replace(c, b"X"))
);

fn max_columns(c: &mut PrinterConfig, limit: u64) {
    c.max_columns = Some(limit);
}

parity!(
    std_max_columns,
    ["-M", "20", "foo", "long.txt"],
    [long()],
    find(|_| {}),
    cfg(|c| max_columns(c, 20))
);
parity!(
    std_max_columns_preview,
    ["-M", "20", "--max-columns-preview", "foo", "long.txt"],
    [long()],
    find(|_| {}),
    cfg(|c| {
        max_columns(c, 20);
        c.max_columns_preview = true;
    })
);
parity!(
    std_max_columns_only_matching,
    ["-M", "20", "-o", "foo", "long.txt"],
    [long()],
    find(|_| {}),
    cfg(|c| {
        max_columns(c, 20);
        c.only_matching = true;
    })
);
parity!(
    std_max_columns_invert,
    ["-M", "10", "-v", "foo", "long.txt"],
    [long()],
    find(|s| s.invert = true),
    cfg(|c| max_columns(c, 10))
);
parity!(
    std_max_columns_context,
    ["-M", "10", "-n", "-A1", "foo", "long.txt"],
    [long()],
    find(|s| s.after = 1),
    ctx_cfg(|c| max_columns(c, 10))
);
parity!(
    std_max_columns_context_line,
    ["-M", "20", "-A1", "-v", "long", "long.txt"],
    [long()],
    find(|s| {
        s.needle = "long";
        s.invert = true;
        s.after = 1;
    }),
    cfg(|c| max_columns(c, 20))
);
parity!(
    std_max_columns_preview_replace,
    [
        "-M",
        "20",
        "--max-columns-preview",
        "-r",
        "X",
        "foo",
        "long.txt"
    ],
    [long()],
    find(|_| {}),
    cfg(|c| {
        max_columns(c, 20);
        c.max_columns_preview = true;
        replace(c, b"X");
    })
);
parity!(
    std_max_columns_preview_color,
    [
        "-M",
        "20",
        "--color=always",
        "--max-columns-preview",
        "foo",
        "long.txt"
    ],
    [long()],
    find(|_| {}),
    cfg(|c| {
        max_columns(c, 20);
        c.max_columns_preview = true;
        c.color_choice = ColorChoice::Always;
    })
);
parity!(
    std_max_columns_color,
    ["-M", "20", "--color=always", "foo", "long.txt"],
    [long()],
    find(|_| {}),
    cfg(|c| {
        max_columns(c, 20);
        c.color_choice = ColorChoice::Always;
    })
);
parity!(
    std_max_columns_edge,
    ["-M", "9", "foo", "long.txt"],
    [long()],
    find(|_| {}),
    cfg(|c| max_columns(c, 9))
);
parity!(
    std_max_columns_edge_equal,
    ["-M", "10", "foo", "long.txt"],
    [long()],
    find(|_| {}),
    cfg(|c| max_columns(c, 10))
);
parity!(
    std_trim,
    ["--trim", "foo", "long.txt"],
    [long()],
    find(|_| {}),
    cfg(|c| c.trim_ascii = true)
);
parity!(
    std_trim_only_matching,
    ["--trim", "-n", "-o", "foo", "long.txt"],
    [long()],
    find(|_| {}),
    ctx_cfg(|c| {
        c.trim_ascii = true;
        c.only_matching = true;
    })
);
parity!(
    std_trim_column,
    ["--trim", "--column", "foo", "long.txt"],
    [long()],
    find(|_| {}),
    ctx_cfg(|c| {
        c.trim_ascii = true;
        c.column = true;
    })
);

parity!(
    std_crlf,
    ["--crlf", "foo", "crlf.txt"],
    [crlf()],
    find(|_| {}),
    cfg(|c| c.crlf = true)
);
parity!(
    std_crlf_only_matching,
    ["--crlf", "-o", "foo", "crlf.txt"],
    [crlf()],
    find(|_| {}),
    cfg(|c| {
        c.crlf = true;
        c.only_matching = true;
    })
);
parity!(
    std_crlf_not_enabled,
    ["foo", "crlf.txt"],
    [crlf()],
    find(|_| {}),
    cfg(|_| {})
);
parity!(
    std_crlf_heading_context,
    [
        "--crlf",
        "--heading",
        "-H",
        "-A1",
        "foo",
        "a.txt",
        "ctx.txt"
    ],
    [a(), ctx()],
    find(|s| s.after = 1),
    cfg(|c| {
        c.crlf = true;
        c.heading = true;
        c.with_filename = true;
    })
);
parity!(
    std_null_data,
    ["--null-data", "foo", "nul.txt"],
    [nul()],
    find(|s| s.null_data = true),
    cfg(|c| c.null_data = true)
);
parity!(
    std_null_data_heading,
    ["--null-data", "-H", "--heading", "foo", "a.txt", "nul.txt"],
    [a(), nul()],
    find(|s| s.null_data = true),
    cfg(|c| {
        c.null_data = true;
        c.heading = true;
        c.with_filename = true;
    })
);
parity!(
    std_no_final_newline,
    ["foo", "noeol.txt"],
    [noeol()],
    find(|_| {}),
    cfg(|_| {})
);
parity!(
    std_null_path,
    ["-0", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(|c| {
        c.with_filename = true;
        c.null_path_separator = true;
    })
);
parity!(
    std_null_path_heading,
    ["-0", "-n", "--heading", "-H", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(|c| {
        c.with_filename = true;
        c.null_path_separator = true;
        c.heading = true;
        c.line_number = true;
    })
);
parity!(
    std_null_path_fields,
    ["-0", "-H", "-n", "--column", "foo", "b.txt"],
    [b()],
    find(|_| {}),
    cfg(|c| {
        c.with_filename = true;
        c.null_path_separator = true;
        c.line_number = true;
        c.column = true;
    })
);
parity!(
    std_null_path_color_context,
    ["-0", "--color=always", "-H", "-A1", "foo", "b.txt"],
    [b()],
    find(|s| s.after = 1),
    cfg(|c| {
        c.with_filename = true;
        c.null_path_separator = true;
        c.color_choice = ColorChoice::Always;
    })
);
parity!(
    std_field_separators,
    [
        "-H",
        "--field-match-separator=|",
        "--field-context-separator=~",
        "-n",
        "-A1",
        "foo",
        "a.txt"
    ],
    [a()],
    find(|s| s.after = 1),
    ctx_cfg(|c| {
        c.with_filename = true;
        c.field_match_separator = b"|".to_vec();
        c.field_context_separator = b"~".to_vec();
    })
);
parity!(
    std_field_separators_heading,
    [
        "-H",
        "--field-match-separator=|",
        "--heading",
        "-n",
        "-A1",
        "-b",
        "foo",
        "ctx.txt"
    ],
    [ctx()],
    find(|s| s.after = 1),
    ctx_cfg(|c| {
        c.with_filename = true;
        c.heading = true;
        c.byte_offset = true;
        c.field_match_separator = b"|".to_vec();
    })
);
parity!(
    std_path_separator,
    ["--path-separator=@", "-H", "foo", "dir/a.txt"],
    [dir_a()],
    find(|_| {}),
    cfg(|c| {
        c.with_filename = true;
        c.path_separator = Some(b'@');
    })
);
parity!(
    std_path_separator_color,
    [
        "--color=always",
        "--path-separator=@",
        "-H",
        "foo",
        "dir/a.txt"
    ],
    [dir_a()],
    find(|_| {}),
    cfg(|c| {
        c.with_filename = true;
        c.path_separator = Some(b'@');
        c.color_choice = ColorChoice::Always;
    })
);

fn text_mode(c: &mut PrinterConfig) {
    c.binary_mode = BinaryMode::Text;
}

parity!(
    std_binary_explicit,
    ["foo", "bin.dat"],
    [bin()],
    find(|_| {}),
    cfg(|_| {})
);
parity!(
    std_binary_explicit_with_path,
    ["-H", "foo", "bin.dat"],
    [bin()],
    find(|_| {}),
    cfg(|c| c.with_filename = true)
);
parity!(
    std_binary_explicit_color,
    ["--color=always", "-H", "foo", "bin.dat"],
    [bin()],
    find(|_| {}),
    cfg(|c| {
        c.with_filename = true;
        c.color_choice = ColorChoice::Always;
    })
);
parity!(
    std_binary_after_text_file,
    ["--color=always", "foo", "a.txt", "bin.dat"],
    [a(), bin()],
    find(|_| {}),
    cfg(|c| {
        c.with_filename = true;
        c.color_choice = ColorChoice::Always;
    })
);
parity!(
    std_binary_flag,
    ["--binary", "foo", "bin.dat"],
    [bin()],
    find(|s| s.binary = BinaryMode::Convert),
    cfg(|c| c.binary_mode = BinaryMode::Convert)
);
parity!(
    std_binary_text,
    ["-a", "foo", "bin.dat"],
    [bin()],
    find(|s| s.binary = BinaryMode::Text),
    cfg(text_mode)
);
parity!(
    std_binary_walked_is_skipped,
    ["foo", "dir2"],
    [walked_a(), walked_bin()],
    find(|_| {}),
    cfg(|c| c.with_filename = true)
);
parity!(
    std_binary_stdin,
    ["foo"],
    [Input::stdin(crate::fixtures::BIN)],
    find(|_| {}),
    cfg(|_| {})
);
parity!(
    std_stdin_name_with_filename,
    ["-H", "hi"],
    [Input::stdin(b"hi\n")],
    find(|s| s.needle = "hi"),
    cfg(|c| c.with_filename = true)
);
parity!(
    std_stdin_heading,
    ["--heading", "-H", "hi"],
    [Input::stdin(b"hi\n")],
    find(|s| s.needle = "hi"),
    cfg(|c| {
        c.with_filename = true;
        c.heading = true;
    })
);
parity!(
    std_stats,
    ["--stats", "foo", "a.txt", "b.txt"],
    [a(), b()],
    find(|_| {}),
    cfg(|c| {
        c.with_filename = true;
        c.stats = true;
    })
);
parity!(
    std_stats_no_match,
    ["--stats", "zzz", "b.txt"],
    [b()],
    find(|s| s.needle = "zzz"),
    cfg(|c| c.stats = true)
);
parity!(
    std_stats_heading_color,
    [
        "--stats",
        "--heading",
        "--color=always",
        "-H",
        "foo",
        "a.txt",
        "b.txt"
    ],
    [a(), b()],
    find(|_| {}),
    cfg(|c| {
        c.stats = true;
        c.heading = true;
        c.with_filename = true;
        c.color_choice = ColorChoice::Always;
    })
);
