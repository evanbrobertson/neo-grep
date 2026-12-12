//! `mutants`: runs cargo-mutants for the workspace or the given arguments.

use std::path::Path;

use crate::runner::{capture_command, run_command};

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
