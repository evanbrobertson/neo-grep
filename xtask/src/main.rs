//! Project automation: `cargo xtask <command>`.
//!
//! Standard library only, so it builds in a second and has nothing to audit.

#![deny(unsafe_code)]

mod ci;
mod manifest_scan;
mod oracle;
mod runner;
mod source_scan;
mod tasks;
mod tigerstyle;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
usage: cargo xtask <command>

commands:
  ci          fmt --check, tigerstyle, test --workspace, alloc-budget, oracle
  tigerstyle  clippy -D warnings plus the unsafe, allow, line-length, and lint-inheritance rules
  oracle      differential suite: neog vs pinned rg (--release, --filter S, --list, -v)
              NEOG_ORACLE_BIN=/path replaces the binary under test
  bench       run the Criterion benches (extra arguments pass through)
  build-pgo   PGO and BOLT release build (Milestone 3)
  mutants     run cargo-mutants (extra arguments pass through)
";

fn workspace_root() -> PathBuf {
    let manifest_directory = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest_directory
        .parent()
        .map_or_else(|| manifest_directory.to_path_buf(), Path::to_path_buf)
}

fn dispatch(command: &str, extra: &[String]) -> Option<Result<(), String>> {
    let root = workspace_root();
    assert!(
        root.join("Cargo.toml").is_file(),
        "xtask lives in the workspace"
    );
    assert!(!command.is_empty());
    let result = match command {
        "ci" => ci::run(&root),
        "tigerstyle" => tigerstyle::run(&root),
        "oracle" => oracle::run_with(&root, extra),
        "bench" => tasks::bench(&root, extra),
        "build-pgo" => tasks::build_pgo(&root),
        "mutants" => tasks::mutants(&root, extra),
        _ => return None,
    };
    Some(result)
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, extra)) = arguments.split_first() else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    match dispatch(command, extra) {
        Some(Ok(())) => ExitCode::SUCCESS,
        Some(Err(message)) => {
            eprintln!("xtask {command}: {message}");
            ExitCode::FAILURE
        }
        None => {
            eprintln!("xtask: unknown command `{command}`\n");
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
