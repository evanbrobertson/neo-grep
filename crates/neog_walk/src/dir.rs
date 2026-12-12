//! Listing one directory and deciding what each entry becomes.
//!
//! An entry is ignored, a file to visit, or a directory to queue. The listing is read in full
//! first, so the `getdents64` buffer is free again before any file is visited.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use neog_common::limits::MAX_WALK_DEPTH;
use neog_common::{PathScratch, SearchTarget, WalkControl};
use neog_ignore::{EntryRef, IgnoreNode};

use crate::backend::{Backend, EntryStat};
use crate::entries::{DirEntries, FileKind};
use crate::shared::{Ancestor, DirTask, Local, Shared};

/// Where a directory's results go.
pub(crate) trait Emit {
    /// A subdirectory to list later.
    fn child(&mut self, task: DirTask);

    /// A file or explicit path to hand to the searcher.
    fn visit(&mut self, target: SearchTarget<'_>) -> WalkControl;
}

/// A directory symlink that points back at one of its own ancestors, already reported.
struct LoopFound;

/// What an entry turned out to be.
#[derive(Clone, Copy)]
struct Resolved {
    kind: FileKind,
    size: u64,
    dev: u64,
    ino: u64,
    /// The entry was a symlink or of unknown kind before `stat` resolved it.
    via_symlink: bool,
}

/// Opens and lists a directory into the worker's buffers. Reports a failure and returns `None`.
pub(crate) fn open_and_list<B: Backend>(
    shared: &Shared<'_>,
    local: &mut Local,
    task: &DirTask,
) -> Option<B::Dir> {
    if task.depth >= shared.max_depth {
        return None;
    }
    assert!(usize::try_from(task.depth).is_ok_and(|depth| depth <= MAX_WALK_DEPTH + 1));
    local.scratch.set_root(&task.path);
    assert_eq!(
        local.scratch.as_path(),
        task.path.as_path(),
        "the scratch holds the directory"
    );
    let open_path = if task.path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        task.path.as_path()
    };
    let report = |error: &io::Error| shared.report(task.diagnostic_path(&task.path), error);
    let mut dir = match B::open_dir(open_path) {
        Ok(dir) => dir,
        Err(error) => {
            report(&error);
            return None;
        }
    };
    local.entries.clear();
    local.getdents.clear();
    assert!(local.entries.is_empty() && local.getdents.is_empty());
    match B::read_entries(&mut dir, &mut local.getdents, &mut local.entries) {
        Ok(()) => Some(dir),
        Err(error) => {
            report(&error);
            None
        }
    }
}

/// A listed directory, ready to be walked.
pub(crate) struct DirRun<'a, D> {
    pub(crate) task: &'a DirTask,
    pub(crate) dir: &'a D,
    /// Entry indexes in the order to visit them, or `None` for listing order.
    pub(crate) order: Option<&'a [usize]>,
}

/// Walks the listing in `local.entries` and sends each entry on.
pub(crate) fn run_dir<B: Backend, E: Emit>(
    shared: &Shared<'_>,
    local: &mut Local,
    run: &DirRun<'_, B::Dir>,
    emit: &mut E,
) -> WalkControl {
    let DirRun { task, dir, order } = *run;
    assert!(
        task.depth < shared.max_depth,
        "a directory past --max-depth is never listed"
    );
    assert!(order.is_none_or(|order| order.len() == local.entries.len()));
    let Local {
        scratch,
        entries,
        rel,
        warnings,
        ..
    } = local;
    let node = task
        .node
        .child_for_dir(scratch.as_path(), task.depth, entries.seen(), warnings);
    for warning in warnings.drain(..) {
        shared.sink.report(&warning);
    }
    let count = entries.len();
    let saved = scratch.as_bytes().len();
    let mut cx = DirCx::<B, E> {
        shared,
        task,
        node,
        dir,
        scratch,
        entries,
        rel,
        emit,
        use_noatime: true,
        pushed: false,
    };
    for step in 0..count {
        let index = order.map_or(step, |order| order[step]);
        if cx.entry(index) == WalkControl::Quit {
            return WalkControl::Quit;
        }
        assert_eq!(
            cx.scratch.as_bytes().len(),
            saved,
            "each entry restores the path"
        );
    }
    WalkControl::Continue
}

struct DirCx<'a, B: Backend, E: Emit> {
    shared: &'a Shared<'a>,
    task: &'a DirTask,
    node: Arc<IgnoreNode>,
    dir: &'a B::Dir,
    scratch: &'a mut PathScratch,
    entries: &'a DirEntries,
    rel: &'a mut Vec<u8>,
    emit: &'a mut E,
    /// Cleared when a file in this directory refuses `O_NOATIME`.
    use_noatime: bool,
    /// The scratch path currently ends with the entry's name.
    pushed: bool,
}

impl<B: Backend, E: Emit> DirCx<'_, B, E> {
    fn needs_stat(&self, kind: FileKind) -> bool {
        let cfg = self.shared.cfg;
        match kind {
            FileKind::Unknown => true,
            FileKind::Symlink => cfg.follow_symlinks,
            FileKind::File => cfg.max_filesize.is_some(),
            FileKind::Dir => cfg.one_file_system || cfg.follow_symlinks,
            FileKind::Other => false,
        }
    }

    /// Puts the entry's name on the scratch path. The path is built on first use: rules that
    /// look at the name only, and a backend that works from the descriptor, never ask for it.
    fn push_name(&mut self, index: usize) {
        assert!(index < self.entries.len());
        if !self.pushed {
            self.scratch.push_component(self.entries.name(index));
            self.pushed = true;
        }
    }

    fn report_entry(&mut self, index: usize, error: &io::Error) {
        self.push_name(index);
        assert!(self.pushed && !self.scratch.as_bytes().is_empty());
        let path = self.task.diagnostic_path(self.scratch.as_path());
        self.shared.report(path, error);
    }

    /// A file that cannot be opened is named as `rg` names it when its own search fails: with
    /// no `./` in front, even under the implicit root.
    fn report_unreadable_file(&mut self, index: usize, error: &io::Error) {
        self.push_name(index);
        assert!(self.pushed && !self.scratch.as_bytes().is_empty());
        self.shared
            .report_unreadable_file(self.scratch.as_path(), error);
    }

    /// Stats the entry when `d_type` is not enough. `None` means skip it.
    fn resolve(&mut self, index: usize, kind: FileKind) -> Option<Resolved> {
        assert!(index < self.entries.len());
        match kind {
            FileKind::Other => return None,
            FileKind::Symlink if !self.shared.cfg.follow_symlinks => return None,
            _ => {}
        }
        assert!(
            kind != FileKind::Other,
            "entries of other kinds are skipped"
        );
        if !self.needs_stat(kind) {
            return Some(Resolved {
                kind,
                size: 0,
                dev: 0,
                ino: 0,
                via_symlink: false,
            });
        }
        let follow = self.shared.cfg.follow_symlinks && kind != FileKind::File;
        let name = self.entries.name_cstr(index);
        let stat = B::stat(self.dir, name, self.scratch.as_path(), follow);
        match stat {
            Ok(EntryStat {
                kind: FileKind::Symlink | FileKind::Other | FileKind::Unknown,
                ..
            }) => None,
            Ok(stat) => Some(Resolved {
                kind: stat.kind,
                size: stat.size,
                dev: stat.dev,
                ino: stat.ino,
                via_symlink: kind == FileKind::Symlink || kind == FileKind::Unknown,
            }),
            Err(error) => {
                self.stat_failed(index, &error);
                None
            }
        }
    }

    /// A broken symlink under `-L`, or a file that vanished. An ignored entry stays silent.
    fn stat_failed(&mut self, index: usize, error: &io::Error) {
        if !self.is_ignored(index, false) {
            self.report_entry(index, error);
        }
    }

    fn is_ignored(&mut self, index: usize, is_dir: bool) -> bool {
        assert!(index < self.entries.len());
        let name = self.entries.name(index);
        if let Some(outcome) = self.node.match_unruled(name) {
            return outcome.is_ignored();
        }
        if !self.node.has_path_rules() {
            return self.node.match_basename(name, is_dir).is_ignored();
        }
        self.push_name(index);
        let path = self.scratch.as_bytes();
        assert!(
            path.len() >= self.task.root.root_len,
            "every path starts with its root"
        );
        let below = path.get(self.task.root.root_len..).unwrap_or(&[]);
        let rel = below.strip_prefix(b"/").unwrap_or(below);
        let entry = EntryRef {
            name,
            rel,
            display: path,
            is_dir,
        };
        self.node.match_entry(&entry, self.rel).is_ignored()
    }

    fn entry(&mut self, index: usize) -> WalkControl {
        assert!(index < self.entries.len());
        let saved = self.scratch.as_bytes().len();
        self.pushed = false;
        if B::NEEDS_PATH {
            self.push_name(index);
        }
        let control = self.classify(index);
        self.scratch.pop_to(saved);
        assert_eq!(self.scratch.as_bytes().len(), saved);
        control
    }

    fn classify(&mut self, index: usize) -> WalkControl {
        assert!(index < self.entries.len());
        let Some(resolved) = self.resolve(index, self.entries.kind(index)) else {
            return WalkControl::Continue;
        };
        assert!(matches!(resolved.kind, FileKind::File | FileKind::Dir));
        if self.is_ignored(index, resolved.kind == FileKind::Dir) {
            return WalkControl::Continue;
        }
        match resolved.kind {
            FileKind::File => self.visit_file(index, &resolved),
            FileKind::Dir => {
                self.queue_dir(index, &resolved);
                WalkControl::Continue
            }
            _ => WalkControl::Continue,
        }
    }

    fn visit_file(&mut self, index: usize, resolved: &Resolved) -> WalkControl {
        assert_eq!(resolved.kind, FileKind::File);
        if self
            .shared
            .cfg
            .max_filesize
            .is_some_and(|max| resolved.size > max)
        {
            return WalkControl::Continue;
        }
        let mut file = None;
        if self.shared.preopen {
            let name = self.entries.name_cstr(index);
            let opened = B::open_file(
                self.dir,
                name,
                self.scratch.as_path(),
                &mut self.use_noatime,
            );
            match opened {
                Ok(opened) => file = Some(opened),
                Err(error) => {
                    self.report_unreadable_file(index, &error);
                    return WalkControl::Continue;
                }
            }
        }
        self.push_name(index);
        assert!(
            !self.scratch.as_bytes().is_empty(),
            "a visited path is never empty"
        );
        self.emit
            .visit(SearchTarget::walked(self.scratch.as_path(), file))
    }

    fn queue_dir(&mut self, index: usize, resolved: &Resolved) {
        assert_eq!(resolved.kind, FileKind::Dir);
        let depth = self.task.depth + 1;
        assert!(depth > self.task.depth, "depth counts up");
        let crosses = self.shared.cfg.one_file_system && resolved.dev != self.task.root.dev;
        if depth >= self.shared.max_depth || crosses {
            return;
        }
        if usize::try_from(depth).is_ok_and(|deep| deep > MAX_WALK_DEPTH) {
            self.report_entry(index, &io::Error::other("directory tree is too deep"));
            return;
        }
        self.push_name(index);
        let display = self.task.diagnostic_path(self.scratch.as_path());
        let Ok(ancestors) = self.ancestors_for(resolved, display) else {
            return;
        };
        self.emit.child(DirTask {
            path: PathBuf::from(self.scratch.as_path()),
            depth,
            node: Arc::clone(&self.node),
            root: Arc::clone(&self.task.root),
            ancestors,
        });
    }

    /// The ancestor chain for a child directory, or `None` after reporting a loop. The chain
    /// itself is `None` unless the walk follows symlinks.
    fn ancestors_for(
        &mut self,
        resolved: &Resolved,
        display: PathBuf,
    ) -> Result<Option<Arc<Ancestor>>, LoopFound> {
        if !self.shared.cfg.follow_symlinks {
            assert!(self.task.ancestors.is_none(), "chains exist only under -L");
            return Ok(None);
        }
        assert!(!display.as_os_str().is_empty());
        let chain = &self.task.ancestors;
        if resolved.via_symlink {
            let found = Ancestor::find_loop(chain.as_ref(), resolved.dev, resolved.ino);
            if let Some(found) = found {
                let message = format!(
                    "File system loop found: {} points to an ancestor {}",
                    display.display(),
                    found.display.display()
                );
                self.shared.report_text(message);
                return Err(LoopFound);
            }
        }
        Ok(Some(Arc::new(Ancestor {
            parent: chain.clone(),
            dev: resolved.dev,
            ino: resolved.ino,
            display,
        })))
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;
    use std::fs::{File, ReadDir};

    use neog_common::{ErrorSink, WalkConfig};
    use neog_ignore::{IgnoreEnv, IgnoreRoot};

    use super::*;
    use crate::backend::StdBackend;
    use crate::shared::RootInfo;

    /// A filesystem that never fills in `d_type`, like XFS without `ftype`: every entry is
    /// `Unknown` until the walk stats it.
    struct UnknownKinds;

    impl Backend for UnknownKinds {
        type Dir = ReadDir;

        const NEEDS_PATH: bool = true;

        fn open_dir(path: &Path) -> io::Result<ReadDir> {
            StdBackend::open_dir(path)
        }

        fn read_entries(
            dir: &mut ReadDir,
            _buffer: &mut Vec<u8>,
            entries: &mut DirEntries,
        ) -> io::Result<()> {
            for item in dir {
                entries.push(item?.file_name().as_encoded_bytes(), FileKind::Unknown);
            }
            Ok(())
        }

        fn stat(dir: &ReadDir, name: &CStr, path: &Path, follow: bool) -> io::Result<EntryStat> {
            StdBackend::stat(dir, name, path, follow)
        }

        fn open_file(
            dir: &ReadDir,
            name: &CStr,
            path: &Path,
            noatime: &mut bool,
        ) -> io::Result<File> {
            StdBackend::open_file(dir, name, path, noatime)
        }
    }

    #[derive(Default)]
    struct Collect {
        files: Vec<PathBuf>,
        dirs: Vec<PathBuf>,
    }

    impl Emit for Collect {
        fn child(&mut self, task: DirTask) {
            self.dirs.push(task.path);
        }

        fn visit(&mut self, target: SearchTarget<'_>) -> WalkControl {
            self.files.push(target.path.unwrap().to_path_buf());
            WalkControl::Continue
        }
    }

    fn list_with_unknown_kinds(follow: bool, depth: u32) -> (Collect, bool) {
        let name = format!("neog_unknown_{}_{follow}_{depth}", std::process::id());
        let root = std::env::temp_dir().join(name);
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(root.join("dir")).unwrap();
        std::fs::write(root.join("file"), "x").unwrap();
        std::os::unix::fs::symlink("file", root.join("link")).unwrap();
        std::os::unix::fs::symlink("dir", root.join("dirlink")).unwrap();
        let cfg = WalkConfig {
            follow_symlinks: follow,
            ..WalkConfig::default()
        };
        let sink = ErrorSink::new(true);
        let ignore = IgnoreRoot::new(&cfg, &IgnoreEnv::default()).unwrap();
        let node = ignore.base_node();
        let shared = Shared::new(&cfg, &sink, ignore);
        let info = Arc::new(RootInfo {
            root_len: root.as_os_str().len(),
            dev: 0,
            hides_dot: false,
        });
        let task = DirTask {
            path: root.clone(),
            depth,
            node,
            root: info,
            ancestors: None,
        };
        let mut local = Local::new();
        let dir = open_and_list::<UnknownKinds>(&shared, &mut local, &task).unwrap();
        let run = DirRun {
            task: &task,
            dir: &dir,
            order: None,
        };
        let mut collect = Collect::default();
        run_dir::<UnknownKinds, _>(&shared, &mut local, &run, &mut collect);
        std::fs::remove_dir_all(&root).ok();
        (collect, sink.has_error())
    }

    fn names(paths: &[PathBuf]) -> Vec<String> {
        let mut names: Vec<String> = paths
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn unknown_entry_kinds_are_resolved_with_stat() {
        let (plain, failed) = list_with_unknown_kinds(false, 0);
        assert!(!failed);
        assert_eq!(names(&plain.files), ["file"]);
        assert_eq!(names(&plain.dirs), ["dir"]);
    }

    #[test]
    fn unknown_symlinks_are_followed_only_under_follow() {
        let (followed, failed) = list_with_unknown_kinds(true, 0);
        assert!(!failed);
        assert_eq!(names(&followed.files), ["file", "link"]);
        assert_eq!(names(&followed.dirs), ["dir", "dirlink"]);
    }

    #[test]
    fn directories_below_the_depth_bound_are_refused_with_an_error() {
        let bound = u32::try_from(MAX_WALK_DEPTH).unwrap();
        let (at_bound, failed) = list_with_unknown_kinds(false, bound - 1);
        assert!(!failed);
        assert_eq!(names(&at_bound.dirs), ["dir"]);
        let (past, failed) = list_with_unknown_kinds(false, bound);
        assert!(failed, "a directory deeper than MAX_WALK_DEPTH is reported");
        assert!(past.dirs.is_empty());
        assert_eq!(
            names(&past.files),
            ["file"],
            "the files of a deep directory are still visited"
        );
    }
}
