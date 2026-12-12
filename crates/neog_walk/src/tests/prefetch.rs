//! The batched `io_uring` reads hand each visitor the right path and the file's own bytes.

use std::collections::BTreeMap;
use std::io::Read;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::Mutex;

use rustix::fs::inotify;

use super::support::{Tree, config};
use crate::{Prefetched, Readahead, walk_parallel_prefetch};
use neog_common::{ErrorSink, SearchTarget, WalkControl};

const ROOTS: [&str; 2] = ["a", "b"];

/// Two roots, so that no worker is idle and the walk does not fan files out to others. Each
/// root has more files than one batch holds, mixed with directories.
fn busy_tree() -> Tree {
    let tree = Tree::new("prefetch");
    for root in ROOTS {
        for index in 0..70 {
            tree.file(
                &format!("{root}/f{index:03}.md"),
                &format!("root {index}\n"),
            );
            tree.file(
                &format!("{root}/d{}/g{index:03}.md", index % 2),
                &format!("n {index}\n"),
            );
        }
        tree.git(root);
        // A rule on paths makes the walk put the entry's name on the path before it queues it.
        tree.file(
            &format!("{root}/.gitignore"),
            "*.tmp\n/nothing_*.txt\nd1/generated-*.md\n",
        );
        tree.file(&format!("{root}/d1/generated-1.md"), "hidden\n");
        tree.file(&format!("{root}/skipped.tmp"), "hidden\n");
        tree.file(&format!("{root}/empty"), "");
        tree.file(&format!("{root}/big"), &"b".repeat(300_000));
    }
    tree
}

/// How a visitor got a file's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Via {
    /// The walk read the whole file.
    Whole,
    /// The walk read the first bytes and left the open file for the rest.
    Head,
    /// The walk read nothing, and the visitor opened the file, as `neog` does.
    Opened,
}

/// Walks `tree` and reads every visited file the way `neog` does: the bytes the walk read, then
/// the rest of an open file, or the whole file from its path. Returns each file's path under the
/// tree, how its bytes came, and the bytes.
fn walk(tree: &Tree, readahead: Readahead) -> Vec<(String, Via, Vec<u8>)> {
    let mut cfg = config(tree);
    cfg.paths = ROOTS.iter().map(|root| tree.path(root)).collect();
    cfg.threads = 2;
    let sink = ErrorSink::new(true);
    let seen = Mutex::new(Vec::new());
    let visit = |(): &mut (), mut target: SearchTarget<'_>, read: Option<Prefetched<'_>>| {
        let path = target.path.unwrap();
        let name = path
            .strip_prefix(tree.root())
            .unwrap()
            .display()
            .to_string();
        let (via, bytes) = match read {
            Some(Prefetched::Whole(bytes)) => (Via::Whole, bytes.to_vec()),
            Some(Prefetched::Head(head, mut file)) => {
                let mut bytes = head.to_vec();
                file.read_to_end(&mut bytes).unwrap();
                (Via::Head, bytes)
            }
            None => {
                let mut bytes = Vec::new();
                let mut file = match target.preopened_file.take() {
                    Some(file) => file,
                    None => std::fs::File::open(path).unwrap(),
                };
                file.read_to_end(&mut bytes).unwrap();
                (Via::Opened, bytes)
            }
        };
        seen.lock().unwrap().push((name, via, bytes));
        WalkControl::Continue
    };
    walk_parallel_prefetch(&cfg, &sink, readahead, |_| (), visit);
    assert!(!sink.has_nonfatal_error());
    let mut seen = seen.into_inner().unwrap();
    seen.sort();
    seen
}

#[test]
fn every_batched_file_has_its_own_path_and_bytes() {
    let tree = busy_tree();
    let seen = walk(&tree, Readahead::Always);
    assert_eq!(seen.len(), 2 * 142);
    let batched = seen
        .iter()
        .filter(|(_, via, _)| *via != Via::Opened)
        .count();
    // A machine that refuses `io_uring` reads nothing ahead, and still visits every file. A
    // directory's last few files take the ordinary path.
    assert!(
        batched == 0 || batched >= 2 * 100,
        "{batched} files were batched"
    );
    for (name, _, bytes) in &seen {
        assert_eq!(bytes, &std::fs::read(tree.path(name)).unwrap(), "{name}");
    }
}

/// Counts the opens that `inotify` reports for each file name in the directories it watches.
struct OpenCounter {
    inotify: OwnedFd,
}

impl OpenCounter {
    fn watching(directories: &[PathBuf]) -> Self {
        let inotify =
            inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC).unwrap();
        for directory in directories {
            inotify::add_watch(&inotify, directory, inotify::WatchFlags::OPEN).unwrap();
        }
        Self { inotify }
    }

    fn counts(&self) -> BTreeMap<String, usize> {
        let mut buffer = [MaybeUninit::<u8>::uninit(); 4096];
        let mut reader = inotify::Reader::new(&self.inotify, &mut buffer);
        let mut counts = BTreeMap::new();
        while let Ok(event) = reader.next() {
            let Some(name) = event.file_name() else {
                continue;
            };
            *counts
                .entry(name.to_string_lossy().into_owned())
                .or_insert(0) += 1;
        }
        counts
    }
}

#[test]
fn a_file_over_the_buffer_is_opened_once_and_read_in_full() {
    let tree = busy_tree();
    let mut directories = Vec::new();
    for root in ROOTS {
        directories.push(tree.path(root));
        directories.extend((0..2).map(|index| tree.path(&format!("{root}/d{index}"))));
    }
    let opens = OpenCounter::watching(&directories);
    let seen = walk(&tree, Readahead::Always);
    let opened = opens.counts();
    // Both roots hold a `big` file and the same names: each name is opened once per root.
    for (name, via, bytes) in &seen {
        let leaf = name.rsplit('/').next().unwrap();
        assert_eq!(opened[leaf], 2, "{name}");
        assert_eq!(bytes, &std::fs::read(tree.path(name)).unwrap(), "{name}");
        if leaf == "big" && *via != Via::Opened {
            assert_eq!(
                *via,
                Via::Head,
                "a file over the buffer is read in two parts"
            );
        }
    }
    let heads = seen.iter().filter(|(_, via, _)| *via == Via::Head).count();
    assert!(
        heads == 0 || heads == 2,
        "the two big files hand out their open file, not {heads}"
    );
}

#[test]
fn a_walk_that_times_the_ring_still_visits_every_file_with_its_bytes() {
    let tree = busy_tree();
    let seen = walk(&tree, Readahead::Auto);
    assert_eq!(seen.len(), 2 * 142);
    for (name, _, bytes) in &seen {
        assert_eq!(bytes, &std::fs::read(tree.path(name)).unwrap(), "{name}");
    }
}
