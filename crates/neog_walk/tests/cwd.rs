//! Behaviour that depends on the working directory: the implicit `.` root, the stripped `./`
//! prefix, and command-line globs that are relative to the current directory.
//!
//! This file holds a single test because it changes the process working directory.

#![cfg(test)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use neog_common::{ErrorSink, GlobPattern, WalkConfig};
use neog_walk::{IgnoreEnv, collect_paths_sorted};

/// A temporary directory that is removed on drop.
struct Tree(PathBuf);

impl Tree {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("neog_walk_{label}_{}", std::process::id()));
        fs::remove_dir_all(&path).ok();
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn root(&self) -> &Path {
        &self.0
    }

    fn files(&self, relatives: &[&str]) {
        for relative in relatives {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x\n").unwrap();
        }
    }

    #[cfg(unix)]
    fn symlink(&self, target: &str, relative: &str) {
        std::os::unix::fs::symlink(target, self.0.join(relative)).unwrap();
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Capture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

fn walk(cfg: &WalkConfig) -> (Vec<String>, String) {
    let capture = Capture::default();
    let sink = ErrorSink::with_writer(false, Box::new(capture.clone()));
    let paths = collect_paths_sorted(cfg, &sink, &IgnoreEnv::default());
    let names = paths
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    (names, capture.text())
}

fn rg(args: &[&str]) -> Option<Vec<String>> {
    let output = Command::new("rg")
        .arg("--files")
        .arg("--no-config")
        .args(args)
        .output()
        .ok()?;
    if !String::from_utf8_lossy(&output.stdout).is_empty() || output.status.success() {
        let mut lines: Vec<String> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::to_owned)
            .collect();
        lines.sort();
        return Some(lines);
    }
    None
}

fn base() -> WalkConfig {
    let mut cfg = WalkConfig::default();
    cfg.ignore_flags.global = false;
    cfg
}

fn with_glob(pattern: &str, strip: bool) -> WalkConfig {
    let mut cfg = base();
    cfg.strip_cwd_prefix = strip;
    cfg.globs = vec![GlobPattern {
        pattern: pattern.to_owned(),
        case_insensitive: false,
    }];
    cfg
}

fn check_implicit_and_explicit_roots() {
    let mut cfg = base();
    cfg.strip_cwd_prefix = true;
    let (paths, messages) = walk(&cfg);
    assert_eq!(paths, ["a.txt", "src/deep/y.rs", "src/x.rs", "src/z.py"]);
    assert_eq!(messages, "");
    cfg.strip_cwd_prefix = false;
    let (paths, _) = walk(&cfg);
    let dotted = ["./a.txt", "./src/deep/y.rs", "./src/x.rs", "./src/z.py"];
    assert_eq!(paths, dotted);
    cfg.paths = vec![PathBuf::from("src")];
    cfg.strip_cwd_prefix = true;
    let (paths, _) = walk(&cfg);
    assert_eq!(paths, ["src/deep/y.rs", "src/x.rs", "src/z.py"]);
    cfg.paths = vec![PathBuf::from("./src")];
    let (paths, _) = walk(&cfg);
    assert_eq!(paths, ["./src/deep/y.rs", "./src/x.rs", "./src/z.py"]);
}

fn check_cwd_relative_globs() {
    let (paths, _) = walk(&with_glob("src/*.rs", true));
    assert_eq!(paths, ["src/x.rs"]);
    if let Some(expected) = rg(&["-g", "src/*.rs"]) {
        assert_eq!(paths, expected);
    }
    let (paths, _) = walk(&with_glob("src/*.rs", false));
    assert_eq!(paths, ["./src/x.rs"]);
    let (paths, _) = walk(&with_glob("/src/**/*.rs", true));
    assert_eq!(paths, ["src/deep/y.rs", "src/x.rs"]);
    if let Some(expected) = rg(&["-g", "/src/**/*.rs"]) {
        assert_eq!(paths, expected);
    }
}

#[cfg(unix)]
fn check_messages_keep_their_dot() {
    let tree = Tree::new("cwd_links");
    tree.files(&["real/a", "real/sub/b"]);
    tree.symlink("missing", "broken");
    tree.symlink("..", "real/sub/up");
    std::env::set_current_dir(tree.root()).unwrap();
    let mut cfg = base();
    cfg.strip_cwd_prefix = true;
    cfg.follow_symlinks = true;
    let (paths, messages) = walk(&cfg);
    assert_eq!(paths, ["real/a", "real/sub/b"]);
    let mut lines: Vec<&str> = messages.lines().collect();
    lines.sort_unstable();
    let expected = [
        "neog: ./broken: IO error for operation on ./broken: \
         No such file or directory (os error 2)",
        "neog: File system loop found: ./real/sub/up points to an ancestor ./real",
    ];
    assert_eq!(lines, expected);
}

#[test]
fn the_implicit_root_and_cwd_relative_rules() {
    let tree = Tree::new("cwd");
    tree.files(&["a.txt", "src/x.rs", "src/deep/y.rs", "src/z.py"]);
    let original = std::env::current_dir().unwrap();
    std::env::set_current_dir(tree.root()).unwrap();
    check_implicit_and_explicit_roots();
    check_cwd_relative_globs();
    #[cfg(unix)]
    check_messages_keep_their_dot();
    std::env::set_current_dir(original).unwrap();
}
