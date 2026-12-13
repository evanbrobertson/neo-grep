//! Pattern syntax and matching options.

use super::{Case, batch};

const U: &str = "enc/utf8.txt";
const F: &str = "enc/fold.txt";
const M: &str = "enc/multiline.txt";
const W: &str = "enc/words.txt";

fn fixed_and_case() -> Vec<Case> {
    batch(
        "case",
        &[
            &["-F", "a+b", U],
            &["-F", "-i", "FOO", U],
            &["-F", "-w", "foo", U],
            &["-F", "-x", "a", U],
            &["-F", "-e", "foo", "-e", "a+b", U],
            &["-F", "+", U],
            &["-i", "a", U],
            &["-i", "caf\u{e9}", U],
            &["-i", "CAF\u{c9}", U],
            &["-i", "kelvin", F],
            &["-i", "KELVIN", F],
            &["-i", "\u{212a}elvin", F],
            &["-i", "k", F],
            &["-i", "s", F],
            &["-i", "strasse", F],
            &["-i", "test", U],
            &["-i", "-F", "k", F],
            &["-S", "foo", U],
            &["-S", "Foo", U],
            &["-S", "FOO", U],
            &["-S", "\\p{Lower}+", U],
            &["-S", "\\w+", U],
            &["-S", "\\Sfoo", U],
            &["-S", "foo|Bar", U],
            &["-S", "-F", "foo", U],
            &["-S", "-F", "Foo", U],
            &["-S", "[a-z]oo", U],
            &["-S", "\\x66oo", U],
            &["-s", "foo", U],
            &["-i", "-s", "foo", U],
            &["-s", "-i", "foo", U],
            &["-S", "-s", "Foo", U],
            &["-s", "-S", "foo", U],
        ],
    )
}

fn boundaries() -> Vec<Case> {
    batch(
        "boundary",
        &[
            &["-w", "foo", U],
            &["-w", "+", U],
            &["-w", "a", U],
            &["-w", "foo\\w*", U],
            &["-w", "a+", U],
            &["-F", "-w", "+", U],
            &["-w", "\\+", U],
            &["-w", "-o", "\\w+", "enc/crlf.txt"],
            &["-w", "foo|bar", U],
            &["-x", "foo", U],
            &["-x", "foo bar", U],
            &["-x", "a", U],
            &["-x", "-F", "a", U],
            &["-x", "foo.*", "enc/crlf.txt"],
            &["-x", "-w", "foo", U],
            &["-w", "-x", "foo", U],
            &["-x", "-w", "foo bar", U],
            &["-w", "-x", "foo bar", U],
            &["-x", "-w", "a", U],
            &["-w", "-x", "a", U],
            &["-w", "caf\u{e9}", U],
            &["-x", "", U],
            &["-v", "foo", U],
            &["-v", "-n", "foo", U],
            &["-v", "-c", "foo", U],
            &["-v", "-o", "foo", U],
            &["-v", "first", "enc/nonl.txt"],
            &["-v", "-x", ".*", U],
            &["-v", "--crlf", "foo", "enc/crlf.txt"],
        ],
    )
}

/// `-w` on one literal, the shape the literal finder answers: every neighbour of a word
/// that decides a boundary, in every output mode.
fn word_literals() -> Vec<Case> {
    batch(
        "wordlit",
        &[
            &["-w", "data", W],
            &["-w", "-n", "data", W],
            &["-w", "-o", "data", W],
            &["-w", "-o", "-b", "data", W],
            &["-w", "--column", "data", W],
            &["-w", "-c", "data", W],
            &["-w", "--count-matches", "data", W],
            &["-w", "-l", "data", W],
            &["-w", "-v", "data", W],
            &["-w", "-v", "-c", "data", W],
            &["-w", "-r", "[$0]", "data", W],
            &["-w", "--json", "data", W],
            &["-w", "-m", "2", "data", W],
            &["-w", "-A", "1", "data", W],
            &["-w", "error", W],
            &["-w", "-o", "error", W],
            &["-w", "-c", "error", W],
            &["-w", "-F", "data", W],
            &["-w", "-i", "data", W],
            &["-w", "-i", "error", W],
            &["-w", "-i", "ask", W],
            &["-w", "-i", "-o", "ask", W],
            &["-w", "-S", "data", W],
            &["-w", "-S", "Data", W],
            &["-w", "ask", W],
            &["-w", "-c", "kelvin", F],
            &["-w", "-i", "-c", "kelvin", F],
            &["-w", "data", "-e", "error", W],
            &["-w", "-a", "data", W],
            &["-w", "--no-unicode", "data", W],
            &["-w", "(?-u)data", W],
            &["-w", "--crlf", "data", W],
            &["-w", "-U", "data", W],
            &["-w", "-x", "data", W],
            &["-w", "d", W],
            &["-w", "datadata", W],
            &["-w", "-e", "data", "-e", "d", W],
        ],
    )
}

fn syntax() -> Vec<Case> {
    batch(
        "syntax",
        &[
            &["foo|bar", U],
            &["\\bfoo\\b", U],
            &["(?i)foo", U],
            &["^$", U],
            &["", U],
            &["a*", U],
            &["[[:alpha:]]+ qux", U],
            &["^foo", U],
            &["foo$", "enc/nonl.txt"],
            &["newline$", "enc/nonl.txt"],
            &["foo\\d+", U],
            &["\\p{Greek}", U],
            &["(?-u)\\xff", "enc/invalid.txt"],
            &["(?-u:\\xff)", "-a", "enc/invalid.txt"],
            &["\\x{212a}", U],
            &["-e", "foo", "-e", "bar", U],
            &["-e", "foo", "-e", "caf", "-n", U],
            &["-e", "-n", U],
            &["--regexp", "foo", U],
            &["-f", "pat/patterns.txt", U],
            &["-f", "pat/blank.txt", U],
            &["-f", "pat/crlf.txt", U],
            &["-f", "pat/patterns.txt", "-e", "tab", U],
            &["-F", "-f", "pat/patterns.txt", U],
            &["-c", "", U],
            &["--", "-n", U],
        ],
    )
}

fn multiline() -> Vec<Case> {
    batch(
        "multiline",
        &[
            &["-U", "foo\\nbar", M],
            &["-U", "foo\\n", M],
            &["-U", "start.*end", M],
            &["-U", "--multiline-dotall", "start.*end", M],
            &["-U", "(?s)foo.bar", M],
            &["--multiline-dotall", "start.*end", M],
            &["-U", "-n", "foo\\nbar", M],
            &["-U", "-o", "foo\\nbar", M],
            &["-U", "-c", "foo", M],
            &["-U", "-v", "foo", M],
            &["-U", "-b", "bar\\nend", M],
            &["-U", "--column", "foo\\nbar", M],
            &["-U", "^foo$", M],
            &["-U", "-r", "<$0>", "foo\\nbar", M],
            &["-U", "--crlf", "one\\r?\\nfoo", "enc/crlf.txt"],
            &["-U", "--null-data", "foo", "enc/nulsep.txt"],
            &["--null-data", "foo", "enc/nulsep.txt"],
            &["--null-data", "-o", "foo \\w+", "enc/nulsep.txt"],
            &["--null-data", "-n", "foo", "enc/nulsep.txt"],
            &["--null-data", "^bar", "enc/nulsep.txt"],
            &["--crlf", "foo two$", "enc/crlf.txt"],
            &["--crlf", "-c", "^$", "enc/crlf.txt"],
            &["--crlf", "-o", "foo \\w+", "enc/crlf.txt"],
            &["-U", "--crlf", "-c", "foo", "enc/crlf.txt"],
        ],
    )
}

fn replacements() -> Vec<Case> {
    batch(
        "replace",
        &[
            &["-r", "[$1]", "(foo)(\\d+)", U],
            &["-r", "<${w}>", "(?P<w>foo)", U],
            &["-r", "$$", "foo", U],
            &["-r", "", "foo", U],
            &["-r", "$0$0", "foo", U],
            &["-r", "X", "-o", "foo", U],
            &["-r", "$2$1", "(x) = (\\d)", U],
            &["-r", "${1}x", "(a+)", U],
            &["-r", "$1x", "(a+)", U],
            &["-r", "[$9]", "foo", U],
            &["-r", "X", "-n", "-b", "--column", "foo", U],
            &["-r", "X", "-v", "foo", U],
            &["-r", "X", "-c", "foo", U],
            &["-r", "X", "--passthru", "foo", U],
            &["-r", "X", "--crlf", "foo", "enc/crlf.txt"],
            &["-r", "$", "foo", U],
            &["-r", "$$1", "(foo)", U],
        ],
    )
}

fn stdin_patterns() -> Vec<Case> {
    vec![
        Case::new("stdin", &["-f", "-", U]).stdin(b"foo\ncaf\n"),
        Case::new("stdin", &["foo"]).stdin(b"foo\nbar\nfoo again\n"),
        Case::new("stdin", &["-n", "foo", "-"]).stdin(b"bar\nfoo\n"),
        Case::new("stdin", &["-c", "foo"]).stdin(b"foo\nfoo\nbar"),
        Case::new("stdin", &["-H", "foo"]).stdin(b"foo\n"),
        Case::new("stdin", &["-l", "foo"]).stdin(b"foo\n"),
        Case::new("stdin", &["-o", "-b", "o+"]).stdin(b"foo\nboo\n"),
        Case::new("stdin", &["--heading", "foo", "-", U]).stdin(b"foo\n"),
        Case::new("stdin", &["^foo"]).stdin(b"\xef\xbb\xbffoo\n"),
        Case::new("stdin", &["foo"]).stdin(b"\xff\xfef\0o\0o\0\n\0"),
        Case::new("stdin", &["foo"]).stdin(b""),
    ]
}

/// `-w` on lines that hold a byte that is not UTF-8 right before or after the word, for each
/// way an engine finds a match: a literal, a line prefilter, and no literal at all.
fn word_after_invalid() -> Vec<Case> {
    let mut cases = Vec::new();
    for file in ["enc/wordinv.txt", "enc/wordinv1.txt"] {
        for pattern in ["data", "d.ta", "da\\w+", "\\w+", "(data|ok)", "\\bdata"] {
            for flags in [
                &["-w", "-n"][..],
                &["-w", "-c"],
                &["-w", "-o"],
                &["-w", "--json"],
                &["-w", "-v", "-n"],
                &["-w", "-r", "[$0]"],
            ] {
                let mut args = flags.to_vec();
                args.extend([pattern, file]);
                cases.push(Case::new("wordinv", &args));
            }
        }
        cases.push(Case::new("wordinv", &["-w", "-i", "-n", "data", file]));
        cases.push(Case::new("wordinv", &["-w", "-l", "data", file]));
        cases.push(Case::new(
            "wordinv",
            &["-w", "--no-unicode", "-n", "data", file],
        ));
    }
    cases
}

pub fn cases() -> Vec<Case> {
    let mut cases = fixed_and_case();
    cases.extend(boundaries());
    cases.extend(word_literals());
    cases.extend(word_after_invalid());
    cases.extend(syntax());
    cases.extend(multiline());
    cases.extend(replacements());
    cases.extend(stdin_patterns());
    cases
}
