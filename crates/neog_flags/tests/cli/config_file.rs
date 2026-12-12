//! `RIPGREP_CONFIG_PATH`.

use std::ffi::OsString;

use neog_common::ErrorSink;
use neog_flags::{CliEnv, ParsedArgs, parse_args};

use crate::common::{Capture, TempDir, os, piped};

fn env_with(path: &str) -> CliEnv {
    CliEnv {
        ripgrep_config_path: Some(OsString::from(path)),
        ..piped()
    }
}

fn parse_with_config(contents: &[u8], args: &[&str]) -> ParsedArgs {
    let dir = TempDir::new("config");
    let path = dir.write("rg.conf", contents);
    let sink = ErrorSink::with_writer(false, Box::new(std::io::sink()));
    match parse_args(&os(args), &env_with(&path), &sink) {
        Ok(parsed) => parsed,
        Err(error) => panic!("{args:?} should parse: {error}"),
    }
}

#[test]
fn config_arguments_go_before_the_command_line() {
    let parsed = parse_with_config(b"-n\n--max-count=2\n", &["x", "src"]);
    assert!(parsed.printer.line_number);
    assert_eq!(parsed.search.max_count, Some(2));
    let parsed = parse_with_config(b"-n\n--max-count=2\n", &["-N", "-m", "9", "x", "src"]);
    assert!(!parsed.printer.line_number, "the command line wins");
    assert_eq!(parsed.search.max_count, Some(9));
}

#[test]
fn a_thread_count_in_the_file_is_the_requested_count_even_when_sorting() {
    let parsed = parse_with_config(b"-j1\n", &["--sort", "path", "x", "src"]);
    assert_eq!((parsed.walk.requested_threads, parsed.walk.threads), (1, 1));
    let parsed = parse_with_config(b"-j3\n", &["--sort", "path", "x", "src"]);
    assert_eq!((parsed.walk.requested_threads, parsed.walk.threads), (3, 1));
}

#[test]
fn comments_blanks_and_padding_are_ignored() {
    let contents = b"# a comment\n\n   \n  --hidden  \r\n\t# indented\n-g\n*.rs\n";
    let parsed = parse_with_config(contents, &["x", "src"]);
    assert!(parsed.walk.hidden);
    assert_eq!(parsed.walk.globs.len(), 1);
    assert_eq!(parsed.walk.globs[0].pattern, "*.rs");
}

#[test]
fn a_leading_bom_stays_in_the_first_argument() {
    let parsed = parse_with_config(b"\xEF\xBB\xBF--hidden\n", &["x", "src"]);
    assert!(
        !parsed.walk.hidden,
        "rg does not strip it, so the line is a pattern"
    );
    assert_eq!(parsed.search.patterns, ["\u{feff}--hidden"]);
}

#[test]
fn each_line_is_one_literal_argument() {
    let parsed = parse_with_config(b"-g *.rs\n", &["x", "src"]);
    assert_eq!(
        parsed.walk.globs[0].pattern, " *.rs",
        "the space belongs to the value"
    );
    let parsed = parse_with_config(b"--glob=a b\n", &["x", "src"]);
    assert_eq!(parsed.walk.globs[0].pattern, "a b");
}

#[test]
fn no_config_before_the_double_dash_skips_the_file() {
    let parsed = parse_with_config(b"--hidden\n", &["--no-config", "x", "src"]);
    assert!(!parsed.walk.hidden);
    let parsed = parse_with_config(b"--hidden\n", &["x", "src", "--no-config"]);
    assert!(!parsed.walk.hidden);
}

#[test]
fn no_config_after_the_double_dash_is_a_path() {
    let parsed = parse_with_config(b"--hidden\n", &["x", "--", "--no-config"]);
    assert!(parsed.walk.hidden, "the file was read");
    assert_eq!(parsed.walk.paths, [std::path::PathBuf::from("--no-config")]);
}

#[test]
fn no_config_as_a_flag_value_does_not_count() {
    let parsed = parse_with_config(b"--hidden\n", &["-e", "--no-config", "src"]);
    assert!(parsed.walk.hidden);
    assert_eq!(parsed.search.patterns, ["--no-config"]);
}

#[test]
fn a_config_line_can_supply_the_pattern() {
    let parsed = parse_with_config(b"needle\n", &["src"]);
    assert_eq!(parsed.search.patterns, ["needle"]);
    let parsed = parse_with_config(b"-e\nneedle\n", &["src"]);
    assert_eq!(parsed.search.patterns, ["needle"]);
}

#[test]
fn an_unreadable_file_warns_and_the_run_goes_on() {
    let capture = Capture::default();
    let sink = ErrorSink::with_writer(false, Box::new(capture.clone()));
    let env = env_with("/nonexistent/neog-flags-test.conf");
    let parsed = parse_args(&os(&["x", "src"]), &env, &sink).unwrap();
    assert_eq!(parsed.search.patterns, ["x"]);
    let text = capture.text();
    assert!(text.contains("RIPGREP_CONFIG_PATH"), "{text}");
    assert!(text.contains("No such file or directory"), "{text}");
    assert!(!sink.has_error(), "a warning never sets the exit status");
}

#[test]
fn a_directory_in_place_of_the_file_warns_too() {
    let dir = TempDir::new("configdir");
    let capture = Capture::default();
    let sink = ErrorSink::with_writer(false, Box::new(capture.clone()));
    let env = env_with(&dir.path().to_string_lossy());
    assert!(parse_args(&os(&["x"]), &env, &sink).is_ok());
    assert!(capture.text().contains("failed to read"));
    assert!(!sink.has_error());
}

#[test]
fn no_config_and_an_empty_path_stay_silent() {
    let capture = Capture::default();
    let sink = ErrorSink::with_writer(false, Box::new(capture.clone()));
    let env = env_with("/nonexistent/neog-flags-test.conf");
    assert!(parse_args(&os(&["--no-config", "x"]), &env, &sink).is_ok());
    assert!(capture.text().is_empty());
    assert!(parse_args(&os(&["x"]), &env_with(""), &sink).is_ok());
    assert!(capture.text().is_empty());
    assert!(parse_args(&os(&["x", "--", "--no-config"]), &env, &sink).is_ok());
    assert!(
        !capture.text().is_empty(),
        "after -- the file is still read"
    );
}

#[test]
fn a_bad_flag_in_the_file_is_an_error() {
    let dir = TempDir::new("badconfig");
    let path = dir.write("rg.conf", b"--nonexistent\n");
    let sink = ErrorSink::with_writer(false, Box::new(std::io::sink()));
    let error = parse_args(&os(&["x"]), &env_with(&path), &sink).unwrap_err();
    assert_eq!(error.message, "unrecognized flag --nonexistent");
}

#[test]
fn a_config_double_dash_ends_the_flags_for_the_command_line_too() {
    let parsed = parse_with_config(b"--\n", &["-c", "src"]);
    assert_eq!(parsed.search.patterns, ["-c"]);
    assert_eq!(parsed.walk.paths, [std::path::PathBuf::from("src")]);
}
