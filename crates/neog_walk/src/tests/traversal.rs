//! Traversal behaviour of the walk: depth, sizes, links, path lists, ordering, early stop,
//! descriptors, and error reports.

use std::fs::File;
use std::io::Read;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::support::{Capture, Tree, config, run, walk_sorted};
use crate::{IgnoreEnv, collect_paths_sorted, walk_with_env};
use neog_common::{
    ErrorSink, InFileDelimiter, InFileSpec, SearchTarget, SortConfig, SortDirection, SortField,
    WalkConfig, WalkControl,
};

fn sort(field: SortField, direction: SortDirection) -> SortConfig {
    SortConfig { field, direction }
}

#[test]
fn max_depth_limits_how_deep_the_walk_goes() {
    let tree = Tree::new("depth");
    tree.files(&["a", "d1/b", "d1/d2/c", "d1/d2/d3/d"]);
    let mut cfg = config(&tree);
    cfg.max_depth = Some(1);
    assert_eq!(walk_sorted(&tree, &cfg), ["a"]);
    cfg.max_depth = Some(2);
    assert_eq!(walk_sorted(&tree, &cfg), ["a", "d1/b"]);
    cfg.max_depth = Some(0);
    assert!(walk_sorted(&tree, &cfg).is_empty());
    cfg.max_depth = Some(1);
    cfg.paths = vec![tree.path("d1")];
    assert_eq!(walk_sorted(&tree, &cfg), ["d1/b"]);
}

#[test]
fn explicit_files_ignore_max_depth_and_every_filter() {
    let tree = Tree::new("explicit");
    tree.git("");
    tree.files(&["ignored.log", ".hidden", "big"]);
    tree.file(".gitignore", "*.log\n");
    tree.file("big", &"x".repeat(5_000));
    let mut cfg = config(&tree);
    cfg.paths = vec![
        tree.path("ignored.log"),
        tree.path(".hidden"),
        tree.path("big"),
    ];
    cfg.max_depth = Some(0);
    cfg.max_filesize = Some(10);
    cfg.hidden = false;
    assert_eq!(walk_sorted(&tree, &cfg), [".hidden", "big", "ignored.log"]);
}

#[test]
fn an_explicit_directory_is_filtered_inside_but_not_itself() {
    let tree = Tree::new("explicit_dir");
    tree.git("");
    tree.files(&[".cache/keep", ".cache/skip.log", "other"]);
    tree.file(".gitignore", "*.log\n");
    let mut cfg = config(&tree);
    cfg.paths = vec![tree.path(".cache")];
    assert_eq!(walk_sorted(&tree, &cfg), [".cache/keep"]);
}

#[test]
fn max_filesize_skips_large_files_only() {
    let tree = Tree::new("filesize");
    tree.file("small", "tiny");
    tree.file("exact", &"x".repeat(100));
    tree.file("big", &"x".repeat(101));
    let mut cfg = config(&tree);
    cfg.max_filesize = Some(100);
    assert_eq!(walk_sorted(&tree, &cfg), ["exact", "small"]);
    cfg.max_filesize = Some(0);
    assert!(walk_sorted(&tree, &cfg).is_empty());
}

#[cfg(unix)]
#[test]
fn symlinks_are_not_followed_by_default() {
    let tree = Tree::new("nofollow");
    tree.files(&["real/a"]);
    tree.symlink("real", "dirlink");
    tree.symlink("real/a", "filelink");
    tree.symlink("missing", "broken");
    let cfg = config(&tree);
    let outcome = run(tree.root(), &cfg);
    assert_eq!(outcome.sorted(), ["real/a"]);
    assert!(!outcome.has_error, "{}", outcome.messages);
}

#[cfg(unix)]
#[test]
fn follow_walks_through_links_and_reports_loops_and_broken_links() {
    let tree = Tree::new("follow");
    tree.files(&["real/a", "real/sub/b"]);
    tree.symlink("real", "dirlink");
    tree.symlink("real/a", "filelink");
    tree.symlink("missing", "broken");
    tree.symlink("..", "real/sub/up");
    let mut cfg = config(&tree);
    cfg.follow_symlinks = true;
    let outcome = run(tree.root(), &cfg);
    assert_eq!(
        outcome.sorted(),
        [
            "dirlink/a",
            "dirlink/sub/b",
            "filelink",
            "real/a",
            "real/sub/b"
        ]
    );
    assert!(outcome.has_error);
    let mut lines: Vec<&str> = outcome.messages.lines().collect();
    lines.sort_unstable();
    let expected = [
        "neog: <root>/broken: IO error for operation on <root>/broken: \
         No such file or directory (os error 2)",
        "neog: File system loop found: <root>/dirlink/sub/up points to an ancestor <root>/dirlink",
        "neog: File system loop found: <root>/real/sub/up points to an ancestor <root>/real",
    ];
    assert_eq!(lines, expected);
}

#[cfg(unix)]
#[test]
fn a_loop_names_the_nearest_ancestor_it_points_to() {
    let tree = Tree::new("near_loop");
    tree.files(&["a/b/file"]);
    tree.symlink("../..", "a/b/up2");
    tree.symlink(".", "a/self");
    let mut cfg = config(&tree);
    cfg.follow_symlinks = true;
    let outcome = run(tree.root(), &cfg);
    assert_eq!(outcome.sorted(), ["a/b/file"]);
    let mut lines: Vec<&str> = outcome.messages.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "neog: File system loop found: <root>/a/b/up2 points to an ancestor <root>",
            "neog: File system loop found: <root>/a/self points to an ancestor <root>/a",
        ]
    );
}

#[cfg(unix)]
#[test]
fn an_ignored_broken_symlink_is_silent_under_follow() {
    let tree = Tree::new("ignored_broken");
    tree.files(&["a"]);
    tree.symlink("missing", "broken");
    tree.file(".ignore", "broken\n");
    let mut cfg = config(&tree);
    cfg.follow_symlinks = true;
    let outcome = run(tree.root(), &cfg);
    assert_eq!(outcome.sorted(), ["a"]);
    assert!(!outcome.has_error, "{}", outcome.messages);
    assert_eq!(outcome.messages, "");
}

#[cfg(unix)]
#[test]
fn a_symlink_to_a_directory_matches_directory_only_rules_under_follow() {
    let tree = Tree::new("dir_rules_follow");
    tree.git("");
    tree.files(&["real/a", "keep"]);
    tree.symlink("real", "link");
    tree.file(".gitignore", "link/\n");
    let mut cfg = config(&tree);
    cfg.follow_symlinks = true;
    assert_eq!(walk_sorted(&tree, &cfg), ["keep", "real/a"]);
    cfg.follow_symlinks = false;
    assert_eq!(walk_sorted(&tree, &cfg), ["keep", "real/a"]);
}

#[cfg(unix)]
#[test]
fn an_explicit_symlink_root_is_followed() {
    let tree = Tree::new("link_root");
    tree.files(&["real/a"]);
    tree.symlink("real", "link");
    tree.symlink("real/a", "flink");
    let mut cfg = config(&tree);
    cfg.paths = vec![tree.path("link"), tree.path("flink")];
    assert_eq!(walk_sorted(&tree, &cfg), ["flink", "link/a"]);
}

#[test]
fn missing_explicit_paths_are_reported_and_the_rest_still_walk() {
    let tree = Tree::new("missing_root");
    tree.files(&["a"]);
    let mut cfg = config(&tree);
    cfg.paths = vec![tree.path("nope"), tree.path("a")];
    let outcome = run(tree.root(), &cfg);
    assert_eq!(outcome.paths, ["a"]);
    assert_eq!(
        outcome.messages,
        "neog: <root>/nope: IO error for operation on <root>/nope: \
         No such file or directory (os error 2)\n"
    );
    assert!(outcome.has_error);
}

#[test]
fn in_lists_add_paths_before_the_positional_ones() {
    let tree = Tree::new("in_list");
    tree.files(&["a", "b", "dir/c", "dir/d"]);
    let list = format!(
        "{}\n{}\r\n{}\n\n",
        tree.path("b").display(),
        tree.path("dir").display(),
        tree.path("missing").display()
    );
    tree.file("list.txt", &list);
    let mut cfg = config(&tree);
    cfg.paths = vec![tree.path("a")];
    cfg.in_files = vec![InFileSpec {
        path: tree.path("list.txt"),
        delimiter: InFileDelimiter::Newline,
    }];
    let outcome = run(tree.root(), &cfg);
    assert_eq!(
        outcome.paths[0], "b",
        "the list comes before the positional path"
    );
    assert_eq!(outcome.paths.last().map(String::as_str), Some("a"));
    assert_eq!(outcome.sorted(), ["a", "b", "dir/c", "dir/d"]);
    assert_eq!(
        outcome.messages,
        "neog: <root>/missing: IO error for operation on <root>/missing: No such file or directory \
         (os error 2)\n\
         neog: : IO error for operation on : No such file or directory (os error 2)\n"
    );
}

#[test]
fn in0_lists_split_on_nul_and_keep_newlines_in_names() {
    let tree = Tree::new("in0_list");
    tree.files(&["a b", "c\nd"]);
    let list = format!(
        "{}\0{}\0",
        tree.path("a b").display(),
        tree.path("c\nd").display()
    );
    tree.file("list0", &list);
    let mut cfg = config(&tree);
    cfg.paths = Vec::new();
    cfg.in_files = vec![InFileSpec {
        path: tree.path("list0"),
        delimiter: InFileDelimiter::Nul,
    }];
    assert_eq!(walk_sorted(&tree, &cfg), ["a b", "c\nd"]);
}

#[test]
fn an_unreadable_in_list_is_reported() {
    let tree = Tree::new("in_missing");
    tree.files(&["a"]);
    let mut cfg = config(&tree);
    cfg.in_files = vec![InFileSpec {
        path: tree.path("absent.txt"),
        delimiter: InFileDelimiter::Newline,
    }];
    let outcome = run(tree.root(), &cfg);
    assert_eq!(outcome.sorted(), ["a"]);
    assert_eq!(
        outcome.messages,
        "neog: <root>/absent.txt: No such file or directory (os error 2)\n"
    );
    assert!(outcome.has_error);
}

#[test]
fn sort_path_visits_siblings_in_name_order_and_enters_directories_in_place() {
    let tree = Tree::new("sort_path");
    tree.files(&["b", "a-b", "a/x", "a/y", "c/z", "B"]);
    let mut cfg = config(&tree);
    cfg.sort = sort(SortField::Path, SortDirection::Ascending);
    cfg.threads = 8;
    let outcome = run(tree.root(), &cfg);
    assert_eq!(outcome.paths, ["B", "a/x", "a/y", "a-b", "b", "c/z"]);
    cfg.sort = sort(SortField::Path, SortDirection::Descending);
    let outcome = run(tree.root(), &cfg);
    assert_eq!(outcome.paths, ["c/z", "b", "a-b", "a/y", "a/x", "B"]);
}

#[test]
fn sort_by_modified_time_orders_each_directory() {
    let tree = Tree::new("sort_time");
    tree.files(&["new", "old", "mid"]);
    let base = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    for (name, offset) in [("old", 0), ("mid", 100), ("new", 200)] {
        let file = File::options().write(true).open(tree.path(name)).unwrap();
        file.set_modified(base + std::time::Duration::from_secs(offset))
            .unwrap();
    }
    let mut cfg = config(&tree);
    cfg.sort = sort(SortField::Modified, SortDirection::Ascending);
    assert_eq!(run(tree.root(), &cfg).paths, ["old", "mid", "new"]);
    cfg.sort = sort(SortField::Modified, SortDirection::Descending);
    assert_eq!(run(tree.root(), &cfg).paths, ["new", "mid", "old"]);
}

#[test]
fn sorted_walks_apply_the_same_filters() {
    let tree = Tree::new("sort_filters");
    tree.git("");
    tree.files(&["a.rs", "skip.log", "d/b.rs", "d/skip.log"]);
    tree.file(".gitignore", "*.log\n");
    let mut cfg = config(&tree);
    cfg.sort = sort(SortField::Path, SortDirection::Ascending);
    assert_eq!(run(tree.root(), &cfg).paths, ["a.rs", "d/b.rs"]);
    cfg.max_depth = Some(1);
    assert_eq!(run(tree.root(), &cfg).paths, ["a.rs"]);
}

#[test]
fn collect_paths_sorted_returns_walk_order_or_path_order() {
    let tree = Tree::new("collect");
    tree.files(&["b", "a", "d/c"]);
    let capture = Capture::default();
    let sink = ErrorSink::with_writer(false, Box::new(capture));
    let mut cfg = config(&tree);
    cfg.threads = 4;
    let paths = collect_paths_sorted(&cfg, &sink, &IgnoreEnv::default());
    let names: Vec<String> = paths
        .iter()
        .map(|path| {
            path.strip_prefix(tree.root())
                .unwrap()
                .display()
                .to_string()
        })
        .collect();
    assert_eq!(names, ["a", "b", "d/c"]);
}

#[test]
fn quit_stops_every_thread() {
    let tree = Tree::new("quit");
    for index in 0..200 {
        tree.file(&format!("d{}/f{index}", index % 20), "x");
    }
    let sink = ErrorSink::with_writer(false, Box::new(Capture::default()));
    for threads in [1, 4] {
        let mut cfg = config(&tree);
        cfg.threads = threads;
        let visits = AtomicUsize::new(0);
        let visit = |(): &mut (), _target: SearchTarget<'_>| {
            if visits.fetch_add(1, Ordering::SeqCst) + 1 >= 5 {
                WalkControl::Quit
            } else {
                WalkControl::Continue
            }
        };
        walk_with_env(&cfg, &sink, &IgnoreEnv::default(), |_| (), visit);
        let seen = visits.load(Ordering::SeqCst);
        assert!(
            (5..5 + threads).contains(&seen),
            "{threads} threads saw {seen} visits"
        );
    }
}

#[test]
fn each_thread_builds_one_worker_and_gets_its_index() {
    let tree = Tree::new("workers");
    tree.files(&["a", "d/b", "e/c"]);
    let mut cfg = config(&tree);
    cfg.threads = 3;
    let sink = ErrorSink::with_writer(false, Box::new(Capture::default()));
    let made = Mutex::new(Vec::new());
    let build = |index: usize| {
        made.lock().unwrap().push(index);
        index
    };
    let visits = AtomicUsize::new(0);
    let visit = |worker: &mut usize, _target: SearchTarget<'_>| {
        assert!(*worker < 3);
        visits.fetch_add(1, Ordering::SeqCst);
        WalkControl::Continue
    };
    walk_with_env(&cfg, &sink, &IgnoreEnv::default(), build, visit);
    let mut made = made.into_inner().unwrap();
    made.sort_unstable();
    assert_eq!(made, [0, 1, 2]);
    assert_eq!(visits.load(Ordering::SeqCst), 3);
}

fn descriptor_flags(cfg: &WalkConfig, root: &std::path::Path) -> Vec<(String, bool, bool)> {
    let sink = ErrorSink::with_writer(false, Box::new(Capture::default()));
    let seen = Mutex::new(Vec::new());
    let visit = |(): &mut (), target: SearchTarget<'_>| {
        let name = target
            .path
            .unwrap()
            .strip_prefix(root)
            .unwrap()
            .display()
            .to_string();
        let mut content = String::new();
        let mut opened = false;
        if let Some(mut file) = target.preopened_file {
            file.read_to_string(&mut content).unwrap();
            opened = content == "payload";
        }
        seen.lock()
            .unwrap()
            .push((name, opened, target.is_explicit));
        WalkControl::Continue
    };
    walk_with_env(cfg, &sink, &IgnoreEnv::default(), |_| (), visit);
    let mut seen = seen.into_inner().unwrap();
    seen.sort();
    seen
}

#[test]
fn files_are_opened_by_the_walk_when_asked_and_only_then() {
    let tree = Tree::new("preopen");
    tree.file("a", "payload");
    tree.file("d/b", "payload");
    let mut cfg = config(&tree);
    let expected_open = vec![
        ("a".to_owned(), true, false),
        ("d/b".to_owned(), true, false),
    ];
    assert_eq!(descriptor_flags(&cfg, tree.root()), expected_open);
    cfg.threads = 4;
    assert_eq!(descriptor_flags(&cfg, tree.root()), expected_open);
    cfg.sort = sort(SortField::Path, SortDirection::Ascending);
    assert_eq!(descriptor_flags(&cfg, tree.root()), expected_open);
    let closed = vec![
        ("a".to_owned(), false, false),
        ("d/b".to_owned(), false, false),
    ];
    cfg.sort = SortConfig::default();
    cfg.preopen_files = false;
    assert_eq!(descriptor_flags(&cfg, tree.root()), closed);
    cfg.preopen_files = true;
    cfg.files_only = true;
    assert_eq!(descriptor_flags(&cfg, tree.root()), closed);
}

#[test]
fn explicit_files_carry_the_explicit_flag_and_no_descriptor() {
    let tree = Tree::new("explicit_flag");
    tree.file("a", "payload");
    let mut cfg = config(&tree);
    cfg.paths = vec![tree.path("a")];
    assert_eq!(
        descriptor_flags(&cfg, tree.root()),
        [("a".to_owned(), false, true)]
    );
}

#[cfg(unix)]
#[test]
fn unreadable_entries_are_reported_and_do_not_stop_the_walk() {
    use std::os::unix::fs::PermissionsExt;
    let tree = Tree::new("unreadable");
    tree.files(&["ok", "locked/inner", "secret"]);
    let locked = std::fs::Permissions::from_mode(0o000);
    std::fs::set_permissions(tree.path("locked"), locked.clone()).unwrap();
    std::fs::set_permissions(tree.path("secret"), locked).unwrap();
    let blocked = std::fs::read_dir(tree.path("locked")).is_err();
    let cfg = config(&tree);
    let outcome = run(tree.root(), &cfg);
    if !blocked {
        return;
    }
    assert_eq!(outcome.sorted(), ["ok"]);
    let mut lines: Vec<&str> = outcome.messages.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "neog: <root>/locked: IO error for operation on <root>/locked: \
             Permission denied (os error 13)",
            "neog: <root>/secret: Permission denied (os error 13)",
        ]
    );
    assert!(outcome.has_error);
    let mut cfg = config(&tree);
    cfg.preopen_files = false;
    let outcome = run(tree.root(), &cfg);
    assert_eq!(outcome.sorted(), ["ok", "secret"]);
}

#[test]
fn a_directory_with_thousands_of_subdirectories_is_fully_walked() {
    let tree = Tree::new("wide");
    for index in 0..1_300 {
        tree.file(&format!("d{index:04}/f"), "x");
    }
    let mut cfg = config(&tree);
    for threads in [1, 4] {
        cfg.threads = threads;
        let found = walk_sorted(&tree, &cfg);
        assert_eq!(found.len(), 1_300, "{threads} threads");
        assert_eq!(found[0], "d0000/f");
        assert_eq!(found[1_299], "d1299/f");
    }
}

#[test]
fn deep_trees_are_walked_to_the_bottom() {
    let tree = Tree::new("deep");
    let mut path = String::new();
    for _ in 0..120 {
        path.push_str("n/");
    }
    path.push_str("leaf");
    tree.file(&path, "x");
    let mut cfg = config(&tree);
    cfg.threads = 4;
    assert_eq!(walk_sorted(&tree, &cfg), [path.as_str()]);
    cfg.sort = sort(SortField::Path, SortDirection::Ascending);
    assert_eq!(walk_sorted(&tree, &cfg), [path.as_str()]);
}

#[test]
fn invalid_utf8_names_are_visited() {
    use std::os::unix::ffi::OsStrExt;
    let tree = Tree::new("bad_names");
    let name = std::ffi::OsStr::from_bytes(b"caf\xE9.txt");
    std::fs::write(tree.root().join(name), "x").unwrap();
    let sink = ErrorSink::with_writer(false, Box::new(Capture::default()));
    let cfg = config(&tree);
    let paths = collect_paths_sorted(&cfg, &sink, &IgnoreEnv::default());
    assert_eq!(paths, [tree.root().join(name)]);
}

#[test]
fn no_roots_and_stdin_means_nothing_to_walk() {
    let tree = Tree::new("stdin_only");
    tree.files(&["a"]);
    let mut cfg = config(&tree);
    cfg.paths = Vec::new();
    cfg.search_stdin = true;
    assert!(walk_sorted(&tree, &cfg).is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn one_file_system_does_not_cross_into_proc() {
    if !std::path::Path::new("/proc/cmdline").exists() {
        return;
    }
    let mut cfg = WalkConfig {
        paths: vec![std::path::PathBuf::from("/")],
        max_depth: Some(2),
        preopen_files: false,
        ..WalkConfig::default()
    };
    cfg.ignore_flags = neog_common::IgnoreFlags {
        vcs: false,
        parent: false,
        global: false,
        dot: false,
        rgignore: false,
        exclude: false,
        ..neog_common::IgnoreFlags::default()
    };
    cfg.hidden = true;
    let sink = ErrorSink::new(true);
    let crossing = collect_paths_sorted(&cfg, &sink, &IgnoreEnv::default());
    assert!(
        crossing.iter().any(|path| path.starts_with("/proc")),
        "/proc is walked by default"
    );
    cfg.one_file_system = true;
    let confined = collect_paths_sorted(&cfg, &sink, &IgnoreEnv::default());
    assert!(
        !confined.iter().any(|path| path.starts_with("/proc")),
        "{confined:?}"
    );
    assert!(confined.len() < crossing.len());
}

/// The files below `directory` in listing order, entering each subdirectory where the listing
/// reaches it. This is the order `rg` walks with one thread and no `--sort`.
fn listing_order(directory: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            listing_order(&path, found);
        } else {
            found.push(path);
        }
    }
}

#[test]
fn one_thread_without_sort_walks_in_listing_order_with_directories_in_place() {
    let tree = Tree::new("listing_order");
    tree.files(&[
        "a.txt",
        "b.txt",
        "c/one",
        "c/two",
        "d/e/three",
        "d/four",
        "f.txt",
        "g/five",
    ]);
    let mut expected = Vec::new();
    listing_order(tree.root(), &mut expected);
    let expected: Vec<String> = expected
        .iter()
        .map(|path| {
            let relative = path.strip_prefix(tree.root()).unwrap();
            relative.display().to_string()
        })
        .collect();
    let outcome = run(tree.root(), &config(&tree));
    assert_eq!(outcome.paths, expected);
    assert_eq!(outcome.paths.len(), 8);
}

#[test]
fn several_threads_word_walk_errors_without_the_operation() {
    let tree = Tree::new("parallel_errors");
    tree.files(&["a"]);
    let mut cfg = config(&tree);
    cfg.threads = 2;
    cfg.paths = vec![tree.path("nope"), tree.path("a")];
    let outcome = run(tree.root(), &cfg);
    assert_eq!(outcome.paths, ["a"]);
    assert_eq!(
        outcome.messages,
        "neog: <root>/nope: No such file or directory (os error 2)\n"
    );
}

#[test]
fn a_flat_directory_is_shared_among_workers() {
    let tree = Tree::new("flat_fan_out");
    tree.dir(".git").file(".gitignore", "*.log\n");
    for index in 0..96 {
        tree.file(&format!("f{index:03}.txt"), "x\n");
        tree.file(&format!("f{index:03}.log"), "x\n");
    }
    tree.file("big.txt", &"x".repeat(4096));
    let mut cfg = config(&tree);
    cfg.max_filesize = Some(1024);
    let expected = walk_sorted(&tree, &cfg);
    assert_eq!(
        expected.len(),
        96,
        "ignored and oversized files are skipped"
    );
    cfg.threads = 6;
    let sink = ErrorSink::with_writer(false, Box::new(Capture::default()));
    let threads = Mutex::new(std::collections::HashSet::new());
    let found = Mutex::new(Vec::new());
    let visit = |(): &mut (), target: SearchTarget<'_>| {
        threads.lock().unwrap().insert(std::thread::current().id());
        let name = target.path.unwrap().file_name().unwrap().to_owned();
        found
            .lock()
            .unwrap()
            .push(name.to_string_lossy().into_owned());
        std::thread::sleep(std::time::Duration::from_millis(2));
        WalkControl::Continue
    };
    walk_with_env(&cfg, &sink, &IgnoreEnv::default(), |_| (), visit);
    let mut found = found.into_inner().unwrap();
    found.sort_unstable();
    assert_eq!(found, expected, "every file is visited exactly once");
    assert!(!sink.has_error());
    let used = threads.lock().unwrap().len();
    assert!(used > 1, "one worker visited the whole directory");
}

#[cfg(unix)]
#[test]
fn a_file_handed_to_another_worker_is_still_reported_when_unreadable() {
    use std::os::unix::fs::PermissionsExt;
    let tree = Tree::new("flat_unreadable");
    for index in 0..64 {
        tree.file(&format!("f{index:02}"), "x\n");
    }
    let locked = std::fs::Permissions::from_mode(0o000);
    std::fs::set_permissions(tree.path("f63"), locked).unwrap();
    if File::open(tree.path("f63")).is_ok() {
        return;
    }
    let mut cfg = config(&tree);
    cfg.threads = 4;
    let outcome = run(tree.root(), &cfg);
    assert_eq!(outcome.paths.len(), 63);
    assert!(outcome.has_error);
    assert_eq!(
        outcome.messages,
        "neog: <root>/f63: Permission denied (os error 13)\n"
    );
}

#[cfg(unix)]
#[test]
fn a_held_walk_leaves_its_diagnostics_for_the_caller_in_walk_order() {
    use std::os::unix::fs::PermissionsExt;
    let tree = Tree::new("held");
    tree.files(&["a", "locked/inner", "z"]);
    std::fs::set_permissions(tree.path("locked"), std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read_dir(tree.path("locked")).is_ok() {
        return;
    }
    let mut cfg = config(&tree);
    cfg.sort = sort(SortField::Path, SortDirection::Ascending);
    cfg.paths = vec![tree.path("missing"), tree.root().to_path_buf()];
    let sink = ErrorSink::with_writer(false, Box::new(Capture::default()));
    let held = crate::Held::new();
    let events = Mutex::new(Vec::new());
    let visit = |(): &mut (), target: SearchTarget<'_>| {
        let name = target.path.unwrap().file_name().unwrap().to_owned();
        let messages: Vec<String> = held.take().into_iter().map(|item| item.message).collect();
        events
            .lock()
            .unwrap()
            .push((name.to_string_lossy().into_owned(), messages));
        WalkControl::Continue
    };
    crate::walk_held(&cfg, &held, &sink, |_| (), visit);
    let events = events.into_inner().unwrap();
    let names: Vec<&str> = events.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["a", "z"]);
    assert_eq!(
        events[0].1.len(),
        1,
        "the missing path comes before the first file"
    );
    assert!(events[0].1[0].contains("No such file"));
    assert_eq!(
        events[1].1.len(),
        1,
        "the locked directory comes between the two files"
    );
    assert!(events[1].1[0].contains("Permission denied"));
    assert!(held.take().is_empty());
    assert!(!sink.has_error(), "the caller's sink stays untouched");
}
