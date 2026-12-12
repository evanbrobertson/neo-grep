//! The sequential walk: one thread, depth first, each directory in `--sort` order, or in
//! listing order without `--sort`.
//!
//! Siblings are ordered by the sort key, and a directory is entered at its own place in that
//! order, as `rg` does. The walk lists a directory in full, orders the entries, and replays the
//! results, so the recursion lives on an explicit stack whose depth the walk bounds. The
//! buffers of a finished directory are reused, so a walk allocates per directory at most.

use std::cmp::Ordering;
use std::fs::File;
use std::io;
use std::path::Path;
use std::time::SystemTime;

use neog_common::limits::MAX_WALK_DEPTH;
use neog_common::{SearchTarget, SortDirection, SortField, WalkControl};

use crate::backend::DefaultBackend;
use crate::dir::{DirRun, Emit, open_and_list, run_dir};
use crate::entries::DirEntries;
use crate::roots::{Root, RootSpec, path_from_bytes, resolve_root};
use crate::shared::{DirTask, Local, Shared};

enum Event {
    /// A file, as the byte range of its path in the frame's `paths`.
    File {
        start: usize,
        end: usize,
    },
    Dir(Box<DirTask>),
}

/// One listed directory: what it yields, in order, and the paths of its files.
#[derive(Default)]
struct Frame {
    events: Vec<Event>,
    paths: Vec<u8>,
    /// The next event to replay.
    next: usize,
}

impl Frame {
    fn clear(&mut self) {
        self.events.clear();
        self.paths.clear();
        self.next = 0;
    }
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> &[u8] {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes()
}

#[cfg(unix)]
fn path_view(bytes: &[u8]) -> &Path {
    use std::os::unix::ffi::OsStrExt;
    Path::new(std::ffi::OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> &[u8] {
    path.to_str().map_or(&[], str::as_bytes)
}

#[cfg(not(unix))]
fn path_view(bytes: &[u8]) -> &Path {
    Path::new(std::str::from_utf8(bytes).unwrap_or(""))
}

/// Collects what a directory yields, in order, to replay after the listing is done.
struct EventEmit<'a> {
    frame: &'a mut Frame,
}

impl Emit for EventEmit<'_> {
    fn child(&mut self, task: DirTask) {
        self.frame.events.push(Event::Dir(Box::new(task)));
    }

    fn visit(&mut self, target: SearchTarget<'_>) -> WalkControl {
        let bytes = target.path.map_or(&[][..], path_bytes);
        let start = self.frame.paths.len();
        self.frame.paths.extend_from_slice(bytes);
        let end = self.frame.paths.len();
        self.frame.events.push(Event::File { start, end });
        WalkControl::Continue
    }
}

type TimeKey = io::Result<SystemTime>;

fn time_key(shared: &Shared<'_>, task: &DirTask, name: &[u8]) -> TimeKey {
    assert!(!name.is_empty() && !name.contains(&b'/'));
    assert!(shared.cfg.sort.field != SortField::None && shared.cfg.sort.field != SortField::Path);
    let path = task.path.join(path_from_bytes(name));
    let metadata = std::fs::metadata(path)?;
    match shared.cfg.sort.field {
        SortField::Accessed => metadata.accessed(),
        SortField::Created => metadata.created(),
        _ => metadata.modified(),
    }
}

/// `rg` orders by time with unreadable entries first, and keeps listing order among equals.
fn compare_times(left: &TimeKey, right: &TimeKey) -> Ordering {
    match (left, right) {
        (Ok(left), Ok(right)) => left.cmp(right),
        (Err(_), Err(_)) => Ordering::Equal,
        (Err(_), Ok(_)) => Ordering::Less,
        (Ok(_), Err(_)) => Ordering::Greater,
    }
}

/// The order in which to visit the listing in `entries`.
fn sorted_order(shared: &Shared<'_>, task: &DirTask, entries: &DirEntries) -> Vec<usize> {
    let sort = shared.cfg.sort;
    let count = entries.len();
    let mut order: Vec<usize> = (0..count).collect();
    let direct = |ordering: Ordering| match sort.direction {
        SortDirection::Ascending => ordering,
        SortDirection::Descending => ordering.reverse(),
    };
    match sort.field {
        SortField::None => {}
        SortField::Path => order.sort_by(|&a, &b| direct(entries.name(a).cmp(entries.name(b)))),
        _ => {
            let keys: Vec<TimeKey> = (0..count)
                .map(|index| time_key(shared, task, entries.name(index)))
                .collect();
            order.sort_by(|&a, &b| direct(compare_times(&keys[a], &keys[b])));
        }
    }
    assert_eq!(order.len(), count);
    order
}

/// Lists one directory into `frame`, in sort order.
fn list_sorted(shared: &Shared<'_>, local: &mut Local, task: &DirTask, frame: &mut Frame) {
    assert!(frame.events.is_empty() && frame.paths.is_empty() && frame.next == 0);
    let Some(dir) = open_and_list::<DefaultBackend>(shared, local, task) else {
        return;
    };
    let order = sorted_order(shared, task, &local.entries);
    assert_eq!(order.len(), local.entries.len());
    let run = DirRun {
        task,
        dir: &dir,
        order: Some(&order),
    };
    run_dir::<DefaultBackend, _>(shared, local, &run, &mut EventEmit { frame });
}

struct SortedWalk<'a, W, V> {
    shared: &'a Shared<'a>,
    local: Local,
    state: W,
    visit: &'a V,
    /// Open the file for the visitor, as the parallel walk does.
    preopen: bool,
    /// Frames of finished directories, kept for the next directory to reuse.
    spare: Vec<Frame>,
}

impl<W, V> SortedWalk<'_, W, V>
where
    V: Fn(&mut W, SearchTarget<'_>) -> WalkControl,
{
    fn visit_file(&mut self, path: &Path) -> WalkControl {
        assert!(
            !self.preopen || self.shared.cfg.preopen_files,
            "preopen follows the config"
        );
        assert!(!path.as_os_str().is_empty(), "a walked path is never empty");
        let mut file = None;
        if self.preopen {
            match File::open(path) {
                Ok(opened) => file = Some(opened),
                Err(error) => {
                    self.shared.report_unreadable_file(path, &error);
                    return WalkControl::Continue;
                }
            }
        }
        (self.visit)(&mut self.state, SearchTarget::walked(path, file))
    }

    /// A frame holding the listing of `task`.
    fn list(&mut self, task: &DirTask) -> Frame {
        let mut frame = self.spare.pop().unwrap_or_default();
        list_sorted(self.shared, &mut self.local, task, &mut frame);
        frame
    }

    /// Walks a directory root depth first.
    fn walk_dir(&mut self, root: &DirTask) -> WalkControl {
        assert_eq!(root.depth, 0, "a walk starts at a root");
        let first = self.list(root);
        let mut stack = vec![first];
        loop {
            let depth = stack.len();
            let Some(frame) = stack.last_mut() else {
                break;
            };
            let Some(event) = frame.events.get(frame.next) else {
                let mut done = stack.pop().unwrap_or_default();
                done.clear();
                self.spare.push(done);
                continue;
            };
            frame.next += 1;
            match event {
                Event::File { start, end } => {
                    let path = path_view(&frame.paths[*start..*end]);
                    if self.visit_file(path) == WalkControl::Quit {
                        return WalkControl::Quit;
                    }
                }
                Event::Dir(task) => {
                    assert!(
                        depth <= MAX_WALK_DEPTH + 1,
                        "the depth bound limits the stack"
                    );
                    let listed = self.list(task);
                    stack.push(listed);
                }
            }
        }
        WalkControl::Continue
    }

    fn walk_root(&mut self, spec: &RootSpec) -> WalkControl {
        match resolve_root(self.shared, spec) {
            Root::Dir(task) => self.walk_dir(&task),
            Root::File => (self.visit)(&mut self.state, SearchTarget::explicit(&spec.path)),
            Root::Skip => WalkControl::Continue,
        }
    }
}

/// Walks every root on the calling thread, in sort order or listing order.
pub(crate) fn run_sorted<W, M, V>(
    shared: &Shared<'_>,
    roots: &[RootSpec],
    make_worker: &M,
    visit: &V,
) where
    M: Fn(usize) -> W + Sync,
    V: Fn(&mut W, SearchTarget<'_>) -> WalkControl + Sync,
{
    let mut walk = SortedWalk {
        shared,
        local: Local::new(),
        state: make_worker(0),
        visit,
        preopen: shared.cfg.preopen_files && !shared.cfg.files_only,
        spare: Vec::new(),
    };
    for spec in roots {
        if walk.walk_root(spec) == WalkControl::Quit {
            break;
        }
        assert!(
            walk.local.warnings.is_empty(),
            "warnings are flushed per directory"
        );
    }
}
