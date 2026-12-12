//! Modes that stop before a search, and the modes that list instead of search.

use neog_common::{TypeDef, TypeEdit};
use neog_flags::RunMode;

use crate::common::{error_of, parse};

#[test]
fn help_and_version_flags_pick_their_mode() {
    assert_eq!(parse(&["-h"]).mode, RunMode::HelpShort);
    assert_eq!(parse(&["--help"]).mode, RunMode::HelpLong);
    assert_eq!(parse(&["-V"]).mode, RunMode::Version);
    assert_eq!(parse(&["--version"]).mode, RunMode::Version);
    assert_eq!(parse(&["--pcre2-version"]).mode, RunMode::Pcre2Version);
}

#[test]
fn the_last_special_flag_wins() {
    assert_eq!(parse(&["-h", "-V"]).mode, RunMode::Version);
    assert_eq!(parse(&["-V", "-h"]).mode, RunMode::HelpShort);
    assert_eq!(parse(&["--version", "--help"]).mode, RunMode::HelpLong);
    assert_eq!(
        parse(&["--help", "--pcre2-version"]).mode,
        RunMode::Pcre2Version
    );
}

#[test]
fn special_modes_need_no_pattern_and_skip_input_checks() {
    assert_eq!(
        parse(&["--help", "-f", "/nonexistent/patterns"]).mode,
        RunMode::HelpLong
    );
    assert_eq!(
        parse(&["foo", "--version", "--in", "-", "-"]).mode,
        RunMode::Version
    );
    assert_eq!(parse(&["--debug", "--version"]).mode, RunMode::Version);
    assert!(parse(&["--debug", "--version"]).debug);
    assert_eq!(parse(&["--type-add", "bad", "-h"]).mode, RunMode::HelpShort);
    assert!(error_of(&["--type-add", "bad", "--type-list"]).contains("invalid definition"));
}

#[test]
fn bad_flags_still_fail_next_to_a_special_mode() {
    assert!(error_of(&["--version", "--nonexistent"]).starts_with("unrecognized flag"));
    assert!(error_of(&["--help", "-m", "x"]).contains("not a valid number"));
}

#[test]
fn type_list_keeps_the_type_edits_and_needs_no_pattern() {
    let parsed = parse(&[
        "--type-add",
        "foo:*.foo",
        "--type-clear",
        "rust",
        "--type-list",
    ]);
    assert_eq!(parsed.mode, RunMode::TypeList);
    assert_eq!(
        parsed.walk.types.edits,
        [
            TypeEdit::Add(TypeDef {
                name: "foo".to_owned(),
                globs: vec!["*.foo".to_owned()]
            }),
            TypeEdit::Clear("rust".to_owned()),
        ]
    );
    assert!(parsed.search.patterns.is_empty());
}

#[test]
fn files_mode_takes_every_positional_as_a_path() {
    let parsed = parse(&["--files", "src", "tests"]);
    assert_eq!(parsed.mode, RunMode::Files);
    assert!(parsed.walk.files_only && !parsed.walk.preopen_files);
    assert_eq!(parsed.walk.paths.len(), 2);
    assert!(parsed.search.patterns.is_empty());
}

#[test]
fn generate_is_checked_then_refused() {
    assert!(error_of(&["--generate=bogus"]).contains("unrecognized"));
    assert!(error_of(&["--generate=man"]).contains("not supported"));
}
