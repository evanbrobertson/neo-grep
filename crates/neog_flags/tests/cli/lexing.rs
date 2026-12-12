//! How the command line is split: clusters, attached values, `=`, and `--`.

use neog_common::CaseMode;

use crate::common::{error_of, parse};

#[test]
fn short_clusters_expand_into_flags() {
    let parsed = parse(&["-inw", "foo"]);
    assert_eq!(parsed.search.case_mode, CaseMode::Insensitive);
    assert!(parsed.search.word_regexp);
    assert!(parsed.printer.line_number);
    assert_eq!(parsed.search.patterns, ["foo"]);
}

#[test]
fn values_attach_to_a_short_flag() {
    let parsed = parse(&["-A5", "-m10", "-eFOO", "-g*.rs"]);
    assert_eq!(parsed.search.context.after, 5);
    assert_eq!(parsed.search.max_count, Some(10));
    assert_eq!(parsed.search.patterns, ["FOO"]);
    assert_eq!(parsed.walk.globs[0].pattern, "*.rs");
}

#[test]
fn a_valued_flag_in_a_cluster_takes_the_rest() {
    let parsed = parse(&["-cm1", "foo"]);
    assert_eq!(parsed.search.max_count, Some(1));
    assert_eq!(parsed.search.patterns, ["foo"]);
    let parsed = parse(&["-nA2", "foo"]);
    assert!(parsed.printer.line_number);
    assert_eq!(parsed.search.context.after, 2);
}

#[test]
fn every_value_spelling_agrees() {
    let spellings: [&[&str]; 5] = [
        &["--max-count=3", "foo"],
        &["--max-count", "3", "foo"],
        &["-m=3", "foo"],
        &["-m", "3", "foo"],
        &["-m3", "foo"],
    ];
    for args in spellings {
        assert_eq!(parse(args).search.max_count, Some(3), "{args:?}");
    }
}

#[test]
fn double_dash_ends_the_flags() {
    let parsed = parse(&["--", "-c", "a.txt"]);
    assert_eq!(parsed.search.patterns, ["-c"]);
    assert_eq!(parsed.walk.paths.len(), 1);
    assert_eq!(
        parsed.search.fast_path,
        neog_common::SearchFastPath::General
    );
    let parsed = parse(&["-c", "--", "foo", "-n"]);
    assert_eq!(parsed.walk.paths.len(), 1, "-n is a path after --");
    assert!(!parsed.printer.line_number);
}

#[test]
fn flags_and_positionals_mix() {
    let parsed = parse(&["foo", "a.txt", "-i", "b.txt", "-w"]);
    assert_eq!(parsed.search.patterns, ["foo"]);
    assert_eq!(parsed.walk.paths.len(), 2);
    assert_eq!(parsed.search.case_mode, CaseMode::Insensitive);
    assert!(parsed.search.word_regexp);
}

#[test]
fn a_lone_dash_is_stdin_not_a_flag() {
    let parsed = parse(&["foo", "-"]);
    assert!(parsed.walk.search_stdin);
    assert!(parsed.walk.paths.is_empty());
}

#[test]
fn a_value_may_look_like_a_flag() {
    assert_eq!(parse(&["-e", "-foo"]).search.patterns, ["-foo"]);
    assert_eq!(parse(&["-e", "--", "x"]).search.patterns, ["--"]);
    assert_eq!(
        parse(&["--regexp=-x", "-e", "-y"]).search.patterns,
        ["-x", "-y"]
    );
    assert!(error_of(&["-A", "-1", "foo"]).contains("not a valid number"));
}

#[test]
fn bad_lexing_is_an_error() {
    assert_eq!(
        error_of(&["--nonexistent", "foo"]),
        "unrecognized flag --nonexistent"
    );
    assert_eq!(error_of(&["-Z", "foo"]), "unrecognized flag -Z");
    assert!(error_of(&["-e"]).starts_with("missing value for flag -e"));
    assert!(error_of(&["--max-count"]).starts_with("missing value for flag --max-count"));
    assert!(error_of(&["--count=1", "foo"]).contains("unexpected argument for option '--count'"));
    assert!(error_of(&["-c=1", "foo"]).contains("unexpected argument for option '-c'"));
    assert!(error_of(&["--no-quiet", "foo"]).starts_with("unrecognized flag"));
}

#[test]
fn long_flags_are_not_abbreviated() {
    assert!(error_of(&["--max-co=3", "foo"]).starts_with("unrecognized flag"));
}
