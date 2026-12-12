//! The benchmark suite: one [`Case`] per command line. `bench` times them against `rg`, and
//! `build-pgo` trains on them.

use crate::corpus::{Preset, SPARSE_NEEDLE, TREE_NEEDLE};

/// How two outputs must agree for a case to count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parity {
    /// Byte for byte. Single-file searches have one possible output.
    Exact,
    /// Same lines in any order. Parallel directory walks print files in a racy order.
    SortedLines,
}

/// One benchmarked command line, run inside the preset's directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Case {
    pub name: String,
    pub preset: Preset,
    pub args: Vec<String>,
    pub parity: Parity,
}

/// The 25 `regex-stress` patterns: a label, extra flags, and the pattern.
pub const STRESS_REGEXES: [(&str, &[&str], &str); 25] = [
    ("err-code", &[], "ERR[0-9]{3}"),
    ("ticket", &[], "[A-Z]{2}-[0-9]{4}"),
    ("icase-warning", &["-i"], "warning"),
    ("word-data", &["-w"], "data"),
    ("alt-levels", &[], "error|warn|fatal"),
    ("inner-literal", &[], "fn [a-z_]+_handler"),
    (
        "ipv4",
        &[],
        "[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}",
    ),
    ("hash8", &[], "\\b[a-f0-9]{8}\\b"),
    ("http-verb", &[], "(GET|POST|PUT) /api/v[0-9]/[a-z]+"),
    ("let-mut", &[], "let mut [a-z_]+"),
    ("ctor", &[], "[A-Za-z_][A-Za-z0-9_]*::new"),
    (
        "timestamp",
        &[],
        "[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}",
    ),
    ("icase-alt", &["-i"], "timeout|refused|reset"),
    ("user-id", &[], "user_id=[0-9]+"),
    ("word-error", &["-w"], "error"),
    ("unsafe-block", &[], "unsafe\\s*\\{"),
    ("email", &[], "\\w+@\\w+\\.com"),
    ("error-type", &[], "[A-Z][a-z]+Error"),
    ("hex-addr", &[], "0x[0-9a-fA-F]{8}"),
    ("todo-comment", &[], "^\\s*//.*TODO"),
    ("long-token", &[], "[A-Za-z0-9]{40,}"),
    ("prefixed-ident", &[], "(foo|bar|baz)_[a-z]{3,6}"),
    ("icase-conn", &["-i"], "connection (lost|closed)"),
    ("http-status", &[], "status=(4|5)[0-9]{2}"),
    ("impl-generic", &[], "\\bimpl<[A-Z]>"),
];

fn strings(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|&part| String::from(part)).collect()
}

fn case(preset: Preset, name: &str, flags: &[&str], pattern: &str) -> Case {
    let mut args = strings(flags);
    let mut name = String::from(name);
    if name.is_empty() {
        name = format!("{pattern} {}", flags.join(" "));
    }
    let parity = if preset == Preset::TinyTree {
        Parity::SortedLines
    } else {
        Parity::Exact
    };
    if !pattern.is_empty() {
        args.push(String::from(pattern));
    }
    args.push(String::from(preset.data_file()));
    Case {
        name: format!("{} {}", preset.name(), name.trim()),
        preset,
        args,
        parity,
    }
}

fn tiny_tree() -> Vec<Case> {
    let tree = Preset::TinyTree;
    vec![
        case(tree, "literal", &[], TREE_NEEDLE),
        case(tree, "-l", &["-l"], TREE_NEEDLE),
        case(tree, "-c", &["-c"], TREE_NEEDLE),
        case(tree, "-uuu literal", &["-uuu"], TREE_NEEDLE),
        case(tree, "--files", &["--files"], ""),
    ]
}

fn dense_match() -> Vec<Case> {
    let dense = Preset::DenseMatch;
    let modes: [(&str, &[&str]); 7] = [
        ("plain", &[]),
        ("-n", &["-n"]),
        ("-c", &["-c"]),
        ("--count-matches", &["--count-matches"]),
        ("--json", &["--json"]),
        ("-o", &["-o"]),
        ("-v", &["-v"]),
    ];
    modes
        .iter()
        .map(|(name, flags)| case(dense, name, flags, "ERROR"))
        .collect()
}

fn huge_sparse() -> Vec<Case> {
    let sparse = Preset::HugeSparse;
    let upper = SPARSE_NEEDLE.to_uppercase();
    vec![
        case(sparse, "literal", &[], SPARSE_NEEDLE),
        case(sparse, "-i", &["-i"], &upper),
        case(sparse, "-l", &["-l"], SPARSE_NEEDLE),
        case(sparse, "-c", &["-c"], SPARSE_NEEDLE),
    ]
}

fn regex_stress() -> Vec<Case> {
    STRESS_REGEXES
        .iter()
        .map(|(name, flags, pattern)| case(Preset::RegexStress, name, flags, pattern))
        .collect()
}

/// Every case of `presets`, in preset order.
pub fn suite(presets: &[Preset]) -> Vec<Case> {
    let mut cases = Vec::new();
    for preset in presets {
        cases.extend(match preset {
            Preset::TinyTree => tiny_tree(),
            Preset::DenseMatch => dense_match(),
            Preset::HugeSparse => huge_sparse(),
            Preset::RegexStress => regex_stress(),
        });
    }
    assert!(cases.iter().all(|case| !case.args.is_empty()));
    cases
}

/// The dense-match and regex-stress cases again with `-j 1`, which searches the one file on
/// the sequential path. `build-pgo` trains on them; `bench` does not time them.
pub fn single_thread(presets: &[Preset]) -> Vec<Case> {
    let mut cases = Vec::new();
    for preset in presets {
        cases.extend(match preset {
            Preset::DenseMatch => dense_match(),
            Preset::RegexStress => regex_stress(),
            Preset::TinyTree | Preset::HugeSparse => Vec::new(),
        });
    }
    for case in &mut cases {
        case.args
            .splice(0..0, [String::from("-j"), String::from("1")]);
        case.name.push_str(" -j1");
    }
    assert!(cases.iter().all(|case| case.args[..2] == ["-j", "1"]));
    cases
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_suite_covers_every_preset_and_the_25_regexes() {
        let all = suite(&Preset::ALL);
        for preset in Preset::ALL {
            assert!(
                all.iter().any(|case| case.preset == preset),
                "{}",
                preset.name()
            );
        }
        let stress = suite(&[Preset::RegexStress]);
        assert_eq!(stress.len(), 25);
        assert_eq!(STRESS_REGEXES.len(), 25);
        assert_eq!(suite(&[Preset::DenseMatch]).len(), 7);
        let mut names: Vec<_> = all.iter().map(|case| case.name.clone()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), all.len(), "case names are unique");
    }

    #[test]
    fn a_case_puts_flags_before_the_pattern_and_the_path_last() {
        let cases = suite(&[Preset::DenseMatch]);
        let counted = cases.iter().find(|case| case.name.ends_with("-c")).unwrap();
        assert_eq!(counted.args, ["-c", "ERROR", "dense.log"]);
        assert_eq!(counted.parity, Parity::Exact);
        let files = suite(&[Preset::TinyTree]);
        let listing = files
            .iter()
            .find(|case| case.name.ends_with("--files"))
            .unwrap();
        assert_eq!(listing.args, ["--files", "."]);
        assert_eq!(listing.parity, Parity::SortedLines);
    }

    #[test]
    fn single_thread_cases_are_the_dense_and_stress_cases_with_j1() {
        let cases = single_thread(&Preset::ALL);
        assert_eq!(cases.len(), 7 + 25);
        assert!(single_thread(&[Preset::TinyTree, Preset::HugeSparse]).is_empty());
        let counted = cases.iter().find(|case| case.name.ends_with("-c -j1"));
        assert_eq!(
            counted.unwrap().args,
            ["-j", "1", "-c", "ERROR", "dense.log"]
        );
        let timed: Vec<_> = suite(&Preset::ALL)
            .into_iter()
            .map(|case| case.name)
            .collect();
        assert!(cases.iter().all(|case| !timed.contains(&case.name)));
    }
}
