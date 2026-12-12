//! Messages for bad values. The wording follows `rg`.

use crate::common::{error_of, parse};

fn assert_error(args: &[&str], needle: &str) {
    let message = error_of(args);
    assert!(message.contains(needle), "{args:?}: {message}");
}

#[test]
fn numbers_must_be_plain_decimals() {
    assert_error(
        &["-m", "abc", "x"],
        "error parsing flag -m: value is not a valid number",
    );
    assert_error(
        &["--max-depth", "-1", "x"],
        "error parsing flag --max-depth",
    );
    assert_error(&["-A", "", "x"], "cannot parse integer from empty string");
    assert_error(&["-j", "abc", "x"], "error parsing flag -j");
    assert_error(
        &["--max-bytes", "1K", "x"],
        "error parsing flag --max-bytes",
    );
    assert_error(&["-M", "1.5", "x"], "error parsing flag -M");
    assert_error(&["-m", "99999999999999999999999", "x"], "too large");
}

#[test]
fn sizes_take_suffixes_only_where_rg_does() {
    let parsed = parse(&[
        "--max-filesize",
        "2K",
        "--regex-size-limit=3M",
        "--dfa-size-limit",
        "1G",
        "x",
    ]);
    assert_eq!(parsed.walk.max_filesize, Some(2048));
    assert_eq!(parsed.search.regex_size_limit, Some(3 << 20));
    assert_eq!(parsed.search.dfa_size_limit, Some(1 << 30));
    assert_error(&["--max-filesize", "5x", "x"], "invalid size");
    assert_error(&["--regex-size-limit", "K", "x"], "invalid size");
}

#[test]
fn max_bytes_is_a_plain_count() {
    assert_eq!(
        parse(&["--max-bytes", "4096", "x"]).search.max_bytes,
        Some(4096)
    );
    assert_eq!(parse(&["--max-bytes", "0", "x"]).search.max_bytes, Some(0));
}

#[test]
fn choices_are_checked() {
    assert_error(&["--color", "foo", "x"], "choice 'foo' is unrecognized");
    assert_error(&["--sort", "size", "x"], "choice 'size' is unrecognized");
    assert_error(&["--sortr", "size", "x"], "choice 'size' is unrecognized");
    assert_error(&["--engine", "foo", "x"], "unrecognized regex engine 'foo'");
}

#[test]
fn encodings_are_checked_against_the_label_table() {
    assert_error(&["-E", "foo", "x"], "unknown encoding: foo");
    assert_error(&["-E", "AUTO", "x"], "unknown encoding");
    assert_error(&["-E", "replacement", "x"], "unknown encoding");
    for label in [
        "utf-8",
        "UTF-16LE",
        " latin1 ",
        "shift_jis",
        "gbk",
        "windows-1252",
    ] {
        assert_ne!(
            parse(&["-E", label, "x"]).search.encoding,
            neog_common::EncodingMode::Auto,
        );
    }
    assert_eq!(
        parse(&["-E", "none", "x"]).search.encoding,
        neog_common::EncodingMode::None
    );
    assert_eq!(
        parse(&["-E", "none", "--no-encoding", "x"]).search.encoding,
        neog_common::EncodingMode::Auto
    );
}

#[test]
fn path_separator_is_one_byte() {
    assert_error(&["--path-separator", "ab", "x"], "must be exactly one byte");
    assert_eq!(
        parse(&["--path-separator", "\\", "x"])
            .printer
            .path_separator,
        Some(b'\\')
    );
    assert_eq!(
        parse(&["--path-separator", "\\x2f", "x"])
            .printer
            .path_separator,
        Some(b'/')
    );
    assert_eq!(
        parse(&["--path-separator", "", "x"]).printer.path_separator,
        None
    );
}

#[test]
fn type_definitions_are_checked_for_shape() {
    for bad in [
        "foo",
        "foo:",
        ":*.x",
        "a b:*.x",
        "a:b:c",
        "a:include:",
        "a:b:c:d",
    ] {
        assert_error(&["--type-add", bad, "x"], "invalid definition");
    }
    let parsed = parse(&[
        "--type-add",
        "src:include:cpp,py",
        "-t",
        "src",
        "-T",
        "py",
        "x",
    ]);
    assert_eq!(parsed.walk.types.select, ["src"]);
    assert_eq!(parsed.walk.types.negate, ["py"]);
    assert_eq!(parsed.walk.types.edits.len(), 1);
}

#[test]
fn a_missing_pattern_is_an_error() {
    assert_error(&[], "at least one pattern");
    assert_error(&["-c"], "at least one pattern");
    assert_error(&["-m", "3"], "at least one pattern");
}

#[test]
fn colors_and_hyperlink_formats_report_their_problems() {
    assert_error(&["--colors", "foo", "x"], "invalid color spec format");
    assert_error(
        &["--colors", "match:fg:zzz", "x"],
        "unrecognized color name 'zzz'",
    );
    assert_error(
        &["--hyperlink-format", "foo", "x"],
        "at least a {path} variable is required",
    );
    assert_error(
        &["--hyperlink-format", "{path}", "x"],
        "must start with a valid URL scheme",
    );
}
