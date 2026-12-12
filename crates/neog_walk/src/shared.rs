//! State shared by every walker thread, and the buffers each thread owns.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use neog_common::limits::{GETDENTS_BUFFER_BYTES, PATH_SCRATCH_CAPACITY};
use neog_common::{Diagnostic, ErrorSink, PathScratch, Severity, WalkConfig};
use neog_ignore::{IgnoreNode, IgnoreRoot};

use crate::entries::DirEntries;

/// Read-only state for one walk.
pub(crate) struct Shared<'a> {
    pub(crate) cfg: &'a WalkConfig,
    pub(crate) sink: &'a ErrorSink,
    pub(crate) ignore: IgnoreRoot,
    /// `--max-depth`, or `u32::MAX`.
    pub(crate) max_depth: u32,
    /// Open files while walking. The sequential walk opens them itself, in order.
    pub(crate) preopen: bool,
    /// One thread walks, in listing or `--sort` order. `rg` words its walk errors differently
    /// then, because it uses a different walker.
    pub(crate) sequential: bool,
}

impl<'a> Shared<'a> {
    pub(crate) fn new(cfg: &'a WalkConfig, sink: &'a ErrorSink, ignore: IgnoreRoot) -> Self {
        let max_depth = cfg
            .max_depth
            .map_or(u32::MAX, |depth| u32::try_from(depth).unwrap_or(u32::MAX));
        assert!(max_depth > 0 || cfg.max_depth == Some(0));
        let sequential = cfg.effective_threads() == 1;
        Self {
            cfg,
            sink,
            ignore,
            max_depth,
            preopen: cfg.preopen_files && !cfg.files_only && !sequential,
            sequential,
        }
    }

    /// Reports a path the walk could not stat or list. The sequential walk names the operation
    /// that failed, as `rg` does.
    pub(crate) fn report(&self, path: impl Into<PathBuf>, error: &io::Error) {
        let path = path.into();
        let message = if self.sequential {
            format!("IO error for operation on {}: {error}", path.display())
        } else {
            error.to_string()
        };
        self.sink
            .report(&Diagnostic::with_path(Severity::NonFatal, path, message));
    }

    /// Reports a file that could not be opened. `rg` words that error the same way in every
    /// walk, since its searcher opens the file.
    pub(crate) fn report_unreadable_file(&self, path: impl Into<PathBuf>, error: &io::Error) {
        self.sink.report(&Diagnostic::with_path(
            Severity::NonFatal,
            path,
            error.to_string(),
        ));
    }

    pub(crate) fn report_text(&self, message: String) {
        assert!(!message.is_empty(), "a diagnostic says what went wrong");
        self.sink
            .report(&Diagnostic::new(Severity::NonFatal, message));
    }
}

/// What a walk root tells every task below it.
#[derive(Debug)]
pub(crate) struct RootInfo {
    /// Length of the root as printed, to cut the root off a path.
    pub(crate) root_len: usize,
    /// Device of the root, for `--one-file-system`.
    pub(crate) dev: u64,
    /// The root is the implicit `.` and prints without `./`, so messages must add it back.
    pub(crate) hides_dot: bool,
}

/// A directory above an entry on the path from the root, for symlink loop detection.
#[derive(Debug)]
pub(crate) struct Ancestor {
    pub(crate) parent: Option<Arc<Ancestor>>,
    pub(crate) dev: u64,
    pub(crate) ino: u64,
    /// The directory as a message names it.
    pub(crate) display: PathBuf,
}

impl Ancestor {
    /// The nearest ancestor that is the directory `(dev, ino)`.
    pub(crate) fn find_loop(chain: Option<&Arc<Self>>, dev: u64, ino: u64) -> Option<&Self> {
        if ino == 0 {
            // Inode 0 means the system gave no identity, so no loop can be seen.
            return None;
        }
        let mut cursor = chain;
        while let Some(ancestor) = cursor {
            assert!(ancestor.ino != 0 || ancestor.dev == 0);
            if ancestor.dev == dev && ancestor.ino == ino {
                return Some(ancestor);
            }
            cursor = ancestor.parent.as_ref();
        }
        None
    }
}

/// A directory to list.
pub(crate) struct DirTask {
    /// The directory as printed. Empty for the implicit `.` root.
    pub(crate) path: PathBuf,
    /// Components below the walk root. The root is 0.
    pub(crate) depth: u32,
    /// The ignore chain of the parent directory.
    pub(crate) node: Arc<IgnoreNode>,
    pub(crate) root: Arc<RootInfo>,
    /// Present only under `-L`.
    pub(crate) ancestors: Option<Arc<Ancestor>>,
}

impl DirTask {
    /// `path` as a message names it.
    pub(crate) fn diagnostic_path(&self, path: &Path) -> PathBuf {
        diagnostic_path(&self.root, path)
    }
}

/// `path` as a message names it: the implicit root prints without `./`, a message adds it back.
pub(crate) fn diagnostic_path(root: &RootInfo, path: &Path) -> PathBuf {
    if root.hides_dot {
        Path::new(".").join(path)
    } else {
        path.to_path_buf()
    }
}

/// Buffers that one thread reuses for every directory.
pub(crate) struct Local {
    pub(crate) scratch: PathScratch,
    pub(crate) getdents: Vec<u8>,
    pub(crate) entries: DirEntries,
    pub(crate) rel: Vec<u8>,
    pub(crate) warnings: Vec<Diagnostic>,
}

impl Local {
    pub(crate) fn new() -> Self {
        let local = Self {
            scratch: PathScratch::new(),
            getdents: Vec::with_capacity(GETDENTS_BUFFER_BYTES),
            entries: DirEntries::new(),
            rel: Vec::with_capacity(PATH_SCRATCH_CAPACITY),
            warnings: Vec::new(),
        };
        assert!(local.getdents.capacity() >= GETDENTS_BUFFER_BYTES);
        assert!(local.scratch.capacity_bytes() >= PATH_SCRATCH_CAPACITY);
        local
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_add_the_hidden_dot_back() {
        let hidden = RootInfo {
            root_len: 0,
            dev: 0,
            hides_dot: true,
        };
        assert_eq!(
            diagnostic_path(&hidden, Path::new("a/b")),
            Path::new("./a/b")
        );
        assert_eq!(diagnostic_path(&hidden, Path::new("")), Path::new("./"));
        let shown = RootInfo {
            hides_dot: false,
            ..hidden
        };
        assert_eq!(diagnostic_path(&shown, Path::new("x/y")), Path::new("x/y"));
    }

    #[test]
    fn loop_search_finds_the_nearest_match() {
        let outer = Arc::new(Ancestor {
            parent: None,
            dev: 1,
            ino: 10,
            display: PathBuf::from("outer"),
        });
        let inner = Some(Arc::new(Ancestor {
            parent: Some(outer),
            dev: 1,
            ino: 20,
            display: PathBuf::from("inner"),
        }));
        assert_eq!(
            Ancestor::find_loop(inner.as_ref(), 1, 10).unwrap().display,
            Path::new("outer")
        );
        assert_eq!(
            Ancestor::find_loop(inner.as_ref(), 1, 20).unwrap().display,
            Path::new("inner")
        );
        assert!(Ancestor::find_loop(inner.as_ref(), 2, 10).is_none());
        assert!(Ancestor::find_loop(None, 1, 10).is_none());
    }
}
