//! Errors, warnings, exit codes, configuration files, and a closed stdout.

use super::{Case, Need, batch};

const U: &str = "enc/utf8.txt";

fn locked() -> Vec<Case> {
    let mut cases = Vec::new();
    for args in [
        &["--sort", "path", "foo", "perm"][..],
        &["--sort", "path", "zzz", "perm"],
        &["foo", "perm/unreadable.txt"],
        &["zzz", "perm/unreadable.txt"],
        &["foo", "perm/ok.txt", "perm/unreadable.txt"],
        &["--no-messages", "--sort", "path", "foo", "perm"],
        &["--no-messages", "--sort", "path", "zzz", "perm"],
        &["--no-messages", "foo", "perm/unreadable.txt"],
        &["-q", "foo", "perm/ok.txt", "perm/unreadable.txt"],
        &["-q", "foo", "perm/unreadable.txt", "perm/ok.txt"],
        &[
            "-q",
            "--no-messages",
            "foo",
            "perm/unreadable.txt",
            "perm/ok.txt",
        ],
        &["-q", "foo", "perm/unreadable.txt"],
        &["--sort", "path", "-l", "foo", "perm"],
        &["--sort", "path", "-c", "foo", "perm"],
        &["--sort", "path", "--json", "foo", "perm"],
        &["--sort", "path", "--stats", "foo", "perm"],
        &["--sort", "path", "--files", "perm"],
        &["--sort", "path", "--no-messages", "--files", "perm"],
        &["--sort", "path", "--files-without-match", "foo", "perm"],
        &["--sort", "path", "-uuu", "foo", "perm"],
    ] {
        cases.push(Case::new("locked", args).need(Need::LockedFiles));
    }
    cases
}

fn missing_paths() -> Vec<Case> {
    batch(
        "missing",
        &[
            &["foo", "nonexistent.txt"],
            &["foo", "nonexistent.txt", U],
            &["foo", U, "nonexistent.txt"],
            &["--no-messages", "foo", "nonexistent.txt"],
            &["--no-messages", "foo", "nonexistent.txt", U],
            &["-q", "foo", U, "nonexistent.txt"],
            &["-q", "foo", "nonexistent.txt", U],
            &["-q", "zzz", "nonexistent.txt"],
            &["-c", "foo", "nonexistent.txt", U],
            &["--json", "foo", "nonexistent.txt", U],
            &["-l", "foo", "nonexistent.txt"],
            &["--files", "nonexistent.txt"],
            &["--files", "nonexistent.txt", "enc/nonl.txt"],
            &["foo", "enc/utf8.txt/child"],
            &["foo", ""],
            &["--stats", "foo", "nonexistent.txt", U],
        ],
    )
}

fn configuration() -> Vec<Case> {
    let rc = |name: &str| format!("@ROOT@/cfg/{name}");
    let mut cases = Vec::new();
    for (name, args) in [
        ("valid.rc", &["Foo", U][..]),
        ("valid.rc", &["foo", U]),
        ("valid.rc", &["foo", "enc/crlf.txt"]),
        ("valid.rc", &["--no-config", "foo", U]),
        ("valid.rc", &["foo", "--no-config", U]),
        ("valid.rc", &["-N", "foo", U]),
        ("valid.rc", &["--", "foo", U]),
        ("missing.rc", &["foo", U]),
        ("missing.rc", &["zzz", U]),
        ("missing.rc", &["--no-config", "foo", U]),
        ("missing.rc", &["--no-messages", "foo", U]),
        ("missing.rc", &["-q", "foo", U]),
        ("missing.rc", &["--files", "enc/nonl.txt"]),
        ("bom.rc", &["foo", U]),
        ("bad.rc", &["foo", U]),
        ("threads.rc", &["foo", "proj"]),
        ("threads.rc", &["-j", "2", "--sort", "path", "foo", "proj"]),
        ("", &["foo", U]),
        ("../cfg", &["foo", U]),
    ] {
        let value = if name.is_empty() {
            String::new()
        } else {
            rc(name)
        };
        cases.push(Case::new("config", args).env("RIPGREP_CONFIG_PATH", &value));
    }
    cases.push(Case::new("config", &["foo", U]).env("RIPGREP_CONFIG_PATH", "@ROOT@/cfg"));
    cases
}

fn bad_input() -> Vec<Case> {
    batch(
        "invalid",
        &[
            &["foo(", U],
            &["[", U],
            &["(?<n>", U],
            &["a{2,1}", U],
            &["\\p{Nope}", U],
            &["(?P<n>a)(?P<n>b)", U],
            &["-e", "ok", "-e", "(", U],
            &["-F", "(", U],
            &["-q", "(", U],
            &["--no-messages", "(", U],
            &["--json", "(", U],
            &["-w", "(", U],
            &["--no-such-flag", "foo", U],
            &["-A", "abc", "foo", U],
            &["-m", "x", "foo", U],
            &["--max-columns", "x", "foo", U],
            &["--colors", "bad", "foo", U],
            &["--colors", "match:fg:nope", "foo", U],
            &["--color", "sometimes", "foo", U],
            &["--encoding", "bogus", "foo", U],
            &["--sort", "bogus", "foo", U],
            &["--hyperlink-format", "{bogus}", "foo", U],
            &["--max-filesize", "1X", "foo", U],
            &["--context-separator"],
            &["-e"],
            &["--files-with-matches", "--files-without-match", "foo", U],
            &["-c", "--json", "foo", U],
            &["-U", "--no-mmap", "foo\\n(", U],
            &["--regex-size-limit", "1", "a{100}", U],
            &["-o", "-r"],
        ],
    )
}

fn no_arguments() -> Vec<Case> {
    vec![
        Case::new("invalid", &[]).default_threads(),
        Case::new("invalid", &["foo"]).stdin(b"foo\n").cwd("enc"),
        Case::new("invalid", &["-f", "pat/missing.txt", U]),
        Case::new("invalid", &["-f", "perm", U]),
        Case::new("invalid", &["--ignore-file", "missing.ignore", "foo", U]),
        Case::new(
            "invalid",
            &["--pre", "@ROOT@/pre/upper.sh", "foo", "nonexistent"],
        ),
    ]
}

fn closed_stdout() -> Vec<Case> {
    let mut cases = Vec::new();
    for args in [
        &["foo", "many/many.txt"][..],
        &["-n", "foo", "many/many.txt"],
        &["foo", "many/many.txt", U],
        &["--json", "foo", "many/many.txt"],
        &["-o", "foo", "many/many.txt"],
        &["--heading", "-n", "foo", "many"],
        &["-v", "zzz", "many/many.txt"],
        &["-o", "foo", "long/single.txt"],
        &["-A", "1", "foo", "many/many.txt"],
        &["--color=always", "foo", "many/many.txt"],
    ] {
        cases.push(Case::new("pipe", args).closed_stdout());
    }
    cases.push(Case::new("pipe", &["-j", "1", "foo", "many"]).closed_stdout());
    cases.push(Case::new("pipe", &["--sort", "path", "foo", "many", "par"]).closed_stdout());
    for args in [
        &["foo", "many"][..],
        &["--json", "foo", "many"],
        &["-n", "foo", "many"],
        &["-o", "foo", "many"],
    ] {
        cases.push(
            Case::new("pipe-threads", args)
                .closed_stdout()
                .default_threads(),
        );
    }
    cases
}

pub fn cases() -> Vec<Case> {
    let mut cases = locked();
    cases.extend(missing_paths());
    cases.extend(configuration());
    cases.extend(bad_input());
    cases.extend(no_arguments());
    cases.extend(closed_stdout());
    cases
}
