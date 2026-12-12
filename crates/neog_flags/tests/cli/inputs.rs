//! Patterns, paths, stdin, and the `--in` lists.

use std::path::PathBuf;

use neog_common::{InFileDelimiter, InFileSpec};

use crate::common::{CliEnv, TempDir, error_of, parse, parse_in, piped};

fn stdin_env() -> CliEnv {
    CliEnv {
        is_stdin_readable_pipe: true,
        ..piped()
    }
}

#[test]
fn the_first_positional_is_the_pattern() {
    let parsed = parse(&["foo", "src", "tests"]);
    assert_eq!(parsed.search.patterns, ["foo"]);
    assert_eq!(
        parsed.walk.paths,
        [PathBuf::from("src"), PathBuf::from("tests")]
    );
}

#[test]
fn dash_e_makes_every_positional_a_path() {
    let parsed = parse(&["-e", "foo", "-e", "bar", "src", "tests"]);
    assert_eq!(parsed.search.patterns, ["foo", "bar"]);
    assert_eq!(parsed.walk.paths.len(), 2);
}

#[test]
fn pattern_files_follow_rg_line_rules() {
    let dir = TempDir::new("patterns");
    let blank = dir.write("blank.txt", b"foo\n\nbar\n");
    assert_eq!(parse(&["-f", &blank]).search.patterns, ["foo", "", "bar"]);
    let crlf = dir.write("crlf.txt", b"foo\r\nbar\r\n");
    assert_eq!(parse(&["-f", &crlf]).search.patterns, ["foo", "bar"]);
    let empty = dir.write("empty.txt", b"");
    let parsed = parse(&["-f", &empty, "src"]);
    assert!(
        parsed.search.patterns.is_empty(),
        "an empty file matches nothing"
    );
    assert_eq!(
        parsed.walk.paths.len(),
        1,
        "its positional is a path, not a pattern"
    );
    let mixed = parse(&["-e", "baz", "-f", &blank, "-e", "foo"]);
    assert_eq!(
        mixed.search.patterns,
        ["baz", "foo", "", "bar"],
        "repeats are dropped"
    );
}

#[test]
fn bad_pattern_files_are_errors() {
    let dir = TempDir::new("badpatterns");
    let invalid = dir.write("bad.txt", b"ok\n\xff\n");
    assert!(error_of(&["-f", &invalid]).contains("invalid UTF-8"));
    let missing = dir.path().join("missing.txt");
    assert!(error_of(&["-f", &missing.to_string_lossy()]).contains("missing.txt"));
}

#[test]
fn no_path_searches_the_current_directory() {
    let parsed = parse(&["foo"]);
    assert_eq!(parsed.walk.paths, [PathBuf::from(".")]);
    assert!(parsed.walk.strip_cwd_prefix && !parsed.walk.search_stdin);
    assert!(parsed.printer.with_filename);
}

#[test]
fn no_path_with_a_readable_stdin_searches_stdin() {
    let parsed = parse_in(&["foo"], &stdin_env());
    assert!(parsed.walk.search_stdin && parsed.walk.paths.is_empty());
    assert!(!parsed.walk.strip_cwd_prefix && !parsed.printer.with_filename);
    assert_eq!(parsed.walk.threads, 1);
}

#[test]
fn a_listing_never_searches_stdin() {
    let parsed = parse_in(&["--files"], &stdin_env());
    assert!(!parsed.walk.search_stdin);
    assert_eq!(parsed.walk.paths, [PathBuf::from(".")]);
    assert!(parse_in(&["--files", "-"], &stdin_env()).walk.search_stdin);
}

#[test]
fn an_explicit_dash_is_stdin_even_without_a_pipe() {
    let parsed = parse(&["foo", "-"]);
    assert!(parsed.walk.search_stdin && parsed.walk.paths.is_empty());
    assert!(!parsed.printer.with_filename, "stdin alone is one file");
    let parsed = parse(&["foo", "-", "src"]);
    assert!(parsed.walk.search_stdin);
    assert_eq!(parsed.walk.paths, [PathBuf::from("src")]);
    assert!(parsed.printer.with_filename);
}

#[test]
fn filenames_default_on_for_directories_and_several_paths() {
    assert!(!parse(&["x", "Cargo.toml"]).printer.with_filename);
    assert!(parse(&["x", "src"]).printer.with_filename);
    assert!(
        parse(&["x", "Cargo.toml", "Cargo.toml"])
            .printer
            .with_filename
    );
    assert!(parse(&["x", "-H", "Cargo.toml"]).printer.with_filename);
    assert!(!parse(&["x", "-I", "src"]).printer.with_filename);
    assert!(!parse(&["x", "does-not-exist"]).printer.with_filename);
    assert_eq!(parse(&["x", "Cargo.toml"]).walk.threads, 1);
    assert_eq!(parse(&["x", "src"]).walk.threads, 8);
}

#[test]
fn in_lists_are_kept_in_order_with_their_delimiter() {
    let parsed = parse(&["--in", "a.lst", "--in0", "b.lst", "--in", "-", "x"]);
    assert_eq!(
        parsed.walk.in_files,
        [
            InFileSpec {
                path: "a.lst".into(),
                delimiter: InFileDelimiter::Newline
            },
            InFileSpec {
                path: "b.lst".into(),
                delimiter: InFileDelimiter::Nul
            },
            InFileSpec {
                path: "-".into(),
                delimiter: InFileDelimiter::Newline
            },
        ]
    );
    assert!(
        parsed.walk.paths.is_empty(),
        "a list replaces the implicit current directory"
    );
    assert!(!parsed.walk.strip_cwd_prefix && !parsed.walk.search_stdin);
}

#[test]
fn in_lists_follow_positional_paths_and_set_the_filename_default() {
    let dir = TempDir::new("inlists");
    let one = dir.write("one.lst", b"Cargo.toml\n");
    let two = dir.write("two.lst", b"Cargo.toml\nsrc\n");
    let nul = dir.write("nul.lst", b"Cargo.toml\0");
    assert!(!parse(&["--in", &one, "x"]).printer.with_filename);
    assert!(!parse(&["--in0", &nul, "x"]).printer.with_filename);
    assert!(parse(&["--in", &two, "x"]).printer.with_filename);
    assert!(
        parse(&["--in", &one, "x", "Cargo.toml"])
            .printer
            .with_filename
    );
    assert!(
        parse(&["--in", "-", "x"]).printer.with_filename,
        "stdin lists cannot be read ahead"
    );
    let parsed = parse(&["x", "src", "--in", &one]);
    assert_eq!(parsed.walk.paths, [PathBuf::from("src")]);
}

#[test]
fn stdin_has_one_reader() {
    assert!(error_of(&["--in", "-", "--in0", "-", "x"]).contains("already been consumed"));
    assert_eq!(
        error_of(&["--in", "-", "x", "-"]),
        "error: attempted to read from stdin: stdin has already been consumed"
    );
    assert!(error_of(&["--in0", "-", "--in", "-", "x"]).contains("--in"));
}

#[test]
fn preopening_depends_on_the_preprocessor_and_files_mode() {
    assert!(parse(&["x"]).walk.preopen_files);
    assert!(!parse(&["--pre", "cat", "x"]).walk.preopen_files);
    assert!(parse(&["--pre", "cat", "--no-pre", "x"]).walk.preopen_files);
    assert!(parse(&["--pre", "", "x"]).walk.preopen_files);
    assert!(
        parse(&["-z", "x"]).walk.preopen_files,
        "a descriptor can be decompressed"
    );
    assert!(!parse(&["--files"]).walk.preopen_files);
    let parsed = parse(&[
        "--pre",
        "cat",
        "--pre-glob",
        "*.pdf",
        "--pre-glob",
        "!a.pdf",
        "x",
    ]);
    assert_eq!(parsed.search.pre_command, Some(PathBuf::from("cat")));
    assert_eq!(parsed.search.pre_globs.len(), 2);
    assert!(!parsed.search.pre_globs[0].case_insensitive);
}

#[test]
fn globs_come_in_rg_order() {
    let parsed = parse(&["-g", "a", "--iglob", "B", "-G", "c", "--glob", "!d", "x"]);
    let globs: Vec<(&str, bool)> = parsed
        .walk
        .globs
        .iter()
        .map(|glob| (glob.pattern.as_str(), glob.case_insensitive))
        .collect();
    assert_eq!(
        globs,
        [("a", false), ("!c", false), ("!d", false), ("B", true)]
    );
    let parsed = parse(&["-g", "a", "--glob-case-insensitive", "--iglob", "b", "x"]);
    assert!(parsed.walk.globs.iter().all(|glob| glob.case_insensitive));
}

#[test]
fn walk_limits_and_lists_are_recorded() {
    let parsed = parse(&[
        "-d",
        "2",
        "--max-filesize",
        "10M",
        "--ignore-file",
        "i1",
        "--ignore-file",
        "i2",
        "x",
    ]);
    assert_eq!(parsed.walk.max_depth, Some(2));
    assert_eq!(parsed.walk.max_filesize, Some(10 << 20));
    assert_eq!(
        parsed.walk.ignore_files,
        [PathBuf::from("i1"), PathBuf::from("i2")]
    );
    assert_eq!(parse(&["--maxdepth", "0", "x"]).walk.max_depth, Some(0));
    assert!(parse(&["-.", "x"]).walk.hidden);
}
