//! Output modes: standard, colors, terminals, summaries, JSON, and statistics.

use super::{Case, batch};

const U: &str = "enc/utf8.txt";
const C: &str = "ctx/ctx.txt";

fn line_formats() -> Vec<Case> {
    batch(
        "standard",
        &[
            &["foo", U],
            &["-n", "foo", U],
            &["-N", "-n", "foo", U],
            &["--column", "foo", U],
            &["-b", "foo", U],
            &["-n", "-b", "--column", "foo", U],
            &["--vimgrep", "foo", U],
            &["-H", "foo", U],
            &["-I", "foo", U, "enc/crlf.txt"],
            &["--heading", "-n", "foo", U, "enc/crlf.txt"],
            &["--no-heading", "-n", "foo", U, "enc/crlf.txt"],
            &["--heading", "--no-heading", "foo", U, "enc/crlf.txt"],
            &["-n", "--sort", "path", "foo", "enc"],
            &["-0", "-n", "foo", U, "enc/crlf.txt"],
            &["--trim", "foo", U],
            &["--trim", "-n", "tab", U],
            &["--max-columns", "20", "foo", U],
            &["--max-columns", "20", "--max-columns-preview", "foo", U],
            &["-M", "12", "-o", "foo", U],
            &["--max-columns", "0", "foo", U],
            &["--path-separator", "#", "foo", "enc/crlf.txt", "ctx"],
        ],
    )
}

/// Lines that print `path:text` and `path:number:text`, the shapes a recursive search uses.
fn path_prefixed() -> Vec<Case> {
    let (nonl, sep, crlf) = ("enc/nonl.txt", "enc/nulsep.txt", "enc/crlf.txt");
    batch(
        "path-prefix",
        &[
            &["foo", U, nonl],
            &["-n", "foo", U, nonl],
            &["--crlf", "foo", U, crlf],
            &["--crlf", "-n", "foo", crlf, nonl],
            &["--crlf", "-H", "one$", crlf],
            &["--null-data", "foo", sep, nonl],
            &["--null-data", "-n", "foo", sep, nonl],
            &["--heading", "foo", crlf, nonl],
            &["--heading", "-n", "foo", nonl, crlf],
            &["--field-match-separator", "=", "foo", U, nonl],
            &["--field-match-separator", "=", "-n", "foo", U, nonl],
            &["--field-match-separator", "", "-n", "foo", U, nonl],
            &["--binary", "-H", "foo", "nul/nul100.dat"],
            &["--binary", "-n", "foo", "nul/nul40k.dat", U],
            &["-n", "foo", "nul/nul40k.dat", nonl],
            &["foo", "nul/nul40k.dat", nonl],
            &["--sort", "path", "-n", "foo", "enc", "nul"],
            &["--sort", "path", "foo", "enc", "nul"],
        ],
    )
}

fn only_matching() -> Vec<Case> {
    batch(
        "only-matching",
        &[
            &["-o", "foo", U],
            &["-o", "[a-z]+", "enc/crlf.txt"],
            &["-o", "", U],
            &["-o", "a*", U],
            &["-o", "^", U],
            &["-o", "$", "enc/nonl.txt"],
            &["-b", "-o", "foo", U],
            &["-c", "-o", "foo", U],
            &["-o", "-n", "--column", "foo", U],
            &["-o", "--crlf", "one$", "enc/crlf.txt"],
            &["-o", "caf.", U],
            &["-o", "-i", "\\w+", "enc/fold.txt"],
            &["-o", "-v", "foo", U],
            &["-o", "\\b", U],
        ],
    )
}

fn colors() -> Vec<Case> {
    batch(
        "color",
        &[
            &["--color=always", "foo", U],
            &[
                "--color=always",
                "-n",
                "--heading",
                "foo",
                U,
                "enc/crlf.txt",
            ],
            &["--color=always", "--column", "-b", "foo", U],
            &["--color=always", "-o", "foo", U],
            &["--color=always", "-v", "foo", U],
            &["--color=always", "-A1", "-n", "match", C],
            &["--color=always", "-c", "foo", U, "enc/crlf.txt"],
            &["--color=always", "-l", "foo", U, "enc/crlf.txt"],
            &["--color=always", "-r", "X", "foo", U],
            &["--color=always", "--max-columns", "20", "foo", U],
            &[
                "--color=always",
                "--max-columns",
                "20",
                "--max-columns-preview",
                "foo",
                U,
            ],
            &["--colors", "match:bg:blue", "--color=always", "foo", U],
            &[
                "--colors",
                "match:bg:blue",
                "--colors",
                "match:fg:white",
                "--color=always",
                "-n",
                "foo",
                U,
            ],
            &[
                "--colors",
                "match:bg:blue",
                "--color=always",
                "-A1",
                "-n",
                "match",
                C,
            ],
        ],
    )
}

fn color_styles() -> Vec<Case> {
    batch(
        "color",
        &[
            &["--colors", "match:style:bold", "--color=always", "foo", U],
            &[
                "--colors",
                "path:fg:green",
                "--colors",
                "line:fg:yellow",
                "--color=always",
                "-n",
                "--heading",
                "foo",
                U,
                "enc/crlf.txt",
            ],
            &["--colors", "match:none", "--color=always", "foo", U],
            &[
                "--colors",
                "column:fg:0x1,0x2,0x3",
                "--color=always",
                "--column",
                "foo",
                U,
            ],
            &[
                "--colors",
                "line:style:underline",
                "--colors",
                "match:style:nobold",
                "--color=always",
                "-n",
                "foo",
                U,
            ],
            &["--color=never", "foo", U],
            &["--color=auto", "foo", U],
            &["--color=ansi", "foo", U],
        ],
    )
}

fn environment_colors() -> Vec<Case> {
    vec![
        Case::new("color-env", &["--color=always", "foo", U]).env("NO_COLOR", "1"),
        Case::new("color-env", &["--color=always", "foo", U]).env("TERM", "dumb"),
        Case::new("color-env", &["--color=auto", "foo", U]).env("TERM", "xterm"),
        Case::new("color-env", &["foo", U]).env("NO_COLOR", ""),
    ]
}

fn terminal() -> Vec<Case> {
    let mut cases = Vec::new();
    for args in [
        &["foo", U][..],
        &["-n", "foo", U],
        &["--sort", "path", "foo", "enc"],
        &[
            "--sort",
            "path",
            "-n",
            "foo",
            "enc/utf8.txt",
            "enc/crlf.txt",
        ],
        &["--sort", "path", "--no-heading", "foo", "enc"],
        &["--sort", "path", "-c", "foo", "enc"],
        &["--sort", "path", "-l", "foo", "enc"],
        &[
            "--sort",
            "path",
            "-o",
            "foo",
            "enc/utf8.txt",
            "enc/crlf.txt",
        ],
        &["--sort", "path", "--vimgrep", "foo", "enc"],
        &["-A1", "match", C],
        &["--color=never", "-n", "foo", U],
        &["--json", "foo", U],
        &["--stats", "foo", U],
        &["foo", "enc/missing.txt", U],
    ] {
        cases.push(Case::new("tty", args).pty());
    }
    cases.push(
        Case::new("tty", &["-n", "foo", U])
            .pty()
            .env("NO_COLOR", "1"),
    );
    cases.push(
        Case::new("tty", &["-n", "foo", U])
            .pty()
            .env("TERM", "dumb"),
    );
    cases.push(Case::new("tty", &["-n", "foo", U]).pty().env("TERM", ""));
    cases.push(
        Case::new("tty", &["--sort", "path", "foo"])
            .pty()
            .cwd("proj"),
    );
    cases.push(
        Case::new("tty", &["--sort", "path", "foo", "."])
            .pty()
            .cwd("proj"),
    );
    cases
}

fn summaries() -> Vec<Case> {
    batch(
        "summary",
        &[
            &["-c", "foo", U],
            &["-c", "foo", U, "enc/crlf.txt", "enc/nomatch.txt"],
            &["-c", "-v", "foo", U],
            &["-c", "-U", "foo\\nbar", "enc/multiline.txt"],
            &["-c", "--null-data", "foo", "enc/nulsep.txt"],
            &["--count-matches", "foo", U],
            &["--count-matches", "-m", "1", "foo", U],
            &["--count-matches", "-v", "foo", U],
            &["-c", "-m", "2", "foo", U],
            &["--include-zero", "-c", "foo", "enc/nomatch.txt", U],
            &[
                "--include-zero",
                "--count-matches",
                "foo",
                "enc/nomatch.txt",
                U,
            ],
            &["--include-zero", "-l", "foo", "enc/nomatch.txt", U],
            &["-l", "foo", U, "enc/crlf.txt", "enc/nomatch.txt"],
            &["-vl", "foo", U],
            &["-vl", "foo", "enc/nomatch.txt"],
            &["-l", "-m", "0", "foo", U],
            &["--files-without-match", "foo", "enc/nomatch.txt", U],
            &["--files-with-matches", "foo", "enc/nomatch.txt", U],
            &["-q", "foo", U],
            &["-q", "zzz", U],
            &["-q", "-c", "foo", U],
            &["-l", "-0", "foo", U, "enc/crlf.txt"],
            &["-c", "--sort", "path", "foo", "enc"],
        ],
    )
}

fn json() -> Vec<Case> {
    let mut cases = batch(
        "json",
        &[
            &["--json", "foo", U],
            &["--json", "-r", "X", "foo", U],
            &["--json", "-r", "[$0]", "-n", "foo", U],
            &["--json", "-v", "--passthru", "foo", U],
            &["--json", "foo", "enc/invalid.txt"],
            &["--json", "-A1", "-B1", "match", C],
            &["--json", "-m", "1", "foo", U],
            &["--json", "zzz", U],
            &["--json", "foo", U, "enc/crlf.txt", "enc/nomatch.txt"],
            &["--json", "--sort", "path", "foo", "enc"],
            &["--json", "--stats", "foo", U],
            &["--json", "-b", "--column", "foo", U],
            &["--json", "-U", "foo\\nbar", "enc/multiline.txt"],
            &["--json", "foo", "enc/utf16le.txt"],
            &["--json", "-c", "foo", U],
            &["--json", "-l", "foo", U],
            &["--json", "--null-data", "foo", "enc/nulsep.txt"],
        ],
    );
    cases.push(Case::new("json", &["--json", "foo"]).stdin(b"foo\nbar foo\n"));
    cases.push(Case::new("json", &["--json", "-"]).stdin(b"foo\xff\n"));
    cases.push(Case::new("json", &["--json", "-r", "$0$0", "foo", "-"]).stdin(b"a foo\n"));
    cases
}

fn stats_and_links() -> Vec<Case> {
    batch(
        "stats",
        &[
            &["--stats", "foo", U],
            &["--stats", "-c", "foo", U],
            &["--stats", "-l", "foo", U, "enc/crlf.txt"],
            &["--stats", "--sort", "path", "foo", "enc"],
            &["--stats", "zzz", U],
            &["--stats", "-o", "foo", U],
            &["--stats", "-q", "foo", U],
            &["--hyperlink-format", "zed", "--color=always", "foo", U],
            &[
                "--hyperlink-format",
                "zed",
                "--color=always",
                "-n",
                "--column",
                "foo",
                U,
            ],
            &[
                "--hyperlink-format",
                "zed",
                "--color=always",
                "--heading",
                "-n",
                "foo",
                "enc/utf8.txt",
                "enc/crlf.txt",
            ],
            &[
                "--hyperlink-format",
                "file://{host}{path}",
                "--color=always",
                "foo",
                U,
            ],
            &["--hyperlink-format", "zed", "foo", U],
            &[
                "--hyperlink-format",
                "zed",
                "--color=always",
                "--vimgrep",
                "foo",
                U,
            ],
            &["--hyperlink-format", "none", "--color=always", "foo", U],
        ],
    )
}

pub fn cases() -> Vec<Case> {
    let mut cases = line_formats();
    cases.extend(path_prefixed());
    cases.extend(only_matching());
    cases.extend(colors());
    cases.extend(color_styles());
    cases.extend(environment_colors());
    cases.extend(terminal());
    cases.extend(summaries());
    cases.extend(json());
    cases.extend(stats_and_links());
    cases
}
