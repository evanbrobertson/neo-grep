//! Ignore matching on nested `IgnoreNode` chains: the basename-only fast path against the
//! path-rule slow path, on trees built under the target directory.

use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use neog_bench::{must, parse};
use neog_ignore::{EntryRef, IgnoreEnv, IgnoreNode, IgnoreRoot, SeenFlags};

const DEPTH: usize = 6;

/// A repository `DEPTH` directories deep, each level with its own `.gitignore`. Basename rules
/// only, or with a path rule (`/anchored.txt`, `docs/gen-*.md`) at every level.
fn build_tree(label: &str, path_rules: bool) -> PathBuf {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let root = base.join(format!("ignore_bench_{label}_{}", std::process::id()));
    fs::remove_dir_all(&root).ok();
    let mut rules = String::from("*.log\n!keep.log\nbuild/\n*.tmp\ntarget\n");
    if path_rules {
        rules.push_str("/anchored.txt\ndocs/gen-*.md\n");
    }
    let mut dir = root.clone();
    must(fs::create_dir_all(root.join(".git")), "create tree");
    for level in 0..DEPTH {
        must(fs::create_dir_all(&dir), "create level");
        must(fs::write(dir.join(".gitignore"), &rules), "write rules");
        dir.push(format!("level{level}"));
    }
    root
}

/// The node of the deepest directory, built the way the walk builds it.
fn deepest_node(root: &Path) -> Arc<IgnoreNode> {
    let parsed = parse(&["needle", "."]);
    let ignore = must(
        IgnoreRoot::new(&parsed.walk, &IgnoreEnv::default()),
        "ignore root",
    );
    let mut warnings = Vec::new();
    let mut node = ignore.base_node();
    let mut dir = root.to_path_buf();
    let mut seen = SeenFlags::GITIGNORE;
    seen.insert(SeenFlags::GIT);
    for depth in 0..DEPTH {
        let depth = u32::try_from(depth).unwrap_or(0);
        node = node.child_for_dir(&dir, depth, seen, &mut warnings);
        dir.push(format!("level{depth}"));
        seen = SeenFlags::GITIGNORE;
    }
    assert!(warnings.is_empty(), "no rule failed to parse");
    node
}

const NAMES: [(&[u8], bool); 8] = [
    (b"main.rs", false),
    (b"lib.rs", false),
    (b"debug.log", false),
    (b"keep.log", false),
    (b"scratch.tmp", false),
    (b"build", true),
    (b"src", true),
    (b"README.md", false),
];

fn matching(criterion: &mut Criterion) {
    let basename_root = build_tree("basename", false);
    let path_root = build_tree("paths", true);
    let basename = deepest_node(&basename_root);
    let paths = deepest_node(&path_root);
    assert!(!basename.has_path_rules() && paths.has_path_rules());
    let ignored = NAMES
        .iter()
        .filter(|(name, is_dir)| basename.match_basename(name, *is_dir).is_ignored());
    assert_eq!(
        ignored.count(),
        3,
        "debug.log, scratch.tmp, and build; keep.log is negated"
    );
    let mut group = criterion.benchmark_group("ignore_match_8_entries_depth_6");
    group.throughput(Throughput::Elements(NAMES.len() as u64));
    group.bench_function("basename_fast_path", |bencher| {
        bencher.iter(|| {
            let mut ignored = 0;
            for (name, is_dir) in NAMES {
                ignored += usize::from(
                    basename
                        .match_basename(black_box(name), is_dir)
                        .is_ignored(),
                );
            }
            black_box(ignored)
        });
    });
    let mut scratch = Vec::with_capacity(256);
    group.bench_function("path_rules", |bencher| {
        bencher.iter(|| {
            let mut ignored = 0;
            for (name, is_dir) in NAMES {
                let rel = [b"level0/level1/".as_slice(), name].concat();
                let entry = EntryRef {
                    name,
                    rel: &rel,
                    display: &rel,
                    is_dir,
                };
                ignored += usize::from(
                    paths
                        .match_entry(black_box(&entry), &mut scratch)
                        .is_ignored(),
                );
            }
            black_box(ignored)
        });
    });
    group.finish();
    fs::remove_dir_all(basename_root).ok();
    fs::remove_dir_all(path_root).ok();
}

criterion_group!(benches, matching);
criterion_main!(benches);
