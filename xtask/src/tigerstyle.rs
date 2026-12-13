//! `cargo xtask tigerstyle`: clippy with `-D warnings`, then the source and manifest rules.

use std::fs;
use std::path::{Path, PathBuf};

use crate::manifest_scan::{SYS_CRATE, check_crate_root, check_manifest, check_sys_lints};
use crate::runner::run_command;
use crate::source_scan::{UnsafeCounts, Violation, scan_source};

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

/// What a scan of the workspace found.
pub struct Scan {
    pub violations: Vec<Violation>,
    pub unsafe_counts: UnsafeCounts,
}

/// Runs every source and manifest rule over the workspace and counts the `unsafe` keywords
/// that were allowed.
pub fn scan_workspace_counted(root: &Path) -> Result<Scan, String> {
    let mut scan = Scan {
        violations: Vec::new(),
        unsafe_counts: UnsafeCounts::default(),
    };
    let mut files_scanned = 0_usize;
    for directory in crate_directories(root)? {
        files_scanned += scan_crate(root, &directory, &mut scan)?;
    }
    assert!(files_scanned >= 1);
    Ok(scan)
}

/// Scans one crate into `scan` and returns the number of source files it holds.
fn scan_crate(root: &Path, directory: &Path, scan: &mut Scan) -> Result<usize, String> {
    let crate_name = directory
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let manifest_path = directory.join("Cargo.toml");
    let shown = display_path(root, &manifest_path);
    let manifest = read(&manifest_path)?;
    scan.violations
        .extend(check_manifest(&shown, crate_name, &manifest));
    if crate_name == SYS_CRATE {
        let workspace_manifest = read(&root.join("Cargo.toml"))?;
        scan.violations
            .extend(check_sys_lints(&shown, &manifest, &workspace_manifest));
    }
    for root_file in ["src/lib.rs", "src/main.rs"] {
        let path = directory.join(root_file);
        if path.is_file() {
            let shown = display_path(root, &path);
            let violations = check_crate_root(&shown, crate_name, &read(&path)?);
            scan.violations.extend(violations);
        }
    }
    let mut files = Vec::new();
    rust_files_under(directory, &mut files)?;
    files.sort();
    assert!(
        !files.is_empty(),
        "every crate has at least one source file"
    );
    for file in &files {
        let source_scan = scan_source(&display_path(root, file), &read(file)?);
        scan.violations.extend(source_scan.violations);
        scan.unsafe_counts.add(source_scan.unsafe_counts);
    }
    Ok(files.len())
}

fn success_line(counts: UnsafeCounts) -> String {
    format!(
        "tigerstyle: unsafe only in {SYS_CRATE} ({} blocks, {} fns, {} impls, {} other, each \
         with a SAFETY comment), 0 allow, 0 long lines, lints inherited everywhere else",
        counts.blocks, counts.functions, counts.impls, counts.other
    )
}

/// The `tigerstyle` command.
pub fn run(root: &Path) -> Result<(), String> {
    assert!(
        root.join("Cargo.toml").is_file(),
        "the root is the workspace root"
    );
    println!("tigerstyle: scanning sources and manifests");
    let scan = scan_workspace_counted(root)?;
    for violation in &scan.violations {
        eprintln!("violation: {violation}");
    }
    if !scan.violations.is_empty() {
        return Err(format!("{} tigerstyle violation(s)", scan.violations.len()));
    }
    println!("{}", success_line(scan.unsafe_counts));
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
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_workspace(root: &Path) -> Result<Vec<Violation>, String> {
        Ok(scan_workspace_counted(root)?.violations)
    }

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
        let clean = "//! doc\n\n#![forbid(unsafe_code)]\n\nfn main() {}\n";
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
        let dirty = format!(
            "#![forbid(unsafe_code)]\n#[allow(dead_code)]\nfn f() {{ unsafe {{}} }}\n{long}"
        );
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
    fn unsafe_fails_in_every_file_of_every_crate() {
        let root = temporary_workspace("anywhere");
        let manifest = "[package]\nname = \"x\"\n\n[lints]\nworkspace = true\n";
        fs::create_dir_all(root.join("crates/neog_uring/src")).unwrap();
        fs::write(root.join("crates/neog_uring/Cargo.toml"), manifest).unwrap();
        fs::write(
            root.join("crates/neog_uring/src/lib.rs"),
            "#![forbid(unsafe_code)]\n",
        )
        .unwrap();
        let body = "#![allow(unsafe_code)]\n#![deny(unsafe_op_in_unsafe_fn)]\nunsafe fn f() {}\n";
        for file in [
            "crates/neog_uring/src/ring.rs",
            "crates/neog_uring/src/other.rs",
            "crates/neog_a/src/ring.rs",
            "xtask/src/x.rs",
        ] {
            let path = root.join(file);
            fs::write(&path, body).unwrap();
            let text: Vec<String> = scan_workspace(&root)
                .unwrap()
                .iter()
                .map(ToString::to_string)
                .collect();
            assert!(
                text.iter().any(|line| line.contains("`unsafe`")),
                "{file}: {text:?}"
            );
            assert!(
                text.iter().any(|line| line.contains("allow(...)")),
                "{file}: {text:?}"
            );
            fs::remove_file(&path).unwrap();
        }
        assert_eq!(scan_workspace(&root).unwrap(), Vec::new());
        fs::remove_dir_all(&root).unwrap();
    }

    const WORKSPACE: &str = concat!(
        "[workspace.lints.rust]\nunsafe_code = \"forbid\"\n\n",
        "[workspace.lints.clippy]\nunwrap_used = \"deny\"\n",
    );

    fn sys_workspace(name: &str, source: &str) -> PathBuf {
        let root = temporary_workspace(name);
        fs::write(root.join("Cargo.toml"), WORKSPACE).unwrap();
        fs::create_dir_all(root.join("crates/neog_sys/src")).unwrap();
        let manifest = concat!(
            "[package]\nname = \"neog_sys\"\n\n[lints.rust]\n",
            "unsafe_op_in_unsafe_fn = \"deny\"\n\n[lints.clippy]\nunwrap_used = \"deny\"\n",
            "undocumented_unsafe_blocks = \"deny\"\nmultiple_unsafe_ops_per_block = \"deny\"\n",
        );
        fs::write(root.join("crates/neog_sys/Cargo.toml"), manifest).unwrap();
        let lib = format!("#![deny(unsafe_op_in_unsafe_fn)]\n{source}");
        fs::write(root.join("crates/neog_sys/src/lib.rs"), lib).unwrap();
        root
    }

    #[test]
    fn documented_unsafe_in_the_sys_crate_passes_and_is_counted() {
        let source =
            "// SAFETY: ok\nunsafe fn f() {}\n// SAFETY: ok\nstatic X: u8 = unsafe { 0 };\n";
        let root = sys_workspace("sys_ok", source);
        let scan = scan_workspace_counted(&root).unwrap();
        assert!(scan.violations.is_empty(), "{:?}", scan.violations);
        assert_eq!(scan.unsafe_counts.blocks, 1);
        assert_eq!(scan.unsafe_counts.functions, 1);
        let line = success_line(scan.unsafe_counts);
        assert!(
            line.contains("unsafe only in neog_sys (1 blocks, 1 fns, 0 impls"),
            "{line}"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_sys_crate_is_held_to_its_rules_and_other_crates_to_the_old_ones() {
        let root = sys_workspace("sys_bad", "unsafe fn f() {}\npub unsafe fn g() {}\n");
        fs::write(
            root.join("crates/neog_a/src/lib.rs"),
            "#![forbid(unsafe_code)]\n// SAFETY: ok\nunsafe fn f() {}\n",
        )
        .unwrap();
        let text: Vec<String> = scan_workspace(&root)
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect();
        let in_sys = |needle: &str| {
            text.iter()
                .filter(|l| l.starts_with("crates/neog_sys/") && l.contains(needle))
                .count()
        };
        assert_eq!(in_sys("SAFETY"), 2, "{text:?}");
        assert_eq!(in_sys("pub unsafe"), 1, "{text:?}");
        let in_a = text
            .iter()
            .filter(|l| l.starts_with("crates/neog_a/"))
            .count();
        assert_eq!(in_a, 1, "{text:?}");
        assert_eq!(text.len(), 4, "{text:?}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_sys_manifest_that_inherits_or_drifts_or_a_stray_dependent_fails() {
        let root = sys_workspace("sys_manifest", "");
        let manifest = root.join("crates/neog_sys/Cargo.toml");
        let good = fs::read_to_string(&manifest).unwrap();
        fs::write(
            &manifest,
            good.replace("unwrap_used = \"deny\"", "unwrap_used = \"warn\""),
        )
        .unwrap();
        assert_eq!(scan_workspace(&root).unwrap().len(), 1);
        fs::write(&manifest, format!("{good}\n[lints]\nworkspace = true\n")).unwrap();
        assert_eq!(scan_workspace(&root).unwrap().len(), 1);
        fs::write(&manifest, &good).unwrap();
        assert!(scan_workspace(&root).unwrap().is_empty());
        let dependent = concat!(
            "[package]\nname = \"x\"\n[lints]\nworkspace = true\n",
            "[dependencies]\nneog_sys = { workspace = true }\n",
        );
        fs::write(root.join("crates/neog_a/Cargo.toml"), dependent).unwrap();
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
