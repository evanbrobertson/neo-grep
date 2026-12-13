//! Files of 3 MiB that `neog` searches in chunks on several threads, where the workers write
//! the matching lines themselves. The patterns are slow enough that the split probe takes the
//! file, and the cases run with the default thread count, since `-j 1` never splits.

use super::{Case, batch};

const LF: &str = "big/lf.txt";
const MIXED: &str = "big/mixed.txt";

/// Slow patterns: a case-insensitive counter and a bounded repeat behind a word.
const NEEDLE: &str = "(?i)needle_\\d+";
const WORDED: &str = "[a-z]+ needle_[0-9]{2,3}\\b";

pub fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for pattern in [NEEDLE, WORDED] {
        let plain: &[&[&str]] = &[
            &["-e", pattern, LF],
            &["-H", "-e", pattern, LF],
            &["-H", "-e", pattern, MIXED],
            &["--crlf", "-H", "-e", pattern, MIXED],
            &["-H", "--field-match-separator=", "-e", pattern, LF],
            &["-H", "--field-match-separator=::", "-e", pattern, LF],
            &["-H", "--path-separator=#", "-e", pattern, LF],
            &["-H", "-0", "-e", pattern, LF],
            &["-v", "-H", "-e", pattern, LF],
            &["-v", "-H", "-e", pattern, MIXED],
            &["--crlf", "-v", "-H", "-e", pattern, MIXED],
            &["-c", "-e", pattern, LF],
            &["-n", "-e", pattern, MIXED],
            &["-o", "-e", pattern, LF],
            &["-l", "-e", pattern, LF],
            &["--stats", "-H", "-e", pattern, LF],
        ];
        cases.extend(batch("split", plain).into_iter().map(Case::default_threads));
    }
    cases
}
