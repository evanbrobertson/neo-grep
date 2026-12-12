//! The `Arc<IgnoreNode>` hierarchy: which files are opened, how precedence resolves, and when
//! the name-only fast path applies.

#![cfg(test)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use neog_common::{Diagnostic, GlobPattern, IgnoreFlags, Severity, WalkConfig};
use neog_ignore::{
    EntryRef, IgnoreDecision, IgnoreEnv, IgnoreNode, IgnoreRoot, LEVEL_CLI, LEVEL_EXCLUDE,
    LEVEL_EXPLICIT, LEVEL_GITIGNORE, LEVEL_GLOBAL, LEVEL_HIDDEN, LEVEL_IGNORE, LEVEL_RGIGNORE,
    SeenFlags,
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Dir(PathBuf);

impl Dir {
    fn new(label: &str) -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("neog_ignore_{label}_{}_{id}", std::process::id()));
        fs::remove_dir_all(&path).ok();
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

fn config() -> WalkConfig {
    WalkConfig {
        ignore_flags: IgnoreFlags {
            global: false,
            ..IgnoreFlags::default()
        },
        ..WalkConfig::default()
    }
}

fn root_of(cfg: &WalkConfig) -> IgnoreRoot {
    IgnoreRoot::new(cfg, &IgnoreEnv::default()).unwrap()
}

fn seen(flags: &[SeenFlags]) -> SeenFlags {
    let mut all = SeenFlags::empty();
    for &flag in flags {
        all.insert(flag);
    }
    all
}

fn child(node: &Arc<IgnoreNode>, dir: &Path, depth: u32, flags: SeenFlags) -> Arc<IgnoreNode> {
    let mut warnings: Vec<Diagnostic> = Vec::new();
    let made = node.child_for_dir(dir, depth, flags, &mut warnings);
    assert!(warnings.is_empty(), "{warnings:?}");
    made
}

fn outcome(node: &IgnoreNode, name: &str, is_dir: bool) -> (IgnoreDecision, u8) {
    let result = node.match_basename(name.as_bytes(), is_dir);
    (result.decision, result.level)
}

#[test]
fn only_files_the_listing_showed_are_opened() {
    let dir = Dir::new("seen");
    dir.write(".gitignore", "a\n");
    dir.write(".ignore", "b\n");
    dir.write(".rgignore", "c\n");
    let root = root_of(&config());
    let base = root.base_node();
    let none = child(&base, dir.path(), 0, SeenFlags::empty());
    assert!(
        Arc::ptr_eq(&none, &base),
        "an empty listing reuses the parent node"
    );
    assert_eq!(outcome(&none, "a", false).0, IgnoreDecision::Matched);
    let only_ignore = child(&base, dir.path(), 0, SeenFlags::IGNORE);
    assert_eq!(
        outcome(&only_ignore, "b", false),
        (IgnoreDecision::Ignored, LEVEL_IGNORE)
    );
    assert_eq!(outcome(&only_ignore, "a", false).0, IgnoreDecision::Matched);
    assert_eq!(outcome(&only_ignore, "c", false).0, IgnoreDecision::Matched);
    let all = seen(&[
        SeenFlags::IGNORE,
        SeenFlags::RGIGNORE,
        SeenFlags::GITIGNORE,
        SeenFlags::GIT,
    ]);
    let everything = child(&base, dir.path(), 0, all);
    assert_eq!(
        outcome(&everything, "a", false),
        (IgnoreDecision::Ignored, LEVEL_GITIGNORE)
    );
    assert_eq!(
        outcome(&everything, "c", false),
        (IgnoreDecision::Ignored, LEVEL_RGIGNORE)
    );
}

#[test]
fn a_directory_with_no_special_entries_shares_its_parents_node() {
    let dir = Dir::new("shared");
    dir.write(".gitignore", "x\n");
    let root = root_of(&config());
    let parent = child(
        &root.base_node(),
        dir.path(),
        0,
        seen(&[SeenFlags::GIT, SeenFlags::GITIGNORE]),
    );
    let below = child(&parent, &dir.path().join("sub"), 1, SeenFlags::empty());
    assert!(Arc::ptr_eq(&parent, &below));
    assert_eq!(
        outcome(&below, "x", false),
        (IgnoreDecision::Ignored, LEVEL_GITIGNORE)
    );
}

#[test]
fn precedence_levels_follow_the_documented_order() {
    let dir = Dir::new("levels");
    dir.write(".rgignore", "r\n");
    dir.write(".ignore", "i\n");
    dir.write(".gitignore", "g\n");
    dir.write(".git/info/exclude", "e\n");
    let rules = Dir::new("levels_rules");
    rules.write("extra", "x\n");
    let mut cfg = config();
    cfg.ignore_files = vec![rules.path().join("extra")];
    let root = root_of(&cfg);
    let all = seen(&[
        SeenFlags::RGIGNORE,
        SeenFlags::IGNORE,
        SeenFlags::GITIGNORE,
        SeenFlags::GIT,
    ]);
    let node = child(&root.base_node(), dir.path(), 0, all);
    let expected = [
        ("r", LEVEL_RGIGNORE),
        ("i", LEVEL_IGNORE),
        ("g", LEVEL_GITIGNORE),
        ("e", LEVEL_EXCLUDE),
        ("x", LEVEL_EXPLICIT),
        (".h", LEVEL_HIDDEN),
    ];
    for (name, level) in expected {
        assert_eq!(
            outcome(&node, name, false),
            (IgnoreDecision::Ignored, level),
            "{name}"
        );
    }
    assert_eq!(outcome(&node, "free", false), (IgnoreDecision::Matched, 0));
}

#[test]
fn global_gitignore_needs_a_git_chain() {
    let home = Dir::new("global_home");
    home.write(".config/git/ignore", "global_name\n");
    let env = IgnoreEnv {
        home: Some(home.path().to_path_buf()),
        xdg_config_home: None,
    };
    let root = IgnoreRoot::new(&WalkConfig::default(), &env).unwrap();
    let plain = root.base_node();
    assert_eq!(
        outcome(&plain, "global_name", false).0,
        IgnoreDecision::Matched
    );
    let repo = Dir::new("global_repo");
    let in_repo = child(&plain, repo.path(), 0, SeenFlags::GIT);
    assert_eq!(
        outcome(&in_repo, "global_name", false),
        (IgnoreDecision::Ignored, LEVEL_GLOBAL)
    );
    let mut cfg = WalkConfig::default();
    cfg.ignore_flags.require_git = false;
    let loose = IgnoreRoot::new(&cfg, &env).unwrap().base_node();
    assert_eq!(
        outcome(&loose, "global_name", false).0,
        IgnoreDecision::Ignored
    );
    cfg.ignore_flags.global = false;
    let off = IgnoreRoot::new(&cfg, &env).unwrap().base_node();
    assert_eq!(
        outcome(&off, "global_name", false).0,
        IgnoreDecision::Matched
    );
}

#[test]
fn path_rules_propagate_down_the_chain_and_the_fast_path_refuses_them() {
    let dir = Dir::new("path_rules");
    dir.write(".gitignore", "plain\n");
    dir.write("sub/.gitignore", "inner/leaf\n");
    let root = root_of(&config());
    let base = root.base_node();
    assert!(!base.has_path_rules());
    let top = child(
        &base,
        dir.path(),
        0,
        seen(&[SeenFlags::GIT, SeenFlags::GITIGNORE]),
    );
    assert!(!top.has_path_rules());
    let sub = child(&top, &dir.path().join("sub"), 1, SeenFlags::GITIGNORE);
    assert!(sub.has_path_rules());
    let deeper = child(&sub, &dir.path().join("sub/x"), 2, SeenFlags::empty());
    assert!(deeper.has_path_rules(), "the flag is transitive");
    assert!(
        !top.has_path_rules(),
        "a parent never learns about its children"
    );
    let mut cfg = config();
    cfg.globs = vec![GlobPattern {
        pattern: "src/*.rs".to_owned(),
        case_insensitive: false,
    }];
    assert!(
        root_of(&cfg).base_node().has_path_rules(),
        "command-line path globs count"
    );
}

#[test]
#[should_panic(expected = "path rules")]
fn the_fast_path_panics_when_a_path_rule_exists() {
    let dir = Dir::new("fast_panics");
    dir.write(".gitignore", "a/b\n");
    let root = root_of(&config());
    let node = child(
        &root.base_node(),
        dir.path(),
        0,
        seen(&[SeenFlags::GIT, SeenFlags::GITIGNORE]),
    );
    node.match_basename(b"x", false);
}

#[test]
fn path_rules_resolve_against_the_directory_that_holds_them() {
    let dir = Dir::new("anchors");
    dir.write(".gitignore", "/top\nmid/leaf\n");
    dir.write("sub/.gitignore", "/only_here\ninner/x\n");
    let root = root_of(&config());
    let top = child(
        &root.base_node(),
        dir.path(),
        0,
        seen(&[SeenFlags::GIT, SeenFlags::GITIGNORE]),
    );
    let sub = child(&top, &dir.path().join("sub"), 1, SeenFlags::GITIGNORE);
    let mut scratch = Vec::new();
    let mut decide = |name: &str, rel: &str, is_dir: bool| {
        let entry = EntryRef {
            name: name.as_bytes(),
            rel: rel.as_bytes(),
            display: rel.as_bytes(),
            is_dir,
        };
        sub.match_entry(&entry, &mut scratch).decision
    };
    assert_eq!(decide("top", "top", false), IgnoreDecision::Ignored);
    assert_eq!(decide("top", "sub/top", false), IgnoreDecision::Matched);
    assert_eq!(decide("leaf", "mid/leaf", false), IgnoreDecision::Ignored);
    assert_eq!(
        decide("only_here", "sub/only_here", false),
        IgnoreDecision::Ignored
    );
    assert_eq!(
        decide("only_here", "sub/x/only_here", false),
        IgnoreDecision::Matched
    );
    assert_eq!(decide("x", "sub/inner/x", false), IgnoreDecision::Ignored);
    assert_eq!(decide("x", "inner/x", false), IgnoreDecision::Matched);
}

#[test]
fn ancestors_of_a_root_supply_rules_with_paths_below_them() {
    let dir = Dir::new("ancestors");
    dir.write("repo/.git/HEAD", "ref\n");
    dir.write("repo/.gitignore", "/pkg/skip\n*.log\n");
    dir.write("repo/.ignore", "ig\n");
    dir.write("repo/pkg/keep", "x\n");
    let root = root_of(&config());
    let mut warnings = Vec::new();
    let start = dir.path().join("repo/pkg");
    let node = root.ancestor_node(&start, &mut warnings);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(node.any_git());
    assert!(node.has_path_rules());
    let mut scratch = Vec::new();
    let mut decide = |name: &str, is_dir: bool| {
        let entry = EntryRef {
            name: name.as_bytes(),
            rel: name.as_bytes(),
            display: name.as_bytes(),
            is_dir,
        };
        node.match_entry(&entry, &mut scratch).decision
    };
    assert_eq!(decide("skip", false), IgnoreDecision::Ignored);
    assert_eq!(decide("keep", false), IgnoreDecision::Matched);
    assert_eq!(decide("a.log", false), IgnoreDecision::Ignored);
    assert_eq!(decide("ig", false), IgnoreDecision::Ignored);
    let mut off = config();
    off.ignore_flags.parent = false;
    let node = root_of(&off).ancestor_node(&start, &mut warnings);
    assert!(node.any_git(), "git state is still read from the ancestors");
    assert_eq!(
        node.match_basename(b"ig", false).decision,
        IgnoreDecision::Matched
    );
}

#[test]
fn whitelisting_keeps_hidden_entries_and_the_cli_wins() {
    let dir = Dir::new("hidden_white");
    dir.write(".gitignore", "!.keep\n*.log\n");
    let mut cfg = config();
    cfg.ignore_flags.require_git = false;
    let root = root_of(&cfg);
    let node = child(&root.base_node(), dir.path(), 0, SeenFlags::GITIGNORE);
    assert_eq!(
        outcome(&node, ".keep", false),
        (IgnoreDecision::Whitelisted, LEVEL_GITIGNORE)
    );
    assert_eq!(
        outcome(&node, ".other", false),
        (IgnoreDecision::Ignored, LEVEL_HIDDEN)
    );
    cfg.hidden = true;
    let shown = child(
        &root_of(&cfg).base_node(),
        dir.path(),
        0,
        SeenFlags::GITIGNORE,
    );
    assert_eq!(
        outcome(&shown, ".other", false),
        (IgnoreDecision::Matched, 0)
    );
    cfg.globs = vec![GlobPattern {
        pattern: "*.log".to_owned(),
        case_insensitive: false,
    }];
    let with_glob = child(
        &root_of(&cfg).base_node(),
        dir.path(),
        0,
        SeenFlags::GITIGNORE,
    );
    assert_eq!(
        outcome(&with_glob, "a.log", false),
        (IgnoreDecision::Whitelisted, LEVEL_CLI)
    );
    assert_eq!(
        outcome(&with_glob, "a.txt", false),
        (IgnoreDecision::Ignored, LEVEL_CLI)
    );
}

#[test]
fn an_unreadable_ignore_file_warns_and_the_node_still_works() {
    let dir = Dir::new("unreadable_rules");
    fs::create_dir_all(dir.path().join(".gitignore")).unwrap();
    dir.write(".ignore", "b\n");
    let root = root_of(&config());
    let mut warnings = Vec::new();
    let all = seen(&[SeenFlags::IGNORE, SeenFlags::GITIGNORE, SeenFlags::GIT]);
    let node = root
        .base_node()
        .child_for_dir(dir.path(), 0, all, &mut warnings);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].severity, Severity::Warning);
    assert_eq!(outcome(&node, "b", false).0, IgnoreDecision::Ignored);
}

#[test]
fn a_missing_explicit_ignore_file_is_reported_at_startup() {
    let mut cfg = config();
    cfg.ignore_files = vec![PathBuf::from("/nonexistent/neog/rules")];
    let root = root_of(&cfg);
    assert_eq!(root.warnings().len(), 1);
    assert_eq!(root.warnings()[0].severity, Severity::Warning);
}
