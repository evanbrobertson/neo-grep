//! Which dedicated search loop a command line may use.

use neog_common::SearchFastPath::{self, CountLines, CountMatches, Exists, General, InvertBulk};

use crate::common::parse;

/// The fast path of a search of the single file `Cargo.toml` (no filename, no terminal).
fn path_of(args: &[&str]) -> SearchFastPath {
    let mut all = args.to_vec();
    all.extend(["x", "Cargo.toml"]);
    parse(&all).search.fast_path
}

#[test]
fn a_plain_search_is_general() {
    assert_eq!(path_of(&[]), General);
    assert_eq!(path_of(&["-n", "-o", "-A2"]), General);
    assert_eq!(path_of(&["--json"]), General);
}

#[test]
fn existence_searches_stop_at_the_first_match() {
    assert_eq!(path_of(&["-l"]), Exists);
    assert_eq!(path_of(&["-q"]), Exists);
    assert_eq!(path_of(&["--files-without-match"]), Exists);
    assert_eq!(path_of(&["-l", "-A3", "-n", "-i"]), Exists);
}

#[test]
fn existence_searches_fall_back_when_a_flag_needs_every_line() {
    assert_eq!(path_of(&["-l", "-v"]), General);
    assert_eq!(path_of(&["-l", "--stats"]), General);
    assert_eq!(path_of(&["-l", "-m", "0"]), General);
    assert_eq!(path_of(&["-l", "-U"]), General);
    assert_eq!(path_of(&["-l", "--stop-on-nonmatch"]), General);
    assert_eq!(path_of(&["-l", "-m", "1"]), Exists);
}

#[test]
fn counting_has_two_paths() {
    assert_eq!(path_of(&["-c"]), CountLines);
    assert_eq!(path_of(&["-c", "-m", "2"]), CountLines);
    assert_eq!(path_of(&["-c", "-o"]), CountMatches);
    assert_eq!(path_of(&["--count-matches"]), CountMatches);
    assert_eq!(path_of(&["--count-matches", "-v"]), General);
    assert_eq!(path_of(&["--count-matches", "-m", "2"]), General);
    assert_eq!(path_of(&["-c", "-v"]), General);
    assert_eq!(path_of(&["-c", "-U"]), General);
    assert_eq!(path_of(&["-c", "--stats"]), General);
}

#[test]
fn inverted_bare_lines_are_copied_in_bulk() {
    assert_eq!(path_of(&["-v"]), InvertBulk);
    assert_eq!(path_of(&["-v", "--crlf"]), InvertBulk);
    assert_eq!(path_of(&["-v", "-n"]), General);
    assert_eq!(path_of(&["-v", "-H"]), General);
    assert_eq!(path_of(&["-v", "--column"]), General);
    assert_eq!(path_of(&["-v", "-b"]), General);
    assert_eq!(path_of(&["-v", "-o"]), General);
    assert_eq!(path_of(&["-v", "-M", "10"]), General);
    assert_eq!(path_of(&["-v", "--passthru"]), General);
    assert_eq!(path_of(&["-v", "-m", "5"]), General);
    assert_eq!(path_of(&["-v", "-A1"]), General);
    assert_eq!(path_of(&["-v", "--trim"]), General);
    assert_eq!(path_of(&["-v", "--vimgrep"]), General);
    assert_eq!(path_of(&["-v", "--stats"]), General);
    assert_eq!(path_of(&["-v", "--json"]), General);
}

#[test]
fn inverted_lines_in_several_files_carry_filenames() {
    assert_eq!(parse(&["-v", "x", "src"]).search.fast_path, General);
    assert_eq!(
        parse(&["-v", "-I", "x", "src"]).search.fast_path,
        InvertBulk
    );
}

#[test]
fn a_highlight_colour_blocks_the_bulk_copy_only_when_colour_is_on() {
    let on = ["-v", "--color=always", "--colors", "highlight:bg:red"];
    assert_eq!(path_of(&on), General);
    let off = ["-v", "--color=never", "--colors", "highlight:bg:red"];
    assert_eq!(path_of(&off), InvertBulk);
    assert_eq!(path_of(&["-v", "--color=always"]), InvertBulk);
}
