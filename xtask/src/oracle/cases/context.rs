//! Context lines and the limits that cut a search short.

use super::{Case, batch};

const C: &str = "ctx/ctx.txt";
const B: &str = "long/before.txt";

fn context_lines() -> Vec<Case> {
    batch(
        "context",
        &[
            &["-A", "2", "match", C],
            &["-B", "2", "match", C],
            &["-C", "1", "match", C],
            &["-C", "1", "-n", "match", C],
            &["-A", "1", "-B", "3", "-n", "match", C],
            &["-C", "2", "-b", "-n", "--column", "match", C],
            &["-C", "100", "match", C],
            &["-A", "1", "-v", "match", C],
            &["-C", "1", "-o", "match", C],
            &["-C", "1", "-c", "match", C],
            &["-C", "1", "--vimgrep", "match", C],
            &["-C", "1", "-n", "--sort", "path", "match", "ctx"],
            &[
                "-C",
                "1",
                "--heading",
                "-n",
                "--sort",
                "path",
                "match",
                "ctx",
            ],
            &["-C", "1", "--no-heading", "--sort", "path", "match", "ctx"],
            &["-U", "-A", "1", "match 5\\nmatch 6", C],
            &["-B", "2", "foo", B],
            &["-B", "1", "-n", "foo", B],
            &["-C", "1", "-c", "foo", B],
            &["-A", "1", "-B", "2", "--json", "foo", B],
            &["-B", "2", "--max-columns", "30", "foo", B],
        ],
    )
}

fn separators() -> Vec<Case> {
    batch(
        "separator",
        &[
            &["--context-separator", "##", "-C", "1", "match", C],
            &["--context-separator", "", "-C", "1", "match", C],
            &["--context-separator", "a\\tb", "-C", "1", "match", C],
            &["--no-context-separator", "-C", "1", "match", C],
            &[
                "--context-separator",
                "##",
                "--no-context-separator",
                "-C",
                "1",
                "match",
                C,
            ],
            &[
                "--no-context-separator",
                "--context-separator",
                "##",
                "-C",
                "1",
                "match",
                C,
            ],
            &[
                "--context-separator",
                "##",
                "-C",
                "1",
                "--sort",
                "path",
                "match",
                "ctx",
            ],
            &["--passthru", "match", C],
            &["--passthru", "-n", "match", C],
            &["--passthru", "-v", "match", C],
            &["--passthru", "-o", "match", C],
            &["--passthru", "-c", "match", C],
            &["--passthru", "-A", "1", "match", C],
        ],
    )
}

fn limits() -> Vec<Case> {
    batch(
        "limits",
        &[
            &["-m", "1", "match", C],
            &["-m", "2", "-A", "1", "match", C],
            &["-m", "2", "-B", "1", "-n", "match", C],
            &["-m", "1", "-C", "2", "-n", "match", C],
            &["-v", "-m", "3", "-A", "1", "match", C],
            &["-v", "-m", "2", "-A", "2", "-n", "match", C],
            &["-m", "0", "match", C],
            &["-m", "0", "-c", "match", C],
            &["-l", "-m", "0", "match", C],
            &["-m", "1", "--sort", "path", "match", "ctx"],
            &["-m", "1", "-o", "-n", "foo", "enc/utf8.txt"],
            &["--max-bytes", "50", "match", C],
            &["--max-bytes", "0", "match", C],
            &["--max-bytes", "1000", "-c", "foo", "long/single.txt"],
            &["--max-bytes", "10", "-n", "foo", "enc/utf8.txt"],
            &["--stop-on-nonmatch", "match", C],
            &["--stop-on-nonmatch", "-A", "1", "match", C],
            &["--stop-on-nonmatch", "line", C],
            &["--stop-on-nonmatch", "-v", "line", C],
        ],
    )
}

pub fn cases() -> Vec<Case> {
    let mut cases = context_lines();
    cases.extend(separators());
    cases.extend(limits());
    cases
}
