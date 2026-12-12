//! Terminal and environment-variable defaults.

use neog_common::ColorChoice;

use crate::common::{CliEnv, error_of_in, parse_in, piped, tty};

fn with(term: Option<&str>, no_color: bool) -> CliEnv {
    CliEnv {
        term: term.map(str::to_owned),
        no_color,
        ..tty()
    }
}

#[test]
fn a_terminal_gets_headings_line_numbers_and_colour() {
    let printer = parse_in(&["x", "src"], &tty()).printer;
    assert!(printer.heading && printer.line_number && printer.with_filename);
    assert_eq!(
        printer.color_choice,
        ColorChoice::Always,
        "auto resolves to always"
    );
}

#[test]
fn a_pipe_gets_the_plain_format() {
    let printer = parse_in(&["x", "src"], &piped()).printer;
    assert!(!printer.heading && !printer.line_number);
    assert_eq!(
        printer.color_choice,
        ColorChoice::Never,
        "auto resolves to never"
    );
}

#[test]
fn one_file_on_a_terminal_has_line_numbers_but_no_filename() {
    let printer = parse_in(&["x", "Cargo.toml"], &tty()).printer;
    assert!(printer.line_number && !printer.with_filename);
}

#[test]
fn stdin_alone_gets_no_line_numbers_even_on_a_terminal() {
    let env = CliEnv {
        is_stdin_readable_pipe: true,
        ..tty()
    };
    assert!(!parse_in(&["x"], &env).printer.line_number);
    assert!(!parse_in(&["x", "-"], &tty()).printer.line_number);
    assert!(parse_in(&["x", "-", "-n"], &tty()).printer.line_number);
}

#[test]
fn no_color_term_dumb_and_a_missing_term_turn_auto_colour_off() {
    let colour = |env: &CliEnv| parse_in(&["x", "src"], env).printer.color_choice;
    assert_eq!(colour(&with(Some("xterm"), false)), ColorChoice::Always);
    assert_eq!(colour(&with(Some("xterm"), true)), ColorChoice::Never);
    assert_eq!(colour(&with(Some("dumb"), false)), ColorChoice::Never);
    assert_eq!(colour(&with(None, false)), ColorChoice::Never);
}

#[test]
fn explicit_colour_ignores_the_environment() {
    let env = with(Some("dumb"), true);
    let always = parse_in(&["--color=always", "x", "src"], &env).printer;
    assert_eq!(always.color_choice, ColorChoice::Always);
    let ansi = parse_in(&["--color=ansi", "x", "src"], &env).printer;
    assert_eq!(ansi.color_choice, ColorChoice::Ansi);
    let never = parse_in(&["--color=never", "x", "src"], &tty()).printer;
    assert_eq!(never.color_choice, ColorChoice::Never);
}

#[test]
fn vimgrep_overrides_the_terminal_defaults() {
    let printer = parse_in(&["--vimgrep", "x", "Cargo.toml"], &tty()).printer;
    assert!(printer.vimgrep && printer.column && printer.line_number);
    assert!(printer.with_filename && !printer.heading);
    assert_eq!(
        printer.color_choice,
        ColorChoice::Always,
        "colour follows --color, not vimgrep"
    );
    let printer = parse_in(&["--vimgrep", "-N", "--no-column", "x", "src"], &piped()).printer;
    assert!(!printer.line_number && !printer.column);
    let printer = parse_in(&["--vimgrep", "--heading", "x", "src"], &tty()).printer;
    assert!(!printer.heading, "--vimgrep never prints headings");
}

#[test]
fn column_implies_line_numbers_unless_disabled() {
    assert!(
        parse_in(&["--column", "x", "src"], &piped())
            .printer
            .line_number
    );
    assert!(
        !parse_in(&["--column", "-N", "x", "src"], &piped())
            .printer
            .line_number
    );
}

#[test]
fn thread_count_comes_from_the_flag_then_the_variable_then_the_machine() {
    let threads = |env: &CliEnv, args: &[&str]| {
        let mut all = args.to_vec();
        all.extend(["x", "src"]);
        parse_in(&all, env).walk.threads
    };
    let env = |value: Option<&str>, cores: usize| CliEnv {
        ripgrep_threads: value.map(str::to_owned),
        available_parallelism: cores,
        ..piped()
    };
    assert_eq!(threads(&env(None, 4), &[]), 4);
    assert_eq!(
        threads(&env(None, 64), &[]),
        12,
        "the automatic count stops at 12"
    );
    assert_eq!(threads(&env(Some("3"), 8), &[]), 3);
    assert_eq!(threads(&env(Some("0"), 8), &[]), 8);
    assert_eq!(threads(&env(Some("3"), 8), &["-j", "5"]), 5);
    assert_eq!(threads(&env(Some("3"), 8), &["-j", "0"]), 3);
    assert_eq!(threads(&env(None, 8), &["-j", "1000"]), 256);
    assert_eq!(threads(&env(Some("1000"), 8), &[]), 256);
    assert_eq!(threads(&env(Some("3"), 8), &["--sort", "path"]), 1);
}

#[test]
fn the_requested_count_survives_sorting_and_a_single_file() {
    let requested = |env: &CliEnv, args: &[&str]| {
        let parsed = parse_in(args, env);
        (parsed.walk.requested_threads, parsed.walk.threads)
    };
    let env = |value: Option<&str>, cores: usize| CliEnv {
        ripgrep_threads: value.map(str::to_owned),
        available_parallelism: cores,
        ..piped()
    };
    assert_eq!(requested(&env(None, 64), &["x", "src"]), (12, 12));
    assert_eq!(requested(&env(None, 4), &["x", "Cargo.toml"]), (4, 1));
    assert_eq!(
        requested(&env(Some("3"), 8), &["--sort", "path", "x"]),
        (3, 1)
    );
    assert_eq!(
        requested(&env(Some("3"), 8), &["-j1", "x", "Cargo.toml"]),
        (1, 1)
    );
    assert_eq!(
        requested(&env(None, 8), &["-j", "1000", "x", "Cargo.toml"]),
        (256, 1)
    );
}

#[test]
fn a_bad_thread_variable_is_an_error() {
    for bad in ["abc", "-1", "", " 3", "3x"] {
        let env = CliEnv {
            ripgrep_threads: Some(bad.to_owned()),
            ..piped()
        };
        let message = error_of_in(&["x"], &env);
        assert!(
            message.starts_with("invalid RIPGREP_THREADS value"),
            "{bad:?}: {message}"
        );
    }
}

#[test]
fn a_bad_thread_variable_is_ignored_when_the_flag_gives_a_count() {
    let env = CliEnv {
        ripgrep_threads: Some("abc".to_owned()),
        ..piped()
    };
    assert_eq!(parse_in(&["-j", "5", "x", "src"], &env).walk.threads, 5);
    assert!(error_of_in(&["-j", "0", "x"], &env).contains("RIPGREP_THREADS"));
    assert!(error_of_in(&["--sort", "path", "x"], &env).contains("RIPGREP_THREADS"));
}

#[test]
fn json_defaults_to_line_numbers_and_stats() {
    let parsed = parse_in(&["--json", "x", "src"], &piped());
    assert!(parsed.printer.line_number && parsed.printer.stats);
    assert!(parsed.search.need_line_numbers);
}
