//! `bench`, `build-pgo`, and `mutants`: commands whose full pipelines land in later milestones.

use std::path::Path;

use crate::runner::{capture_command, run_command};

/// The `bench` command: runs the Criterion benches. Pass extra arguments after `--`.
pub fn bench(root: &Path, extra: &[String]) -> Result<(), String> {
    let mut args = vec!["bench", "-p", "neog_bench"];
    args.extend(extra.iter().map(String::as_str));
    assert!(args.len() >= 3);
    run_command(root, "cargo", &args)
}

/// The `build-pgo` command. The two-stage pipeline is a Milestone 3 deliverable.
pub fn build_pgo(root: &Path) -> Result<(), String> {
    let tools_present = capture_command(root, "llvm-profdata", &["--version"]).is_ok();
    let bolt_present = capture_command(root, "llvm-bolt", &["--version"]).is_ok();
    println!(
        "build-pgo: llvm-profdata {}",
        if tools_present { "found" } else { "missing" }
    );
    println!(
        "build-pgo: llvm-bolt {} (optional)",
        if bolt_present { "found" } else { "missing" }
    );
    Err(String::from(
        "build-pgo is not implemented until Milestone 3. Plan: (1) build with \
         -Cprofile-generate and train on the four corpus presets, merge with llvm-profdata, \
         rebuild with -Cprofile-use; (2) optionally run llvm-bolt on the result.",
    ))
}

/// The `mutants` command: runs `cargo mutants` for the workspace or the given arguments.
pub fn mutants(root: &Path, extra: &[String]) -> Result<(), String> {
    if capture_command(root, "cargo", &["mutants", "--version"]).is_err() {
        return Err(String::from(
            "cargo-mutants is missing; install it with `cargo install cargo-mutants`",
        ));
    }
    let mut args = vec!["mutants"];
    if extra.is_empty() {
        args.push("--workspace");
    }
    args.extend(extra.iter().map(String::as_str));
    assert!(args.len() >= 2);
    run_command(root, "cargo", &args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_pgo_says_what_is_missing() {
        let message = build_pgo(Path::new(".")).unwrap_err();
        assert!(message.contains("Milestone 3"));
    }
}
