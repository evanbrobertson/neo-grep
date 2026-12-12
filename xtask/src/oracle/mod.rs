//! `cargo xtask oracle`: the differential suite that compares `neog` with the pinned upstream
//! `rg`, byte for byte, on every fixture, flag, output mode, and error in `docs/SPEC.txt`.
//!
//! `NEOG_ORACLE_BIN=/path/to/binary` replaces the binary under test. Pointing it at `rg`
//! itself must pass every case: that run checks the harness, not `neog`.
//!
//! The `fuzz` group is random but seeded. `NEOG_ORACLE_FUZZ_SEED=<number>` picks the run and
//! `NEOG_ORACLE_FUZZ_CASES=<number>` its size, and `--filter fuzz:` runs only that group.

mod cases;
mod diff;
mod exec;
mod fixtures;
mod normalize;
mod parallel;
mod pty;
mod rng;
mod suite;

use std::path::{Path, PathBuf};

use crate::runner::{capture_command, run_command};
use cases::Case;
use fixtures::Fixture;
use suite::{Context, Outcome};

/// The environment variable that names the binary under test.
pub const BINARY_VARIABLE: &str = "NEOG_ORACLE_BIN";

/// The `rg` release every comparison runs against.
pub const PINNED_RG_VERSION: &str = "16.0.0";

/// The upstream commit of that release.
pub const PINNED_RG_COMMIT: &str = "669cb4c755db20b26c3af3d923c042ae224c7496";

/// Checks the first line of `rg --version` against the pin.
///
/// The line reads `ripgrep 16.0.0`, optionally followed by `(rev <short commit>)`. When a
/// revision is present it must be a prefix of `PINNED_RG_COMMIT`.
pub fn check_version_output(output: &str) -> Result<(), String> {
    let first_line = output.lines().next().unwrap_or("").trim();
    let expected = format!("ripgrep {PINNED_RG_VERSION}");
    let Some(rest) = first_line.strip_prefix(&expected) else {
        return Err(format!("expected `{expected}`, found `{first_line}`"));
    };
    let rest = rest.trim();
    if rest.is_empty() {
        return Ok(());
    }
    let revision = rest
        .strip_prefix("(rev ")
        .and_then(|tail| tail.strip_suffix(')'));
    match revision {
        Some(short) if !short.is_empty() && PINNED_RG_COMMIT.starts_with(short) => Ok(()),
        _ => Err(format!("`{first_line}` is not commit {PINNED_RG_COMMIT}")),
    }
}

/// Command-line options of `cargo xtask oracle`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub release: bool,
    pub list: bool,
    pub verbose: bool,
    pub filter: Option<String>,
}

/// Parses the arguments after `oracle`.
pub fn parse_options(extra: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut arguments = extra.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--release" => options.release = true,
            "--list" => options.list = true,
            "-v" | "--verbose" => options.verbose = true,
            "--filter" => {
                let value = arguments.next().ok_or("--filter needs a substring")?;
                options.filter = Some(value.clone());
            }
            other => return Err(format!("unknown oracle option `{other}`")),
        }
    }
    Ok(options)
}

fn target_directory(root: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from)
}

/// The binary under test: `NEOG_ORACLE_BIN`, or a fresh build of `neog`.
fn binary_under_test(root: &Path, options: &Options) -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os(BINARY_VARIABLE).filter(|path| !path.is_empty()) {
        let path = PathBuf::from(path);
        if !path.is_file() {
            return Err(format!(
                "{BINARY_VARIABLE}={} is not a file",
                path.display()
            ));
        }
        println!(
            "oracle: binary under test {} ({BINARY_VARIABLE})",
            path.display()
        );
        return Ok(path);
    }
    let mut args = vec!["build", "-p", "neog"];
    let profile = if options.release { "release" } else { "debug" };
    if options.release {
        args.push("--release");
    }
    run_command(root, "cargo", &args)?;
    let binary = target_directory(root).join(profile).join("neog");
    if !binary.is_file() {
        return Err(format!(
            "build succeeded but {} is missing",
            binary.display()
        ));
    }
    println!("oracle: binary under test {}", binary.display());
    Ok(binary)
}

fn check_reference() -> Result<(), String> {
    let output = capture_command(Path::new("."), "rg", &["--version"])
        .map_err(|error| format!("{error}; install ripgrep {PINNED_RG_VERSION}"))?;
    check_version_output(&output)?;
    println!("oracle: rg reports {}", output.lines().next().unwrap_or(""));
    Ok(())
}

fn selected(options: &Options) -> Vec<Case> {
    let mut all = cases::all();
    if let Some(filter) = &options.filter {
        all.retain(|case| case.name.contains(filter.as_str()));
    }
    all
}

fn report(case: &Case, outcome: &Outcome, options: &Options) {
    match outcome {
        Outcome::Pass(seen) if options.verbose => println!("ok    {} -> {seen}", case.name),
        Outcome::Pass(_) => {}
        Outcome::Skip(why) => println!("skip  {} ({why})", case.name),
        Outcome::Fail(why) => println!("FAIL  {}\n{why}\n", case.name),
    }
}

/// The `oracle` command as `cargo xtask ci` runs it: every case, default options.
pub fn run(root: &Path) -> Result<(), String> {
    run_with(root, &[])
}

/// The `oracle` command with its options.
pub fn run_with(root: &Path, extra: &[String]) -> Result<(), String> {
    println!("oracle: pinned rg {PINNED_RG_VERSION} ({PINNED_RG_COMMIT})");
    let options = parse_options(extra)?;
    let all = selected(&options);
    if options.list {
        for case in &all {
            println!("{}", case.name);
        }
        return Ok(());
    }
    if all.is_empty() {
        return Err(String::from("the filter selects no case"));
    }
    check_reference()?;
    let binary = binary_under_test(root, &options)?;
    let fixture = Fixture::build()?;
    let context = Context::new(&fixture, &binary);
    let (mut passed, mut failed, mut skipped) = (0_usize, Vec::new(), 0_usize);
    for case in &all {
        let outcome = suite::run_case(&context, case);
        report(case, &outcome, &options);
        match outcome {
            Outcome::Pass(_) => passed += 1,
            Outcome::Skip(_) => skipped += 1,
            Outcome::Fail(_) => failed.push(case.name.as_str()),
        }
    }
    println!(
        "oracle: {} cases, {passed} passed, {} failed, {skipped} skipped",
        all.len(),
        failed.len()
    );
    assert_eq!(passed + failed.len() + skipped, all.len());
    if failed.is_empty() {
        return Ok(());
    }
    println!("oracle: failed cases:");
    failed
        .iter()
        .take(100)
        .for_each(|name| println!("  {name}"));
    Err(format!(
        "{} of {} oracle cases failed",
        failed.len(),
        all.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &[&str]) -> Vec<String> {
        text.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn options_parse_and_reject_the_unknown() {
        assert_eq!(parse_options(&[]), Ok(Options::default()));
        let parsed = parse_options(&words(&["--release", "-v", "--filter", "json"])).unwrap();
        assert!(parsed.release && parsed.verbose && !parsed.list);
        assert_eq!(parsed.filter.as_deref(), Some("json"));
        assert!(parse_options(&words(&["--filter"])).is_err());
        assert!(
            parse_options(&words(&["--bogus"]))
                .unwrap_err()
                .contains("--bogus")
        );
    }

    #[test]
    fn a_filter_selects_by_substring() {
        let options = Options {
            filter: Some(String::from("nul-stdin")),
            ..Options::default()
        };
        let chosen = selected(&options);
        assert!(!chosen.is_empty());
        assert!(chosen.iter().all(|case| case.name.contains("nul-stdin")));
    }

    #[test]
    fn accepts_the_pinned_version_with_and_without_a_revision() {
        assert!(check_version_output("ripgrep 16.0.0\n\nfeatures:+pcre2\n").is_ok());
        assert!(check_version_output("ripgrep 16.0.0 (rev 669cb4c755)\n").is_ok());
        assert!(check_version_output(&format!("ripgrep 16.0.0 (rev {PINNED_RG_COMMIT})")).is_ok());
    }

    #[test]
    fn rejects_other_versions_and_other_commits() {
        for output in [
            "",
            "ripgrep 15.1.0\n",
            "ripgrep 16.0.1\n",
            "ripgrep 16.0.0 (rev deadbeef)\n",
            "ripgrep 16.0.0 (rev )\n",
            "ripgrep 16.0.0 extra\n",
            "grep (GNU grep) 3.11\n",
        ] {
            assert!(check_version_output(output).is_err(), "{output:?}");
        }
    }

    #[test]
    fn the_pin_is_a_full_commit_hash() {
        assert_eq!(PINNED_RG_COMMIT.len(), 40);
        assert!(
            PINNED_RG_COMMIT
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        );
    }
}
