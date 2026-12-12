//! `cargo xtask oracle`: the pinned upstream `rg` that defines correct behaviour.
//!
//! Milestone 0 proves the oracle is installed and that `neog` builds. The differential suite
//! that compares their output byte for byte arrives in Milestone 2.

use std::path::Path;

use crate::runner::{capture_command, run_command};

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

/// The `oracle` command.
pub fn run(root: &Path) -> Result<(), String> {
    println!("oracle: pinned rg {PINNED_RG_VERSION} ({PINNED_RG_COMMIT})");
    let output = capture_command(root, "rg", &["--version"])
        .map_err(|error| format!("{error}; install ripgrep {PINNED_RG_VERSION}"))?;
    assert!(!output.is_empty());
    check_version_output(&output)?;
    assert!(output.starts_with("ripgrep "));
    println!("oracle: rg reports {}", output.lines().next().unwrap_or(""));
    run_command(root, "cargo", &["build", "-p", "neog"])?;
    let binary = root.join("target").join("debug").join("neog");
    if !binary.is_file() && !binary.with_extension("exe").is_file() {
        return Err(format!(
            "build succeeded but {} is missing",
            binary.display()
        ));
    }
    println!("oracle: smoke check passed; the differential suite is a Milestone 2 deliverable");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
