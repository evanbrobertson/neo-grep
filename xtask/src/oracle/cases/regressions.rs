//! One group of cases per bug the adversarial review found in the search loops. Each case
//! failed before its fix. The `--no-mmap` ones pin the buffered reader, which `rg` only
//! uses for files it does not map.

use super::{Case, batch};
use crate::oracle::fixtures::content::ZIP_NUL_OFFSETS;

const CAPS: &str = "fix/caps.txt";
const NT: &str = "fix/nt.txt";
const NT3: &str = "fix/nt3.txt";
const M3: &str = "fix/m3.txt";
const MV: &str = "fix/mv.txt";
const CRLF: &str = "fix/crlf.txt";
const T1: &str = "fix/t1.txt";
const BIN: &str = "fix/bin36.dat";
const R1: &str = "fix/r1.txt";
const R2: &str = "fix/r2.txt";
const R4: &str = "fix/r4.txt";
const ADJ: &str = "fix/adj.txt";
const GAP: &str = "fix/gap.txt";
const E4: &str = "fix/e4.txt";
const ANCHOR: &str = "fix/anchor.txt";

/// `-U -r` expands capture groups, with or without a match across lines.
fn block_captures() -> Vec<Case> {
    batch(
        "fix-captures",
        &[
            &["-U", "(foo)(\\d)", "-r", "[$2$1]", CAPS],
            &["-U", "-n", "(foo)(\\d)", "-r", "[$2$1]", CAPS],
            &["-U", "--vimgrep", "(foo)(\\d)", "-r", "[$2$1]", CAPS],
            &["-U", "--column", "(foo)(\\d)", "-r", "<$1|$2>", CAPS],
            &["-U", "(?P<w>foo)(?P<d>\\d)", "-r", "${d}${w}", CAPS],
            &["-U", "(foo)(\\d)", "-r", "[$0]", CAPS],
            &["-U", "-A", "1", "(foo)(\\d)", "-r", "[$2$1]", CAPS],
            &["(foo)(\\d)", "-r", "[$2$1]", CAPS],
        ],
    )
}

/// A line the search found counts once at least, even when its only match is an empty one
/// at the end of an unterminated last line.
fn count_matches_at_eof() -> Vec<Case> {
    batch(
        "fix-count-matches",
        &[
            &["--count-matches", "$", NT],
            &["--count-matches", "$", NT3],
            &["--count-matches", "o*$", NT3],
            &["--count-matches", "", NT],
            &["--count-matches", "-A", "1", "$", NT],
            &["--count-matches", "--crlf", "$", NT],
            &["--count-matches", "-m", "1", "$", NT],
            &["--count-matches", "-v", "x", NT],
            &["-c", "$", NT],
            &["--stats", "$", NT],
            &["--count-matches", "--stats", "$", NT],
            &["--count-matches", "--stats", "$", NT3],
            &["--count-matches", "-m", "5", "$", NT],
            &["--count-matches", "-m", "5", "o*$", NT3],
            &["-c", "--stats", "$", NT],
            &["--json", "$", NT],
            &["-U", "--count-matches", "--stats", "$", NT],
        ],
    )
}

/// `-z` reads a file no decompressor claims as 3 bytes, the rest of an 8-byte header, and
/// then the file, so lines before a NUL past the header are searched.
fn zip_first_reads() -> Vec<Case> {
    let mut cases = batch(
        "fix-zip",
        &[
            &["--sort", "path", "-z", "foo", "zip"],
            &["--sort", "path", "-z", "-c", "foo", "zip"],
            &["--sort", "path", "-z", "-n", "foo", "zip"],
            &["--sort", "path", "-z", "-v", "foo", "zip"],
            &["--sort", "path", "-z", "--json", "foo", "zip"],
            &["--sort", "path", "foo", "zip"],
        ],
    );
    for offset in ZIP_NUL_OFFSETS {
        let path = format!("zip/n{offset:05}.dat");
        for flags in [&["-z"][..], &["-z", "-c"], &["-z", "-a"]] {
            let mut args = flags.to_vec();
            args.extend(["foo", &path]);
            cases.push(Case::new("fix-zip", &args).no_mmap());
        }
        let glob = format!("n{offset:05}.dat");
        cases.push(Case::new("fix-zip", &["-z", "foo", "zip", "-g", &glob]));
    }
    cases
}

/// After `-m`, matching lines in the `-A` lines still count, `-U` lines find their matches
/// in the whole buffer, and the bytes searched end where `rg`'s do.
fn limit_and_context() -> Vec<Case> {
    let mut cases = batch(
        "fix-limit",
        &[
            &["-m", "1", "-c", "-A", "1", ".", M3],
            &["-m", "2", "-c", "-A", "3", ".", M3],
            &["-m", "1", "-c", "-A", "1", "-v", ".", M3],
            &["-m", "1", "--count-matches", "-A", "1", ".", M3],
            &["-m", "1", "-A", "1", "-n", ".", M3],
            &["-m", "1", "-A", "2", "--stats", ".", M3],
            &["-m", "1", "-A", "1", "--json", ".", M3],
            &["-U", "--json", "-m", "1", "-A", "1", "\\s+", CRLF],
            &["-U", "-n", "-m", "1", "-A", "1", "\\s+", CRLF],
            &["-U", "-c", "-m", "1", "-A", "1", "\\s+", CRLF],
            &["-U", "--stats", "-m", "1", "-A", "1", "\\s+", CRLF],
            &["-U", "--stats", "-m", "1", "^", T1],
            &["-U", "--json", "-m", "1", "^", T1],
            &["-U", "--stats", "-m", "1", "-A", "1", "^", T1],
            &["-U", "--stats", "-m", "1", "$", T1],
            &["-U", "--stats", "-m", "1", "cd", T1],
        ],
    );
    for args in [
        &["-m", "1", "-v", "-B", "1", "^$", MV][..],
        &["-m", "1", "-v", "--stats", "ab", T1],
        &["-m", "1", "-v", "--stats", "cd", T1],
        &["-m", "2", "-v", "--stats", "ef", T1],
        &["-m", "1", "-v", "-A", "1", "--stats", "cd", T1],
        &["-m", "1", "-x", "-v", "--json", ".*", T1],
        &["-m", "1", "-x", "-v", "--stats", "ab", T1],
    ] {
        cases.push(Case::new("fix-limit", args).no_mmap());
    }
    cases
}

/// Under `--binary`, before-context is a context line, and `rg`'s printer stops at the first
/// one it sees after NUL, before it counts the match.
fn binary_before_context() -> Vec<Case> {
    let mut cases = Vec::new();
    for args in [
        &["-B", "1", "qux", BIN][..],
        &["-C", "1", "qux", BIN],
        &["--binary", "-C", "1", "\\s+", BIN],
        &["--binary", "-B", "1", "-c", "qux", BIN],
        &["--binary", "-B", "1", "--json", "qux", BIN],
        &["--binary", "-B", "1", "--stats", "qux", BIN],
        &["--binary", "-A", "1", "after", BIN],
        &["--binary", "-B", "1", "-v", "abc", BIN],
        &["-B", "1", "qux", "fix", "-g", "bin36.dat"],
    ] {
        cases.push(Case::new("fix-binary-context", args).no_mmap());
    }
    cases
}

/// Under `-z`, a `-U` search for a pattern that cannot match a line terminator is a line
/// search, so the lines before a NUL past the 8-byte header are searched.
fn zip_blocks() -> Vec<Case> {
    let mut cases = Vec::new();
    for args in [
        &["-z", "-U", "foo", "fixz"][..],
        &["-z", "-U", "-l", "foo", "fixz"],
        &["-z", "-U", "--binary", "foo", "fixz"],
        &["-z", "-U", "foo", "fixz/zz.txt"],
        &["-z", "-U", "-n", "foo", "fixz/zz.txt"],
        &["-z", "-U", "-c", "foo", "fixz/zz.txt"],
        &["-z", "-U", "--json", "foo", "fixz/zz.txt"],
        &["-z", "-U", "--stats", "foo", "fixz/zz.txt"],
        &["-z", "-U", "-a", "foo", "fixz/zz.txt"],
        &["-z", "-U", "--binary", "foo", "fixz/zz.txt"],
        &["-z", "-U", "-q", "foo", "fixz"],
        &["-z", "-U", "foo1\\n", "fixz/zz.txt"],
        &["-z", "-U", "--binary", "foo1\\n", "fixz"],
        &["-z", "-l", "foo", "fixz"],
        &["-U", "-l", "foo", "fixz"],
    ] {
        cases.push(Case::new("fix-zip-block", args).no_mmap());
    }
    cases
}

/// `-U` prints the lines of neighbouring matches as one when a replacement eats their line
/// terminators, and `-m` counts every match.
fn adjacent_blocks() -> Vec<Case> {
    batch(
        "fix-adjacent",
        &[
            &["-U", "-r", "X", "\\n", R1],
            &["-U", "-r", "", "\\n", R1],
            &["-U", "-r", "X", "\\s+", R1],
            &["-U", "-n", "-r", "X", "\\n", R1],
            &["-U", "--vimgrep", "-r", "X", "\\n", R1],
            &["-U", "--json", "-r", "X", "\\n", R1],
            &["-U", "-c", "-r", "X", "\\n", R1],
            &["-U", "--stats", "-r", "X", "\\n", R1],
            &["-U", "-r", "$1", "(a)b\\n", R2],
            &["-U", "-n", "-b", "-r", "X", "foo\\d\\nbar", ADJ],
            &["-U", "-n", "-b", "-r", "X", "foo\\d\\nbar", GAP],
            &["-U", "-n", "-r", "X", "(a|b)\\n", R4],
            &["-U", "-o", "-r", "X", "(a|b)\\n", R4],
            &["-U", "--column", "-r", "X", "(a|b)\\n", R4],
            &["-U", "-r", "X", "\\n", R4],
            &["-U", "-m", "1", "-r", "X", "\\n", R1],
            &["-U", "-m", "2", "-r", "X", "\\n", R4],
            &["-U", "-m", "3", "-r", "X", "\\n", R4],
            &["-U", "-m", "2", "-n", "-r", "X", "\\s+", R1],
            &["-U", "-m", "1", "--stats", "\\s+", R1],
            &["-U", "-n", "-b", "foo\\d\\nbar", ADJ],
            &["-U", "--json", "foo\\d\\nbar", ADJ],
        ],
    )
}

/// After the last match of a block search, `-A` owes no separator.
fn block_after_context() -> Vec<Case> {
    batch(
        "fix-block-after",
        &[
            &["-U", "-A1", "^$", E4],
            &["-U", "-A1", "--vimgrep", "^$", E4],
            &["-U", "-A1", "-n", "^$", E4],
            &["-U", "-A1", "--json", "^$", E4],
            &["-U", "-B1", "^$", E4],
            &["-U", "-C1", "^$", E4],
        ],
    )
}

/// `-v -m` with a pattern that names `\z` has no line to skip to, and its context lines
/// after the limit are context.
fn anchored_invert_limit() -> Vec<Case> {
    let mut cases = Vec::new();
    for args in [
        &["--json", "-v", "-B1", "-m1", "b\\z", ANCHOR][..],
        &["--json", "-v", "-B1", "-A1", "-m1", "b\\z", ANCHOR],
        &["-v", "-B1", "-m1", "b\\z", ANCHOR],
        &["-v", "-A2", "-m1", "-n", "b\\z", ANCHOR],
        &["-v", "-A3", "-m1", "-n", "e\\z", ANCHOR],
        &["--stats", "-v", "-B1", "-m1", "b\\z", ANCHOR],
        &["--stats", "-v", "-A1", "-m1", "\\Atwo", ANCHOR],
        &["--json", "-v", "-B1", "-m1", "ab", ANCHOR],
    ] {
        cases.push(Case::new("fix-anchor-limit", args).no_mmap());
    }
    cases
}

pub fn cases() -> Vec<Case> {
    let mut cases = block_captures();
    cases.extend(count_matches_at_eof());
    cases.extend(zip_first_reads());
    cases.extend(limit_and_context());
    cases.extend(binary_before_context());
    cases.extend(zip_blocks());
    cases.extend(adjacent_blocks());
    cases.extend(block_after_context());
    cases.extend(anchored_invert_limit());
    cases
}
