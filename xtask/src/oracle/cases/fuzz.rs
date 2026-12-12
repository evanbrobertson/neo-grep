//! A seeded random differential group: small files, a random pattern, and a random mix of
//! output, context, `-m`, `-v`, `-U`, and binary flags, run through `neog` and `rg` alike.
//!
//! `NEOG_ORACLE_FUZZ_SEED` picks the run and `NEOG_ORACLE_FUZZ_CASES` its size. The case
//! name holds every argument, so a failure reruns by hand, and the seed reruns them all.
//! Every case reads with `--no-mmap`, the reader `SPEC` 1.3 pins.
//!
//! Some mixes are left out because the difference is somewhere else: a `-U` match that is
//! only a line terminator printed by `-o`, `--column`, or `--vimgrep`; a `--crlf` line that
//! ends in a bare `\r`; replacements across lines and in JSON; `-q` with `--json`; and the
//! mixes in which `rg` itself panics or searches lines it already matched.

use std::collections::HashSet;

use super::Case;
use crate::oracle::fixtures::content::{FUZZ_FILES, fuzz_file};
use crate::oracle::rng::Rng;

/// The seed of a run that names none.
const DEFAULT_SEED: u64 = 0x5EED_0001;

/// How many cases a run makes by default.
const DEFAULT_CASES: usize = 160;

/// Patterns that match within one line.
const LINE_PATTERNS: [&str; 14] = [
    "a", "b", ".", "foo", "^", "$", "", "\\s+", "^$", "a|b", "x*", "(a)(b)?", "o+", "\\w+",
];

/// Patterns that can match a line terminator, for `-U`.
const BLOCK_PATTERNS: [&str; 5] = ["a\\n", "b\\s*\\n", "\\n\\n", "o\\n.", "(a|b)\\n"];

/// Output and mode flags. A choice is empty, one flag, or a flag and its value.
const MODE_FLAGS: [&[&str]; 16] = [
    &[],
    &[],
    &["-n"],
    &["-c"],
    &["-o"],
    &["-v"],
    &["--count-matches"],
    &["--json"],
    &["--stats"],
    &["-b"],
    &["--column"],
    &["-r", "X"],
    &["-r", "[$1]"],
    &["-a"],
    &["--binary"],
    &["--passthru"],
];

const CONTEXT_FLAGS: [&[&str]; 7] = [
    &[],
    &[],
    &["-A", "1"],
    &["-B", "1"],
    &["-C", "1"],
    &["-A", "2"],
    &["-B", "2"],
];

const LIMIT_FLAGS: [&[&str]; 4] = [&[], &[], &["-m", "1"], &["-m", "2"]];

fn seed_from_environment() -> u64 {
    std::env::var("NEOG_ORACLE_FUZZ_SEED")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(DEFAULT_SEED)
}

fn count_from_environment() -> usize {
    std::env::var("NEOG_ORACLE_FUZZ_CASES")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(DEFAULT_CASES)
}

/// True for a mix whose output differs for a reason outside the search loops.
fn is_left_out(flags: &[&str], block: bool, binary_file: bool) -> bool {
    let has = |flag: &str| flags.contains(&flag);
    let printer_edge = block && (has("-o") || has("--column") || has("-v") && has("-m"));
    let replaces_blocks = has("-r") && (block || has("--json"));
    // `rg` panics ("start <= end") on some of these, and its before-context after the limit
    // depends on where its read buffers end.
    let rg_quirk = has("-v") && has("-m") && (has("-C") || has("-B") && has("-r") || has("-o"));
    let binary_passthru = has("--passthru") && (block || has("--binary"));
    // The summary printers count a line they found at least once, but only the loops that
    // a plain `-c` or `--count-matches` selects know the printer, so the others undercount.
    let counts = has("--count-matches") && (has("-m") || has("-v") || has("--stats") || block);
    let counted_stats = has("-c") && has("--stats");
    // A NUL file with context, `-m`, `-U`, or a byte count differs in how far `rg` has read
    // and in the `--` its printer owes before a context line it then refuses.
    let binary_limits = binary_file
        && (block
            || ["-A", "-B", "-C", "-m", "--stats", "--json"]
                .iter()
                .any(|flag| has(flag)));
    printer_edge
        || replaces_blocks
        || rg_quirk
        || binary_passthru
        || counts
        || counted_stats
        || binary_limits
}

fn one_case(rng: &mut Rng) -> Option<Case> {
    let block = rng.chance(20);
    let pattern = if block {
        *rng.pick(&BLOCK_PATTERNS)
    } else {
        *rng.pick(&LINE_PATTERNS)
    };
    let mut flags: Vec<&str> = Vec::new();
    if block {
        flags.push("-U");
    }
    for _ in 0..rng.pick(&[0, 1, 1, 2]).to_owned() {
        flags.extend(rng.pick(&MODE_FLAGS).iter());
    }
    flags.extend(rng.pick(&CONTEXT_FLAGS).iter());
    flags.extend(rng.pick(&LIMIT_FLAGS).iter());
    let index = rng.below(FUZZ_FILES);
    if is_left_out(&flags, block, fuzz_file(index).contains(&0)) {
        return None;
    }
    let path = format!("fuzz/f{index:02}.txt");
    let mut args = flags;
    args.extend([pattern, &path]);
    Some(Case::new("fuzz", &args).no_mmap())
}

/// The cases of one run, all different.
pub fn cases() -> Vec<Case> {
    let mut rng = Rng::new(seed_from_environment());
    let wanted = count_from_environment();
    let mut seen = HashSet::new();
    let mut cases = Vec::with_capacity(wanted);
    let mut tries = 0_usize;
    while cases.len() < wanted && tries < wanted * 20 {
        tries += 1;
        if let Some(case) = one_case(&mut rng) {
            if seen.insert(case.name.clone()) {
                cases.push(case);
            }
        }
    }
    assert!(
        cases.len() == wanted || wanted == 0,
        "the generator makes cases"
    );
    cases
}
