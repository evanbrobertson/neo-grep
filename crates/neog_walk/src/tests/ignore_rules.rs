//! Ignore-file, glob, and type behaviour of the walk, checked against known `rg 16.0.0` results.

use super::support::{Tree, config, walk_sorted};
use neog_common::{GlobPattern, IgnoreFlags, TypeConfig, TypeDef, TypeEdit};

fn glob(pattern: &str) -> GlobPattern {
    GlobPattern {
        pattern: pattern.to_owned(),
        case_insensitive: false,
    }
}

fn threads(cfg: &mut neog_common::WalkConfig, count: usize) {
    cfg.threads = count;
}

#[test]
fn plain_tree_is_walked_by_one_and_many_threads() {
    let tree = Tree::new("plain");
    tree.files(&["a.txt", "src/main.rs", "src/deep/lib.rs", "empty/x"]);
    let mut cfg = config(&tree);
    let expected = ["a.txt", "empty/x", "src/deep/lib.rs", "src/main.rs"];
    for count in [1, 2, 4, 8] {
        threads(&mut cfg, count);
        assert_eq!(walk_sorted(&tree, &cfg), expected, "{count} threads");
    }
}

#[test]
fn hidden_entries_are_skipped_unless_asked_for() {
    let tree = Tree::new("hidden");
    tree.files(&["a", ".b", ".d/c", "v/.w", "v/x"]);
    let mut cfg = config(&tree);
    assert_eq!(walk_sorted(&tree, &cfg), ["a", "v/x"]);
    cfg.hidden = true;
    assert_eq!(walk_sorted(&tree, &cfg), [".b", ".d/c", "a", "v/.w", "v/x"]);
}

#[test]
fn gitignore_applies_only_inside_a_git_repository() {
    let tree = Tree::new("needs_git");
    tree.files(&["keep", "skip.log", ".gitignore"]);
    tree.file(".gitignore", "*.log\n");
    let mut cfg = config(&tree);
    assert_eq!(walk_sorted(&tree, &cfg), ["keep", "skip.log"]);
    tree.git("");
    assert_eq!(walk_sorted(&tree, &cfg), ["keep"]);
    cfg.ignore_flags.require_git = false;
    std::fs::remove_dir_all(tree.path(".git")).unwrap();
    assert_eq!(walk_sorted(&tree, &cfg), ["keep"]);
}

#[test]
fn a_git_file_marks_a_repository_but_its_gitdir_exclude_is_not_read() {
    let tree = Tree::new("gitfile");
    tree.file(".git", "gitdir: ./gd\n");
    tree.file(".gitignore", "g.txt\n");
    tree.file("gd/info/exclude", "e.txt\n");
    tree.files(&["g.txt", "a.txt", "e.txt"]);
    let cfg = config(&tree);
    assert_eq!(
        walk_sorted(&tree, &cfg),
        ["a.txt", "e.txt", "gd/info/exclude"]
    );
}

#[test]
fn rgignore_beats_ignore_beats_gitignore() {
    let tree = Tree::new("precedence");
    tree.git("");
    tree.files(&["a", "b", "c", "d"]);
    tree.file(".gitignore", "a\nb\nc\nd\n");
    tree.file(".ignore", "!a\n!b\n");
    tree.file(".rgignore", "!b\n!c\nb\n");
    let cfg = config(&tree);
    assert_eq!(walk_sorted(&tree, &cfg), ["a", "c"]);
}

#[test]
fn a_nested_ignore_file_overrides_its_parent_for_its_subtree() {
    let tree = Tree::new("nested");
    tree.git("");
    tree.files(&["x.log", "sub/y.log", "sub/z.txt", "sub/keep.log"]);
    tree.file(".gitignore", "*.log\n");
    tree.file("sub/.gitignore", "!keep.log\nz.txt\n");
    let cfg = config(&tree);
    assert_eq!(walk_sorted(&tree, &cfg), ["sub/keep.log"]);
}

#[test]
fn negation_cannot_reinclude_inside_an_ignored_directory() {
    let tree = Tree::new("negation");
    tree.git("");
    tree.files(&["foo/bar", "foo/baz", "other"]);
    tree.file(".gitignore", "foo/\n!foo/bar\n");
    let cfg = config(&tree);
    assert_eq!(walk_sorted(&tree, &cfg), ["other"]);
    tree.file(".gitignore", "foo/*\n!foo/bar\n");
    assert_eq!(walk_sorted(&tree, &cfg), ["foo/bar", "other"]);
}

#[test]
fn directory_only_rules_leave_files_of_the_same_name_alone() {
    let tree = Tree::new("dir_only");
    tree.git("");
    tree.files(&["build/out", "src/build", "keep"]);
    tree.file(".gitignore", "build/\n");
    let cfg = config(&tree);
    assert_eq!(walk_sorted(&tree, &cfg), ["keep", "src/build"]);
}

#[test]
fn anchored_rules_match_relative_to_their_directory() {
    let tree = Tree::new("anchored");
    tree.git("");
    tree.files(&["top", "d/top", "d/mid/leaf", "mid/leaf", "d/x"]);
    tree.file(".gitignore", "/top\nmid/leaf\n");
    tree.file("d/.gitignore", "/x\n");
    let cfg = config(&tree);
    assert_eq!(walk_sorted(&tree, &cfg), ["d/mid/leaf", "d/top"]);
}

#[test]
fn double_star_and_classes_and_escapes() {
    let tree = Tree::new("globs");
    tree.git("");
    tree.files(&[
        "a/b/c.tmp",
        "a/keep",
        "v1.0",
        "v2.0",
        "vx.0",
        "# hash",
        "sp ace",
        "tail",
    ]);
    tree.file(
        ".gitignore",
        "**/b/*.tmp\nv[0-9].0\n\\# hash\nsp\\ ace\ntail \n",
    );
    let cfg = config(&tree);
    assert_eq!(walk_sorted(&tree, &cfg), ["a/keep", "vx.0"]);
}

#[test]
fn posix_bracket_classes_in_ignore_files_and_globs() {
    let tree = Tree::new("posix");
    tree.git("");
    tree.files(&["a1", "b2", "Ab", ":", "x.rs"]);
    tree.file(".gitignore", "[[:digit:]]*\n[[:upper:]]*\n");
    let mut cfg = config(&tree);
    assert_eq!(walk_sorted(&tree, &cfg), [":", "a1", "b2", "x.rs"]);
    cfg.globs = vec![glob("[[:alpha:]]*")];
    assert_eq!(walk_sorted(&tree, &cfg), ["Ab", "a1", "b2", "x.rs"]);
}

#[test]
fn invalid_utf8_lines_in_an_ignore_file_do_not_stop_it() {
    let tree = Tree::new("bad_utf8");
    tree.git("");
    tree.files(&["a.txt", "b.txt", "c.txt"]);
    std::fs::write(
        tree.path(".gitignore"),
        b"a.txt\n\xff.txt\n\xef\xbb\xbfignored_bom\nb.txt\r\n",
    )
    .unwrap();
    let cfg = config(&tree);
    assert_eq!(walk_sorted(&tree, &cfg), ["c.txt"]);
}

#[test]
fn a_bad_glob_in_an_ignore_file_warns_and_keeps_the_good_lines() {
    let tree = Tree::new("bad_glob");
    tree.git("");
    tree.files(&["a", "b"]);
    tree.file(".gitignore", "[\na\n");
    let cfg = config(&tree);
    let outcome = super::support::run(tree.root(), &cfg);
    assert_eq!(outcome.sorted(), ["b"]);
    assert!(
        outcome.messages.contains("line 1: error parsing glob '['"),
        "{}",
        outcome.messages
    );
    assert!(!outcome.has_error, "a warning does not fail the run");
}

#[test]
fn ignore_flags_switch_sources_off() {
    let tree = Tree::new("flags");
    tree.git("");
    tree.files(&["a", "b", "c"]);
    tree.file(".gitignore", "a\n");
    tree.file(".ignore", "b\n");
    tree.file(".rgignore", "c\n");
    let mut cfg = config(&tree);
    assert!(walk_sorted(&tree, &cfg).is_empty());
    cfg.ignore_flags.vcs = false;
    assert_eq!(walk_sorted(&tree, &cfg), ["a"]);
    cfg.ignore_flags.dot = false;
    cfg.ignore_flags.rgignore = false;
    assert_eq!(walk_sorted(&tree, &cfg), ["a", "b", "c"]);
    cfg.ignore_flags = IgnoreFlags {
        global: false,
        ..IgnoreFlags::default()
    };
    cfg.ignore_flags.dot = false;
    assert_eq!(walk_sorted(&tree, &cfg), ["b", "c"]);
}

#[test]
fn parent_ignore_files_apply_to_a_nested_root_unless_disabled() {
    let tree = Tree::new("parents");
    tree.git("");
    tree.files(&["pkg/a.log", "pkg/b.txt", "pkg/sub/c.log"]);
    tree.file(".gitignore", "*.log\n/pkg/b.txt\n");
    tree.file(".ignore", "sub\n");
    let mut cfg = config(&tree);
    cfg.paths = vec![tree.path("pkg")];
    assert!(walk_sorted(&tree, &cfg).is_empty());
    cfg.ignore_flags.parent = false;
    assert_eq!(
        walk_sorted(&tree, &cfg),
        ["pkg/a.log", "pkg/b.txt", "pkg/sub/c.log"]
    );
}

#[test]
fn an_ancestor_git_directory_enables_gitignore_below_it() {
    let tree = Tree::new("ancestor_git");
    tree.git("");
    tree.files(&["pkg/a.log", "pkg/b.txt"]);
    tree.file("pkg/.gitignore", "*.log\n");
    let mut cfg = config(&tree);
    cfg.paths = vec![tree.path("pkg")];
    assert_eq!(walk_sorted(&tree, &cfg), ["pkg/b.txt"]);
    cfg.ignore_flags.parent = false;
    assert_eq!(walk_sorted(&tree, &cfg), ["pkg/b.txt"]);
}

#[test]
fn gitignore_above_the_git_root_is_not_consulted() {
    let tree = Tree::new("above_root");
    tree.dir("repo/.git");
    tree.files(&["repo/a.log", "repo/b.txt"]);
    tree.file(".gitignore", "*.log\n");
    tree.file(".ignore", "b.txt\n");
    let mut cfg = config(&tree);
    cfg.paths = vec![tree.path("repo")];
    assert_eq!(walk_sorted(&tree, &cfg), ["repo/a.log"]);
}

#[test]
fn git_info_exclude_applies() {
    let tree = Tree::new("exclude");
    tree.git("");
    tree.files(&["a", "b"]);
    tree.file(".git/info/exclude", "a\n");
    let mut cfg = config(&tree);
    assert_eq!(walk_sorted(&tree, &cfg), ["b"]);
    cfg.ignore_flags.exclude = false;
    assert_eq!(walk_sorted(&tree, &cfg), ["a", "b"]);
}

#[test]
fn explicit_ignore_files_have_the_lowest_precedence() {
    let tree = Tree::new("explicit_file");
    tree.files(&["a", "b", "c"]);
    let extra = Tree::new("explicit_file_rules");
    extra.file("rules", "a\nb\n");
    extra.file("later", "!b\n");
    tree.file(".ignore", "!a\n");
    let mut cfg = config(&tree);
    cfg.ignore_files = vec![extra.path("rules"), extra.path("later")];
    assert_eq!(walk_sorted(&tree, &cfg), ["a", "b", "c"]);
    tree.file(".ignore", "c\n");
    assert_eq!(walk_sorted(&tree, &cfg), ["b"]);
}

#[test]
fn positive_globs_select_files_without_pruning_directories() {
    let tree = Tree::new("glob_pos");
    tree.files(&["a.rs", "b.py", "src/c.rs", "src/deep/d.rs", "src/deep/e.md"]);
    let mut cfg = config(&tree);
    cfg.globs = vec![glob("*.rs")];
    assert_eq!(
        walk_sorted(&tree, &cfg),
        ["a.rs", "src/c.rs", "src/deep/d.rs"]
    );
    cfg.globs = vec![glob("*.{rs,md}")];
    assert_eq!(walk_sorted(&tree, &cfg).len(), 4);
}

#[test]
fn negative_globs_prune_directories_and_the_last_glob_wins() {
    let tree = Tree::new("glob_neg");
    tree.files(&["a.rs", "target/x.rs", "src/y.rs", "src/gen.rs"]);
    let mut cfg = config(&tree);
    cfg.globs = vec![glob("!target")];
    assert_eq!(walk_sorted(&tree, &cfg), ["a.rs", "src/gen.rs", "src/y.rs"]);
    cfg.globs = vec![glob("!target/"), glob("!gen.rs")];
    assert_eq!(walk_sorted(&tree, &cfg), ["a.rs", "src/y.rs"]);
    cfg.globs = vec![glob("*.rs"), glob("!gen.rs"), glob("!src")];
    assert_eq!(walk_sorted(&tree, &cfg), ["a.rs", "target/x.rs"]);
}

#[test]
fn a_matching_glob_beats_ignore_files_and_hidden_rules() {
    let tree = Tree::new("glob_beats");
    tree.git("");
    tree.files(&["a.log", ".hid", "b.txt"]);
    tree.file(".gitignore", "*.log\n");
    let mut cfg = config(&tree);
    cfg.globs = vec![glob("*.log"), glob(".hid")];
    assert_eq!(walk_sorted(&tree, &cfg), [".hid", "a.log"]);
}

#[test]
fn case_insensitive_globs() {
    let tree = Tree::new("iglob");
    tree.files(&["README.MD", "notes.md", "x.rs"]);
    let mut cfg = config(&tree);
    cfg.globs = vec![GlobPattern {
        pattern: "*.md".to_owned(),
        case_insensitive: true,
    }];
    assert_eq!(walk_sorted(&tree, &cfg), ["README.MD", "notes.md"]);
    cfg.globs[0].case_insensitive = false;
    assert_eq!(walk_sorted(&tree, &cfg), ["notes.md"]);
}

#[test]
fn ignore_files_can_match_case_insensitively() {
    let tree = Tree::new("ignore_ci");
    tree.git("");
    tree.files(&["Readme", "other"]);
    tree.file(".gitignore", "readme\n");
    let mut cfg = config(&tree);
    assert_eq!(walk_sorted(&tree, &cfg), ["Readme", "other"]);
    cfg.ignore_flags.case_insensitive = true;
    assert_eq!(walk_sorted(&tree, &cfg), ["other"]);
}

fn type_config(select: &[&str], negate: &[&str]) -> TypeConfig {
    TypeConfig {
        edits: Vec::new(),
        select: select.iter().map(|&name| name.to_owned()).collect(),
        negate: negate.iter().map(|&name| name.to_owned()).collect(),
    }
}

#[test]
fn file_types_select_and_negate_files_but_never_directories() {
    let tree = Tree::new("types");
    tree.files(&["a.rs", "b.py", "src/c.rs", "src/d.md", "Makefile"]);
    let mut cfg = config(&tree);
    cfg.types = type_config(&["rust"], &[]);
    assert_eq!(walk_sorted(&tree, &cfg), ["a.rs", "src/c.rs"]);
    cfg.types = type_config(&[], &["rust", "py"]);
    assert_eq!(walk_sorted(&tree, &cfg), ["Makefile", "src/d.md"]);
    cfg.types = type_config(&["rust", "py"], &["py"]);
    assert_eq!(walk_sorted(&tree, &cfg), ["a.rs", "src/c.rs"]);
}

#[test]
fn type_add_include_and_clear() {
    let tree = Tree::new("type_add");
    tree.files(&["a.rs", "b.py", "c.zz", "d.c"]);
    let mut cfg = config(&tree);
    let add = |name: &str, glob: &str| {
        TypeEdit::Add(TypeDef {
            name: name.to_owned(),
            globs: vec![glob.to_owned()],
        })
    };
    cfg.types = type_config(&["mine"], &[]);
    cfg.types.edits = vec![add("mine", "*.zz"), add("mine", "include:rust,c")];
    assert_eq!(walk_sorted(&tree, &cfg), ["a.rs", "c.zz", "d.c"]);
    cfg.types = type_config(&["rust"], &[]);
    cfg.types.edits = vec![TypeEdit::Clear("rust".to_owned()), add("rust", "*.py")];
    assert_eq!(walk_sorted(&tree, &cfg), ["b.py"]);
}

#[test]
fn an_unknown_type_is_a_fatal_diagnostic_and_nothing_is_visited() {
    let tree = Tree::new("bad_type");
    tree.files(&["a.rs"]);
    let mut cfg = config(&tree);
    cfg.types = type_config(&["bogus"], &[]);
    let outcome = super::support::run(tree.root(), &cfg);
    assert!(outcome.paths.is_empty());
    assert_eq!(outcome.messages, "neog: unrecognized file type: bogus\n");
    assert!(outcome.has_error);
}

#[test]
fn a_bad_glob_is_a_fatal_diagnostic() {
    let tree = Tree::new("bad_cli_glob");
    tree.files(&["a.rs"]);
    let mut cfg = config(&tree);
    cfg.globs = vec![glob("[")];
    let outcome = super::support::run(tree.root(), &cfg);
    assert!(outcome.paths.is_empty());
    assert_eq!(
        outcome.messages,
        "neog: error parsing glob '[': unclosed character class; missing ']'\n"
    );
}

#[test]
fn rules_that_need_paths_and_rules_that_need_names_agree() {
    let tree = Tree::new("fast_vs_path");
    tree.git("");
    tree.files(&["a/x.log", "a/y.txt", "b/x.log", "b/y.txt"]);
    tree.file(".gitignore", "*.log\n");
    let cfg = config(&tree);
    let names_only = walk_sorted(&tree, &cfg);
    tree.file(".gitignore", "*.log\n/never/matches\n");
    let with_path_rule = walk_sorted(&tree, &cfg);
    assert_eq!(names_only, ["a/y.txt", "b/y.txt"]);
    assert_eq!(with_path_rule, names_only);
}
