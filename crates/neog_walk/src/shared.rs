//! State shared by every walker thread, and the buffers each thread owns.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use neog_common::limits::{GETDENTS_BUFFER_BYTES, PATH_SCRATCH_CAPACITY};
use neog_common::{Diagnostic, ErrorSink, PathScratch, Severity, WalkConfig};
use neog_ignore::{IgnoreNode, IgnoreRoot};

use crate::entries::DirEntries;

/// Diagnostics a walk holds back so its caller can report them at the right moment, in step
/// with the files it visits. The walk's own flags stay out of the caller's sink until then.
#[derive(Default)]
pub struct Held {
    items: Mutex<Vec<Diagnostic>>,
    nonfatal: AtomicBool,
    fatal: AtomicBool,
}

impl Held {
    pub fn new() -> Self {
        Self::default()
    }

    /// The diagnostics held since the last call, in the order the walk raised them.
    pub fn take(&self) -> Vec<Diagnostic> {
        std::mem::take(&mut *self.items.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn push(&self, diagnostic: &Diagnostic) {
        match diagnostic.severity {
            Severity::Fatal => self.fatal.store(true, Ordering::Relaxed),
            Severity::NonFatal => self.nonfatal.store(true, Ordering::Relaxed),
            Severity::Warning => {}
        }
        let mut items = self.items.lock().unwrap_or_else(PoisonError::into_inner);
        items.push(diagnostic.clone());
    }
}

/// Where a walk reports: straight to a sink, or into a [`Held`] list.
#[derive(Clone, Copy)]
pub(crate) struct Reports<'a> {
    sink: &'a ErrorSink,
    held: Option<&'a Held>,
}

impl<'a> From<&'a ErrorSink> for Reports<'a> {
    fn from(sink: &'a ErrorSink) -> Self {
        Self { sink, held: None }
    }
}

impl<'a> Reports<'a> {
    pub(crate) fn held(sink: &'a ErrorSink, held: &'a Held) -> Self {
        Self {
            sink,
            held: Some(held),
        }
    }

    pub(crate) fn report(&self, diagnostic: &Diagnostic) {
        match self.held {
            Some(held) => held.push(diagnostic),
            None => self.sink.report(diagnostic),
        }
    }

    pub(crate) fn has_nonfatal_error(&self) -> bool {
        let held = self
            .held
            .is_some_and(|held| held.nonfatal.load(Ordering::Relaxed));
        held || self.sink.has_nonfatal_error()
    }

    pub(crate) fn has_fatal_error(&self) -> bool {
        let held = self
            .held
            .is_some_and(|held| held.fatal.load(Ordering::Relaxed));
        held || self.sink.has_fatal_error()
    }
}

/// Read-only state for one walk.
pub(crate) struct Shared<'a> {
    pub(crate) cfg: &'a WalkConfig,
    pub(crate) sink: Reports<'a>,
    pub(crate) ignore: IgnoreRoot,
    /// `--max-depth`, or `u32::MAX`.
    pub(crate) max_depth: u32,
    /// Open files while walking. The sequential walk opens them itself, in order.
    pub(crate) preopen: bool,
    /// One thread walks, in listing or `--sort` order. `rg` words its walk errors differently
    /// then, because it uses a different walker.
    pub(crate) sequential: bool,
    /// Workers read small files in batches through `io_uring` and hand the bytes to the visitor.
    #[cfg(all(target_os = "linux", feature = "io-uring"))]
    pub(crate) prefetch: bool,
    /// Whether the workers' rings pay, settled by the first worker that tries one.
    #[cfg(all(target_os = "linux", feature = "io-uring"))]
    pub(crate) verdict: crate::prefetch::Verdict,
}

impl<'a> Shared<'a> {
    pub(crate) fn new(cfg: &'a WalkConfig, sink: Reports<'a>, ignore: IgnoreRoot) -> Self {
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
            #[cfg(all(target_os = "linux", feature = "io-uring"))]
            prefetch: false,
            #[cfg(all(target_os = "linux", feature = "io-uring"))]
            verdict: crate::prefetch::Verdict::new(crate::prefetch::Readahead::Auto),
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

/// A directory that has handed some of its files to other workers: what they need to treat
/// those files as the directory's own.
pub(crate) struct BatchDir {
    pub(crate) task: DirTask,
    /// The ignore chain of the directory itself, which the listing already built.
    pub(crate) node: Arc<IgnoreNode>,
}

/// Files of one directory for another worker to visit. The names are NUL terminated, back to
/// back, and every one of them is a regular file by the listing.
pub(crate) struct FileBatch {
    pub(crate) dir: Arc<BatchDir>,
    pub(crate) names: Vec<u8>,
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
    /// Present when the walk reads small files through `io_uring`.
    #[cfg(all(target_os = "linux", feature = "io-uring"))]
    pub(crate) prefetch: Option<crate::prefetch::Prefetcher>,
}

impl Local {
    pub(crate) fn new() -> Self {
        let local = Self {
            scratch: PathScratch::new(),
            getdents: Vec::with_capacity(GETDENTS_BUFFER_BYTES),
            entries: DirEntries::new(),
            rel: Vec::with_capacity(PATH_SCRATCH_CAPACITY),
            warnings: Vec::new(),
            #[cfg(all(target_os = "linux", feature = "io-uring"))]
            prefetch: None,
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
