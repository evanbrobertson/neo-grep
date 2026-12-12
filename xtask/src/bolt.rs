//! Optional BOLT stage of `build-pgo`: instrument the PGO binary, train it on the suite,
//! then reorder its blocks and functions with the collected profile.
//!
//! BOLT is not required. A machine without `llvm-bolt` and `merge-fdata` keeps the PGO binary,
//! and a failure in any BOLT step is reported and leaves that binary untouched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::corpus::Corpus;
use crate::pgo::train;
use crate::runner::capture_command;

/// Name prefix of the instrumentation profiles; the process id follows.
const FDATA_PREFIX: &str = "bolt.fdata";

/// True when both BOLT tools are on `PATH`.
pub fn available(root: &Path) -> bool {
    ["llvm-bolt", "merge-fdata"]
        .iter()
        .all(|tool| capture_command(root, tool, &["--version"]).is_ok())
}

/// Arguments that turn `input` into an instrumented binary at `output`.
fn instrument_args(input: &Path, output: &Path, fdata: &Path) -> Vec<String> {
    let text = |path: &Path| path.display().to_string();
    vec![
        text(input),
        String::from("-instrument"),
        String::from("-o"),
        text(output),
        format!("--instrumentation-file={}", text(fdata)),
        String::from("--instrumentation-file-append-pid"),
    ]
}

/// Arguments that reorder `input` into `output` with the merged profile.
fn optimize_args(input: &Path, output: &Path, profile: &Path) -> Vec<String> {
    let text = |path: &Path| path.display().to_string();
    vec![
        text(input),
        String::from("-o"),
        text(output),
        format!("-data={}", text(profile)),
        String::from("-reorder-blocks=ext-tsp"),
        String::from("-reorder-functions=hfsort"),
        String::from("-split-functions"),
        String::from("-split-all-cold"),
        String::from("-split-eh"),
        String::from("-dyno-stats"),
    ]
}

fn run_tool(root: &Path, tool: &str, args: &[String]) -> Result<(), String> {
    println!("+ {tool} {}", args.join(" "));
    let status = Command::new(tool)
        .args(args)
        .current_dir(root)
        .status()
        .map_err(|error| format!("cannot run {tool}: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{tool} failed with {status}"))
    }
}

/// The per-process profiles the instrumented binary wrote into `dir`.
fn collect_profiles(dir: &Path) -> Result<Vec<String>, String> {
    let listing = fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let mut found = Vec::new();
    for entry in listing {
        let path = entry.map_err(|error| error.to_string())?.path();
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        if name.is_some_and(|name| name.starts_with(FDATA_PREFIX)) {
            found.push(path.display().to_string());
        }
    }
    found.sort();
    Ok(found)
}

fn try_optimize(root: &Path, pgo_binary: &Path, corpora: &[Corpus]) -> Result<PathBuf, String> {
    let dir = root.join("target/pgo-bolt");
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    for stale in collect_profiles(&dir)? {
        fs::remove_file(&stale).map_err(|error| format!("{stale}: {error}"))?;
    }
    let instrumented = dir.join("neog-instrumented");
    let args = instrument_args(pgo_binary, &instrumented, &dir.join(FDATA_PREFIX));
    run_tool(root, "llvm-bolt", &args)?;
    train(&instrumented, corpora, &[])?;
    let profiles = collect_profiles(&dir)?;
    if profiles.is_empty() {
        return Err(String::from("the instrumented binary wrote no profiles"));
    }
    let merged = dir.join("merged.fdata");
    let mut merge_args = profiles;
    merge_args.extend([String::from("-o"), merged.display().to_string()]);
    run_tool(root, "merge-fdata", &merge_args)?;
    let output = root.join("target/release/neog-bolt");
    run_tool(
        root,
        "llvm-bolt",
        &optimize_args(pgo_binary, &output, &merged),
    )?;
    assert!(output.is_file(), "llvm-bolt writes its output");
    Ok(output)
}

/// Runs the BOLT pipeline on the PGO binary and writes `target/release/neog-bolt`.
pub fn optimize(root: &Path, pgo_binary: &Path, corpora: &[Corpus]) {
    match try_optimize(root, pgo_binary, corpora) {
        Ok(output) => println!("bolt: wrote {}", output.display()),
        Err(error) => println!("bolt: skipped, keeping the PGO binary: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instrumentation_writes_one_profile_per_process() {
        let args = instrument_args(Path::new("in"), Path::new("out"), Path::new("d/bolt.fdata"));
        assert_eq!(args[0], "in");
        assert!(args.contains(&String::from("-instrument")));
        assert!(args.contains(&String::from("--instrumentation-file=d/bolt.fdata")));
        assert!(args.contains(&String::from("--instrumentation-file-append-pid")));
    }

    #[test]
    fn optimization_reads_the_merged_profile_and_reorders() {
        let args = optimize_args(Path::new("in"), Path::new("out"), Path::new("m.fdata"));
        assert!(args.contains(&String::from("-data=m.fdata")));
        assert!(args.contains(&String::from("-reorder-blocks=ext-tsp")));
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "-o" && pair[1] == "out")
        );
    }

    #[test]
    fn collect_profiles_keeps_only_bolt_profiles() {
        let dir = std::env::temp_dir().join(format!("xtask_bolt_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("bolt.fdata.123"), "x").unwrap();
        fs::write(dir.join("other"), "x").unwrap();
        let found = collect_profiles(&dir).unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].ends_with("bolt.fdata.123"));
        fs::remove_file(dir.join("bolt.fdata.123")).unwrap();
        fs::remove_file(dir.join("other")).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}
