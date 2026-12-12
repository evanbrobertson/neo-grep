//! `cargo xtask tigerstyle`: clippy with `-D warnings`, then the source and manifest rules.

use std::fs;
use std::path::{Path, PathBuf};

use crate::manifest_scan::{AUDITED_UNSAFE_FILE, check_crate_root, check_manifest};
use crate::runner::run_command;
use crate::source_scan::{Violation, check_audited_source, check_source};

/// Directories under the workspace root that hold crates.
const CRATE_PARENT_DIRECTORIES: [&str; 1] = ["crates"];

/// Crate directories directly under the workspace root.
const CRATE_DIRECTORIES: [&str; 1] = ["xtask"];

/// Every directory that holds a crate, sorted.
pub fn crate_directories(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut directories: Vec<PathBuf> = CRATE_DIRECTORIES
        .iter()
        .map(|name| root.join(name))
        .collect();
    for parent in CRATE_PARENT_DIRECTORIES {
        let listing =
            fs::read_dir(root.join(parent)).map_err(|error| format!("{parent}: {error}"))?;
        for entry in listing {
            let path = entry.map_err(|error| error.to_string())?.path();
            if path.join("Cargo.toml").is_file() {
                directories.push(path);
            }
        }
    }
    directories.sort();
    assert!(!directories.is_empty());
    Ok(directories)
}

fn rust_files_under(directory: &Path, found: &mut Vec<PathBuf>) -> Result<(), String> {
    let listing =
        fs::read_dir(directory).map_err(|error| format!("{}: {error}", directory.display()))?;
    for entry in listing {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name != "target") {
                rust_files_under(&path, found)?;
            }
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
    Ok(())
}

fn display_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

/// Runs every source and manifest rule over the workspace and returns the violations.
pub fn scan_workspace(root: &Path) -> Result<Vec<Violation>, String> {
    let mut violations = Vec::new();
    let mut files_scanned = 0_usize;
    for directory in crate_directories(root)? {
        let crate_name = directory
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let manifest_path = directory.join("Cargo.toml");
        let manifest = read(&manifest_path)?;
        violations.extend(check_manifest(
            &display_path(root, &manifest_path),
            crate_name,
            &manifest,
        ));
        for root_file in ["src/lib.rs", "src/main.rs"] {
            let path = directory.join(root_file);
            if path.is_file() {
                violations.extend(check_crate_root(&display_path(root, &path), &read(&path)?));
            }
        }
        let mut files = Vec::new();
        rust_files_under(&directory, &mut files)?;
        files.sort();
        assert!(
            !files.is_empty(),
            "every crate has at least one source file"
        );
        files_scanned += files.len();
        for file in files {
            let shown = display_path(root, &file);
            let source = read(&file)?;
            violations.extend(if shown == AUDITED_UNSAFE_FILE {
                check_audited_source(&shown, &source)
            } else {
                check_source(&shown, &source)
            });
        }
    }
    assert!(files_scanned >= 1);
    Ok(violations)
}

/// The `tigerstyle` command.
pub fn run(root: &Path) -> Result<(), String> {
    assert!(
        root.join("Cargo.toml").is_file(),
        "the root is the workspace root"
    );
    println!("tigerstyle: scanning sources and manifests");
    let violations = scan_workspace(root)?;
    for violation in &violations {
        eprintln!("violation: {violation}");
    }
    if !violations.is_empty() {
        return Err(format!("{} tigerstyle violation(s)", violations.len()));
    }
    println!("tigerstyle: 0 unsafe outside {AUDITED_UNSAFE_FILE}, 0 allow, 0 long lines,");
    println!("tigerstyle: lints inherited everywhere");
    println!("tigerstyle: running clippy with -D warnings");
    run_command(
        root,
        "cargo",
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
    )?;
    // The `io-uring` build compiles the batched-read code and its `unsafe`, which the default
    // build leaves out, so it needs its own lint run.
    if cfg!(target_os = "linux") {
        println!("tigerstyle: running clippy with -D warnings and io-uring");
        run_command(root, "cargo", &CLIPPY_IO_URING)?;
    }
    Ok(())
}

const CLIPPY_IO_URING: [&str; 8] = [
    "clippy",
    "--workspace",
    "--all-targets",
    "--features",
    "neog/io-uring,neog_walk/io-uring",
    "--",
    "-D",
    "warnings",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_workspace(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("neog_xtask_{name}_{}", std::process::id()));
        fs::remove_dir_all(&root).ok();
        for directory in ["crates/neog_a/src", "xtask/src"] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        let manifest = "[package]\nname = \"x\"\n\n[lints]\nworkspace = true\n";
        for directory in ["crates/neog_a", "xtask"] {
            fs::write(root.join(directory).join("Cargo.toml"), manifest).unwrap();
        }
        let clean = "//! doc\n\n#![deny(unsafe_code)]\n\nfn main() {}\n";
        fs::write(root.join("crates/neog_a/src/lib.rs"), clean).unwrap();
        fs::write(root.join("xtask/src/main.rs"), clean).unwrap();
        root
    }

    #[test]
    fn a_clean_workspace_has_no_violations() {
        let root = temporary_workspace("clean");
        assert_eq!(scan_workspace(&root).unwrap(), Vec::new());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn each_kind_of_violation_is_found_in_a_file() {
        let root = temporary_workspace("dirty");
        let long = format!("// {}\n", "x".repeat(120));
        let dirty =
            format!("#![deny(unsafe_code)]\n#[allow(dead_code)]\nfn f() {{ unsafe {{}} }}\n{long}");
        fs::write(root.join("crates/neog_a/src/lib.rs"), dirty).unwrap();
        fs::write(
            root.join("xtask/Cargo.toml"),
            "[package]\nname = \"xtask\"\n",
        )
        .unwrap();
        let violations = scan_workspace(&root).unwrap();
        let text: Vec<String> = violations.iter().map(ToString::to_string).collect();
        assert_eq!(violations.len(), 4, "{text:?}");
        assert!(text.iter().any(|line| line.contains("allow(...)")));
        assert!(text.iter().any(|line| line.contains("`unsafe`")));
        assert!(text.iter().any(|line| line.contains("columns")));
        assert!(text.iter().any(|line| line.contains("xtask/Cargo.toml")));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_the_audited_file_may_hold_unsafe() {
        let root = temporary_workspace("audited");
        let body = "#![allow(unsafe_code)]\n#![deny(unsafe_op_in_unsafe_fn)]\nunsafe fn f() {}\n";
        fs::create_dir_all(root.join("crates/neog_uring/src")).unwrap();
        let manifest = "[package]\nname = \"x\"\n\n[lints]\nworkspace = true\n";
        fs::write(root.join("crates/neog_uring/Cargo.toml"), manifest).unwrap();
        fs::write(
            root.join("crates/neog_uring/src/lib.rs"),
            "#![deny(unsafe_code)]\nmod ring;\n",
        )
        .unwrap();
        fs::write(root.join("crates/neog_uring/src/ring.rs"), body).unwrap();
        assert_eq!(scan_workspace(&root).unwrap(), Vec::new());
        fs::write(root.join("crates/neog_uring/src/other.rs"), body).unwrap();
        assert_eq!(scan_workspace(&root).unwrap().len(), 2);
        fs::remove_file(root.join("crates/neog_uring/src/other.rs")).unwrap();
        fs::write(
            root.join("crates/neog_uring/src/ring.rs"),
            "unsafe fn f() {}\n",
        )
        .unwrap();
        assert_eq!(scan_workspace(&root).unwrap().len(), 1);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_target_directory_is_skipped() {
        let root = temporary_workspace("target");
        fs::create_dir_all(root.join("crates/neog_a/target")).unwrap();
        fs::write(
            root.join("crates/neog_a/target/gen.rs"),
            "unsafe fn f() {}\n",
        )
        .unwrap();
        assert_eq!(scan_workspace(&root).unwrap(), Vec::new());
        fs::remove_dir_all(&root).unwrap();
    }
}
