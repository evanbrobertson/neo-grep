//! Project automation: `cargo xtask <command>`.
//!
//! Standard library only, so it builds in a second and has nothing to audit.

#![deny(unsafe_code)]

mod bench;
mod bolt;
mod cases;
mod ci;
mod corpus;
mod corpus_text;
mod manifest_scan;
mod oracle;
mod pgo;
mod report;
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
  bench       wall-time neog vs rg on the 4 corpus presets, parity-checked
              --bin P (repeatable)  --preset NAME  --runs N  --scale N  --rg P  --filter S
              --criterion runs the Criterion benches instead; arguments after -- pass to cargo
  build-pgo   PGO release build to target/release/neog-pgo, then BOLT when installed
              --scale N trains on smaller corpora  --no-bolt skips the BOLT stage
              --features L builds with cargo features L (io-uring: target/release/neog-uring-pgo)
              --name F names the binary; a --features list without io-uring needs it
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
        "bench" => bench::run(&root, extra),
        "build-pgo" => pgo::run(&root, extra),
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
