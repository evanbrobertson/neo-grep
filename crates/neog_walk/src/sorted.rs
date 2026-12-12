//! The sorted walk: one thread, depth first, each directory in `--sort` order.
//!
//! Siblings are ordered by the sort key, and a directory is entered at its own place in that
//! order, as `rg` does. The walk lists a directory in full, orders the entries, and replays the
//! results, so the recursion lives on an explicit stack whose depth the walk bounds.

use std::cmp::Ordering;
use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::time::SystemTime;

use neog_common::limits::MAX_WALK_DEPTH;
use neog_common::{SearchTarget, SortDirection, SortField, WalkControl};

use crate::backend::StdBackend;
use crate::dir::{DirRun, Emit, open_and_list, run_dir};
use crate::entries::DirEntries;
use crate::roots::{Root, RootSpec, path_from_bytes, resolve_root};
use crate::shared::{DirTask, Local, Shared};

enum Event {
    File(PathBuf),
    Dir(Box<DirTask>),
}

/// Collects what a directory yields, in order, to replay after the listing is done.
#[derive(Default)]
struct EventEmit {
    events: Vec<Event>,
}

impl Emit for EventEmit {
    fn child(&mut self, task: DirTask) {
        self.events.push(Event::Dir(Box::new(task)));
    }

    fn visit(&mut self, target: SearchTarget<'_>) -> WalkControl {
        let path = target.path.map(PathBuf::from).unwrap_or_default();
        self.events.push(Event::File(path));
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
    assert!(
        sort.field != SortField::None,
        "the sorted walk is for --sort"
    );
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

/// Lists one directory and returns its events in sort order.
fn list_sorted(shared: &Shared<'_>, local: &mut Local, task: &DirTask) -> Vec<Event> {
    assert_ne!(shared.cfg.sort.field, SortField::None);
    let Some(dir) = open_and_list::<StdBackend>(shared, local, task) else {
        return Vec::new();
    };
    let order = sorted_order(shared, task, &local.entries);
    assert_eq!(order.len(), local.entries.len());
    let mut emit = EventEmit::default();
    let run = DirRun {
        task,
        dir: &dir,
        order: Some(&order),
    };
    run_dir::<StdBackend, _>(shared, local, &run, &mut emit);
    emit.events
}

struct SortedWalk<'a, W, V> {
    shared: &'a Shared<'a>,
    local: Local,
    state: W,
    visit: &'a V,
    /// Open the file for the visitor, as the parallel walk does.
    preopen: bool,
}

impl<W, V> SortedWalk<'_, W, V>
where
    V: Fn(&mut W, SearchTarget<'_>) -> WalkControl,
{
    fn visit_file(&mut self, path: &PathBuf) -> WalkControl {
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
                    self.shared.report(path, &error);
                    return WalkControl::Continue;
                }
            }
        }
        (self.visit)(&mut self.state, SearchTarget::walked(path, file))
    }

    /// Walks a directory root depth first.
    fn walk_dir(&mut self, root: &DirTask) -> WalkControl {
        assert_eq!(root.depth, 0, "a walk starts at a root");
        let first = list_sorted(self.shared, &mut self.local, root);
        let mut stack = vec![first.into_iter()];
        while let Some(frame) = stack.last_mut() {
            match frame.next() {
                None => {
                    stack.pop();
                }
                Some(Event::File(path)) => {
                    if self.visit_file(&path) == WalkControl::Quit {
                        return WalkControl::Quit;
                    }
                }
                Some(Event::Dir(task)) => {
                    assert!(
                        stack.len() <= MAX_WALK_DEPTH + 1,
                        "the depth bound limits the stack"
                    );
                    let events = list_sorted(self.shared, &mut self.local, &task);
                    stack.push(events.into_iter());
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

/// Walks every root on the calling thread in sort order.
pub(crate) fn run_sorted<W, M, V>(
    shared: &Shared<'_>,
    roots: &[RootSpec],
    make_worker: &M,
    visit: &V,
) where
    M: Fn(usize) -> W + Sync,
    V: Fn(&mut W, SearchTarget<'_>) -> WalkControl + Sync,
{
    assert_ne!(shared.cfg.sort.field, SortField::None);
    let mut walk = SortedWalk {
        shared,
        local: Local::new(),
        state: make_worker(0),
        visit,
        preopen: shared.cfg.preopen_files && !shared.cfg.files_only,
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
