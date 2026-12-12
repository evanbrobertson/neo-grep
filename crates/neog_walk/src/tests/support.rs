//! Shared helpers for the walker's integration tests: temporary trees and result capture.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::{IgnoreEnv, walk_with_env};
use neog_common::{ErrorSink, IgnoreFlags, SearchTarget, WalkConfig, WalkControl};

static NEXT_TREE: AtomicUsize = AtomicUsize::new(0);

/// A directory under the system temp dir that is removed on drop.
pub struct Tree {
    root: PathBuf,
}

impl Tree {
    pub fn new(label: &str) -> Self {
        let id = NEXT_TREE.fetch_add(1, Ordering::Relaxed);
        let name = format!("neog_walk_{label}_{}_{id}", std::process::id());
        let root = std::env::temp_dir().join(name);
        fs::remove_dir_all(&root).ok();
        fs::create_dir_all(&root).unwrap();
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Writes a file, creating its directories.
    pub fn file(&self, relative: &str, contents: &str) -> &Self {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
        self
    }

    pub fn files(&self, relatives: &[&str]) -> &Self {
        for relative in relatives {
            self.file(relative, "x\n");
        }
        self
    }

    pub fn dir(&self, relative: &str) -> &Self {
        fs::create_dir_all(self.path(relative)).unwrap();
        self
    }

    /// A symlink at `relative` pointing at `target`, which is stored as written.
    #[cfg(unix)]
    pub fn symlink(&self, target: &str, relative: &str) -> &Self {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, path).unwrap();
        self
    }

    /// Makes `relative` look like the root of a git repository.
    pub fn git(&self, relative: &str) -> &Self {
        if relative.is_empty() {
            self.dir(".git")
        } else {
            self.dir(&format!("{relative}/.git"))
        }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        restore_permissions(&self.root);
        fs::remove_dir_all(&self.root).ok();
    }
}

#[cfg(unix)]
fn restore_permissions(root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(listing) = fs::read_dir(root) else {
        if let Ok(metadata) = fs::metadata(root) {
            let mut mode = metadata.permissions();
            mode.set_mode(0o755);
            fs::set_permissions(root, mode).ok();
        }
        return;
    };
    for entry in listing.flatten() {
        let path = entry.path();
        if path.is_dir() && !path.is_symlink() {
            restore_permissions(&path);
        }
    }
}

#[cfg(not(unix))]
fn restore_permissions(_root: &Path) {}

#[derive(Clone, Default)]
pub struct Capture(Arc<Mutex<Vec<u8>>>);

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
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

/// What a walk produced.
pub struct Outcome {
    /// Visited paths, relative to the tree, in visiting order.
    pub paths: Vec<String>,
    /// Everything written to stderr.
    pub messages: String,
    pub has_error: bool,
}

impl Outcome {
    pub fn sorted(&self) -> Vec<&str> {
        let mut paths: Vec<&str> = self.paths.iter().map(String::as_str).collect();
        paths.sort_unstable();
        paths
    }
}

/// A config that walks `tree` with every ignore source that needs no global state.
pub fn config(tree: &Tree) -> WalkConfig {
    WalkConfig {
        paths: vec![tree.root().to_path_buf()],
        ignore_flags: IgnoreFlags {
            global: false,
            ..IgnoreFlags::default()
        },
        ..WalkConfig::default()
    }
}

fn relative(root: &Path, path: &Path) -> String {
    let stripped = path.strip_prefix(root).unwrap_or(path);
    stripped.to_string_lossy().into_owned()
}

/// Runs the walk with `cfg` and returns visited paths relative to `root`.
pub fn run(root: &Path, cfg: &WalkConfig) -> Outcome {
    run_with_env(root, cfg, &IgnoreEnv::default())
}

/// Like [`run`], with an environment that locates the global gitignore.
pub fn run_with_env(root: &Path, cfg: &WalkConfig, env: &IgnoreEnv) -> Outcome {
    let capture = Capture::default();
    let sink = ErrorSink::with_writer(false, Box::new(capture.clone()));
    let found = Mutex::new(Vec::new());
    let visit = |(): &mut (), target: SearchTarget<'_>| {
        let path = target.path.unwrap();
        found.lock().unwrap().push(relative(root, path));
        WalkControl::Continue
    };
    walk_with_env(cfg, &sink, env, |_| (), visit);
    Outcome {
        paths: found.into_inner().unwrap(),
        messages: capture
            .text()
            .replace(&root.display().to_string(), "<root>"),
        has_error: sink.has_error(),
    }
}

/// The sorted visited paths of a default walk of `tree`.
pub fn walk_sorted(tree: &Tree, cfg: &WalkConfig) -> Vec<String> {
    let outcome = run(tree.root(), cfg);
    assert!(
        !outcome.has_error,
        "unexpected errors: {}",
        outcome.messages
    );
    outcome.sorted().into_iter().map(str::to_owned).collect()
}
