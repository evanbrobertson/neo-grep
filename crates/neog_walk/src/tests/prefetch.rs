//! The batched `io_uring` reads hand each visitor the right path and the file's own bytes.

use std::sync::Mutex;

use super::support::{Tree, config};
use crate::walk_parallel_prefetch;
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

fn walk(tree: &Tree) -> Vec<(String, Option<Vec<u8>>)> {
    let mut cfg = config(tree);
    cfg.paths = ROOTS.iter().map(|root| tree.path(root)).collect();
    cfg.threads = 2;
    let sink = ErrorSink::new(true);
    let seen = Mutex::new(Vec::new());
    let visit = |(): &mut (), target: SearchTarget<'_>, bytes: Option<&[u8]>| {
        let path = target.path.unwrap();
        let name = path
            .strip_prefix(tree.root())
            .unwrap()
            .display()
            .to_string();
        seen.lock().unwrap().push((name, bytes.map(<[u8]>::to_vec)));
        WalkControl::Continue
    };
    walk_parallel_prefetch(&cfg, &sink, |_| (), visit);
    assert!(!sink.has_nonfatal_error());
    let mut seen = seen.into_inner().unwrap();
    seen.sort();
    seen
}

#[test]
fn every_batched_file_has_its_own_path_and_bytes() {
    let tree = busy_tree();
    let seen = walk(&tree);
    assert_eq!(seen.len(), 2 * 142);
    let batched = seen.iter().filter(|(_, bytes)| bytes.is_some()).count();
    // A machine that refuses `io_uring` reads nothing ahead, and still visits every file. A
    // directory's last few files, and the big file, take the ordinary path.
    assert!(
        batched == 0 || batched >= 2 * 100,
        "{batched} files were batched"
    );
    for (name, bytes) in &seen {
        if let Some(bytes) = bytes {
            assert_eq!(bytes, &std::fs::read(tree.path(name)).unwrap(), "{name}");
        }
    }
}
