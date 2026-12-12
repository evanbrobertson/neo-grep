//! Differential tests: the walk against `rg --files` on the same trees.
//!
//! Each case builds a tree, runs `rg 16.x` with some flags, runs the walk with the same flags
//! as a `WalkConfig`, and compares the paths. The tests skip, and say so, when `rg 16` is not on
//! `PATH`. Fixed expectations for the same behaviour live in `ignore_rules.rs`.

use std::path::Path;
use std::process::Command;

use super::support::{Tree, run};
use neog_common::{GlobPattern, IgnoreFlags, TypeDef, TypeEdit, WalkConfig};
use neog_common::{SortConfig, SortDirection, SortField};

/// Files that most cases search: a spread of names, depths, hidden entries, and look-alikes.
const UNIVERSE: &[&str] = &[
    "a.txt",
    "b.log",
    "c.rs",
    "d.py",
    ".hidden",
    ".hiddendir/x.txt",
    "src/main.rs",
    "src/lib.rs",
    "src/gen/out.rs",
    "src/gen/skip.log",
    "src/deep/er/est/file.txt",
    "build/out.o",
    "build/sub/x.o",
    "target/debug/x",
    "docs/readme.md",
    "docs/img/logo.png",
    "docs/.nope",
    "a/b/c/d.txt",
    "a/x/c/d.txt",
    "foo/bar",
    "foo/baz/qux",
    "foo.txt",
    "bar/foo",
    "Keep.TXT",
    "UPPER.RS",
    "tmp1",
    "tmp2",
    "vendor/lib/x.c",
    "vendor/lib/x.h",
    "sp ace.txt",
    "br[a]ck.txt",
    "é.txt",
    "#hash",
    "!bang",
    "tail ",
];

fn rg_is_available() -> bool {
    let output = Command::new("rg").arg("--version").output();
    let Ok(output) = output else { return false };
    String::from_utf8_lossy(&output.stdout).starts_with("ripgrep 16.")
}

fn skip_notice(test: &str) {
    eprintln!("{test}: skipped, ripgrep 16 is not on PATH");
}

/// The paths `rg --files` prints for `root`, relative to it, in output order.
fn rg_paths(root: &Path, extra_root: Option<&Path>, args: &[&str]) -> Vec<String> {
    let home = root.join("..").join("rg_home_unused");
    rg_paths_in(root, extra_root, args, &Environment::new(&home, None))
}

/// `HOME` and `XDG_CONFIG_HOME` for one `rg` run.
struct Environment {
    home: std::path::PathBuf,
    xdg: Option<std::path::PathBuf>,
}

impl Environment {
    fn new(home: &Path, xdg: Option<&Path>) -> Self {
        Self {
            home: home.to_path_buf(),
            xdg: xdg.map(Path::to_path_buf),
        }
    }

    fn ignore_env(&self) -> crate::IgnoreEnv {
        crate::IgnoreEnv {
            home: Some(self.home.clone()),
            xdg_config_home: self.xdg.clone(),
        }
    }
}

fn rg_paths_in(
    root: &Path,
    extra_root: Option<&Path>,
    args: &[&str],
    environment: &Environment,
) -> Vec<String> {
    let mut command = Command::new("rg");
    match &environment.xdg {
        Some(xdg) => command.env("XDG_CONFIG_HOME", xdg),
        None => command.env_remove("XDG_CONFIG_HOME"),
    };
    let output = command
        .arg("--files")
        .arg("--no-config")
        .args(args)
        .arg(extra_root.unwrap_or(root))
        .env("HOME", &environment.home)
        .env_remove("RIPGREP_CONFIG_PATH")
        .output()
        .expect("rg runs");
    let prefix = format!("{}/", root.display());
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.strip_prefix(&prefix).unwrap_or(line).to_owned())
        .collect()
}

fn translate(start: &Path, args: &[&str]) -> WalkConfig {
    let mut cfg = WalkConfig {
        paths: vec![start.to_path_buf()],
        ignore_flags: IgnoreFlags {
            global: false,
            ..IgnoreFlags::default()
        },
        ..WalkConfig::default()
    };
    let mut args = args.iter();
    while let Some(&arg) = args.next() {
        let mut value = || (*args.next().expect("flag value")).to_owned();
        match arg {
            "--hidden" => cfg.hidden = true,
            "--no-ignore" => {
                let flags = &mut cfg.ignore_flags;
                flags.vcs = false;
                flags.dot = false;
                flags.rgignore = false;
                flags.exclude = false;
                flags.parent = false;
            }
            "--no-ignore-vcs" => {
                // As in `rg`, this also drops `.git/info/exclude` and the global gitignore.
                cfg.ignore_flags.vcs = false;
                cfg.ignore_flags.exclude = false;
            }
            "--no-ignore-dot" => {
                cfg.ignore_flags.dot = false;
                cfg.ignore_flags.rgignore = false;
            }
            "--no-ignore-parent" => cfg.ignore_flags.parent = false,
            "--no-ignore-exclude" => cfg.ignore_flags.exclude = false,
            "--no-require-git" => cfg.ignore_flags.require_git = false,
            "--ignore-file-case-insensitive" => cfg.ignore_flags.case_insensitive = true,
            "--ignore-file" => cfg.ignore_files.push(value().into()),
            "-g" => cfg.globs.push(glob(&value(), false)),
            "--iglob" => cfg.globs.push(glob(&value(), true)),
            "-t" => cfg.types.select.push(value()),
            "-T" => cfg.types.negate.push(value()),
            "--type-add" => cfg.types.edits.push(type_add(&value())),
            "--type-clear" => cfg.types.edits.push(TypeEdit::Clear(value())),
            "--max-depth" => cfg.max_depth = Some(value().parse().unwrap()),
            "--max-filesize" => cfg.max_filesize = Some(value().parse().unwrap()),
            "-L" => cfg.follow_symlinks = true,
            "--sort" => cfg.sort = sort(&value(), SortDirection::Ascending),
            "--sortr" => cfg.sort = sort(&value(), SortDirection::Descending),
            other => panic!("unsupported flag {other}"),
        }
    }
    cfg
}

fn glob(pattern: &str, case_insensitive: bool) -> GlobPattern {
    GlobPattern {
        pattern: pattern.to_owned(),
        case_insensitive,
    }
}

fn type_add(definition: &str) -> TypeEdit {
    let (name, rest) = definition.split_once(':').unwrap();
    TypeEdit::Add(TypeDef {
        name: name.to_owned(),
        globs: vec![rest.to_owned()],
    })
}

fn sort(field: &str, direction: SortDirection) -> SortConfig {
    assert_eq!(field, "path");
    SortConfig {
        field: SortField::Path,
        direction,
    }
}

fn walk_paths(root: &Path, start: &Path, args: &[&str]) -> Vec<String> {
    let cfg = translate(start, args);
    let outcome = run(root, &cfg);
    outcome.paths
}

fn sorted(mut paths: Vec<String>) -> Vec<String> {
    paths.sort();
    paths
}

/// Builds the universe plus `extra` files, then compares the two walks.
fn compare(label: &str, extra: &[(&str, &str)], args: &[&str]) {
    let tree = Tree::new("oracle");
    tree.dir(".git");
    for path in UNIVERSE {
        tree.file(path, "x\n");
    }
    for (path, contents) in extra {
        tree.file(path, contents);
    }
    let ordered = args.iter().any(|arg| arg.starts_with("--sort"));
    let expected = rg_paths(tree.root(), None, args);
    let actual = walk_paths(tree.root(), tree.root(), args);
    let (expected, actual) = if ordered {
        (expected, actual)
    } else {
        (sorted(expected), sorted(actual))
    };
    assert_eq!(actual, expected, "{label}: args {args:?}, files {extra:?}");
}

/// One `.gitignore` body per case.
const GITIGNORE_PATTERNS: &[&str] = &[
    "*.log",
    "*.o\n",
    "*.[ch]\n",
    "*.{rs,py}\n",
    "*.{txt,}\n",
    "a.txt\n!a.txt\n",
    "!a.txt\n*.txt\n",
    "*.txt\n!Keep.TXT\n",
    "/a.txt\n",
    "/a\n",
    "a\n",
    "/src\n",
    "src/\n",
    "build/\n",
    "build\n",
    "build/*\n",
    "build/**\n",
    "build/**/x.o\n",
    "**/x.o\n",
    "**/gen\n",
    "**/gen/\n",
    "**/gen/out.rs\n",
    "src/**/file.txt\n",
    "src/**\n",
    "**/deep/**\n",
    "**\n",
    "**/\n",
    "foo\n",
    "foo/\n",
    "foo/bar\n",
    "/foo/bar\n",
    "foo/*\n",
    "foo/**\n",
    "bar/foo\n",
    "/bar/foo\n",
    "**/bar/foo\n",
    "a/b/c/d.txt\n",
    "c/d.txt\n",
    "*/d.txt\n",
    "a/*/c/d.txt\n",
    "a/**/d.txt\n",
    "?.txt\n",
    "??.txt\n",
    "?\n",
    "tmp?\n",
    "tmp[12]\n",
    "tmp[!1]\n",
    "tmp[^1]\n",
    "tmp[1-1]\n",
    "[a-c].*\n",
    "[[:upper:]]*\n",
    "[[:alpha:]].txt\n",
    "[[:digit:]]\n",
    "*[[:digit:]]\n",
    "*[[:punct:]]*\n",
    "*[[:space:]]*\n",
    "[]]*\n",
    "*\\[a\\]*\n",
    "br\\[a\\]ck.txt\n",
    "br[[]a]ck.txt\n",
    "\\#hash\n",
    "#hash\n",
    "\\!bang\n",
    "!bang\n",
    "tail\\ \n",
    "tail \n",
    "tail\n",
    "sp\\ ace.txt\n",
    "sp ace.txt\n",
    "é.txt\n",
    "?.txt\n!é.txt\n",
    "*\n",
    "*\n!*/\n!*.rs\n",
    "/*\n!/src\n",
    "/*\n!/src/\n!/c.rs\n",
    "*/\n",
    "*.txt\n*.log\n*.o\n",
    "node_modules\n.hidden\n",
    ".hidden\n",
    "!.hidden\n",
    ".*\n",
    "!.hiddendir\n",
    "!.hiddendir/\n.hiddendir/x.txt\n",
    "!.hiddendir/x.txt\n",
    "x.txt\n!.hiddendir/x.txt\n",
    "\n\n# only a comment\n",
    "   \n",
    "*.RS\n",
    "KEEP.txt\n",
    "docs/*.md\n",
    "docs/img\n",
    "docs/*/\n",
    "/docs/img/\n",
    "docs\n!docs/readme.md\n",
    "docs/*\n!docs/readme.md\n",
    "docs/**\n!docs/readme.md\n",
    "vendor/*/\n",
    "vendor/**/*.h\n",
    "*.h\n*.c\n!x.h\n",
    "[\n*.log\n",
    "a**b\n",
    "**a\n",
    "a**\n",
    "a/**b\n",
    "\\\n*.log\n",
];

fn gitignore(pattern: &str) -> [(&str, &str); 1] {
    [(".gitignore", pattern)]
}

#[test]
fn single_gitignore_patterns_match_ripgrep() {
    if !rg_is_available() {
        return skip_notice("single_gitignore_patterns_match_ripgrep");
    }
    for pattern in GITIGNORE_PATTERNS {
        compare("gitignore", &gitignore(pattern), &[]);
    }
}

#[test]
fn the_same_patterns_as_ignore_and_rgignore_files() {
    if !rg_is_available() {
        return skip_notice("the_same_patterns_as_ignore_and_rgignore_files");
    }
    for pattern in [
        "*.log\n",
        "build/\n",
        "/src\n!/src/main.rs\n",
        "a/**/d.txt\n",
    ] {
        for name in [".ignore", ".rgignore"] {
            compare(name, &[(name, pattern)], &[]);
            compare(name, &[(name, pattern)], &["--no-ignore-dot"]);
        }
    }
}

#[test]
fn cli_globs_match_ripgrep() {
    if !rg_is_available() {
        return skip_notice("cli_globs_match_ripgrep");
    }
    let globs: &[&[&str]] = &[
        &["-g", "*.rs"],
        &["-g", "!*.rs"],
        &["-g", "*.{rs,py}"],
        &["-g", "src/*.rs"],
        &["-g", "**/*.rs"],
        &["-g", "!src"],
        &["-g", "!src/"],
        &["-g", "!**/gen"],
        &["-g", "src/**"],
        &["-g", "*.rs", "-g", "!lib.rs"],
        &["-g", "*.rs", "-g", "!lib.rs", "-g", "lib.rs"],
        &["-g", "!*.rs", "-g", "c.rs"],
        &["-g", "build"],
        &["-g", "build/"],
        &["-g", "build/**"],
        &["-g", ".hidden"],
        &["-g", "*.txt", "--hidden"],
        &["-g", "[[:upper:]]*"],
        &["-g", "[!a-z]*"],
        &["--iglob", "*.RS"],
        &["--iglob", "keep.txt"],
        &["--iglob", "[A-C].*"],
        &["--iglob", "!*.TXT"],
        &["--iglob", "É.TXT"],
        &["-g", "#hash"],
        &["-g", "\\#hash"],
        &["-g", "*"],
        &["-g", "**"],
        &["-g", "!*"],
        &["-g", "*", "-g", "!*.txt"],
    ];
    for flags in globs {
        compare("cli glob", &[], flags);
        compare(
            "cli glob over gitignore",
            &gitignore("*.rs\nbuild/\n"),
            flags,
        );
    }
}

#[test]
fn types_match_ripgrep() {
    if !rg_is_available() {
        return skip_notice("types_match_ripgrep");
    }
    let flags: &[&[&str]] = &[
        &["-t", "rust"],
        &["-T", "rust"],
        &["-t", "rust", "-t", "py"],
        &["-t", "rust", "-T", "rust"],
        &["-T", "rust", "-T", "py", "-T", "txt"],
        &["-t", "c"],
        &["-t", "md"],
        &["-t", "log"],
        &["-t", "all"],
        &["-T", "all"],
        &["--type-add", "mine:*.o", "-t", "mine"],
        &[
            "--type-add",
            "mine:*.o",
            "--type-add",
            "mine:*.log",
            "-t",
            "mine",
        ],
        &["--type-add", "mine:include:rust,py", "-t", "mine"],
        &["--type-add", "rust:*.py", "-t", "rust"],
        &[
            "--type-clear",
            "rust",
            "--type-add",
            "rust:*.o",
            "-t",
            "rust",
        ],
        &["--type-add", "weird:foo", "-t", "weird"],
        &["--type-add", "caps:*.TXT", "-t", "caps"],
        &["-t", "rust", "-g", "!lib.rs"],
        &["-t", "rust", "--hidden"],
    ];
    for flags in flags {
        compare("types", &[], flags);
        compare("types over gitignore", &gitignore("*.rs\n!c.rs\n"), flags);
    }
}

#[test]
fn ignore_flags_match_ripgrep() {
    if !rg_is_available() {
        return skip_notice("ignore_flags_match_ripgrep");
    }
    let extra = [
        (".gitignore", "*.log\n/docs/\n"),
        (".ignore", "!b.log\n*.o\n"),
        (".rgignore", "foo\n!build/out.o\n"),
        (".git/info/exclude", "tmp1\n"),
        ("src/.gitignore", "!skip.log\n/main.rs\n"),
        ("docs/.ignore", "!*.md\n"),
    ];
    let flags: &[&[&str]] = &[
        &[],
        &["--hidden"],
        &["--no-ignore"],
        &["--no-ignore", "--hidden"],
        &["--no-ignore-vcs"],
        &["--no-ignore-dot"],
        &["--no-ignore-exclude"],
        &["--no-ignore-parent"],
        &["--no-require-git"],
        &["--no-ignore-vcs", "--no-ignore-dot"],
        &[
            "--no-ignore-vcs",
            "--no-ignore-exclude",
            "--no-ignore-dot",
            "--hidden",
        ],
    ];
    for flags in flags {
        compare("flags", &extra, flags);
    }
}

#[test]
fn depth_size_and_case_flags_match_ripgrep() {
    if !rg_is_available() {
        return skip_notice("depth_size_and_case_flags_match_ripgrep");
    }
    let big = "x".repeat(2_000);
    let extra = [("big.dat", big.as_str()), ("src/big.dat", big.as_str())];
    let flags: &[&[&str]] = &[
        &["--max-depth", "1"],
        &["--max-depth", "2"],
        &["--max-depth", "3"],
        &["--max-depth", "0"],
        &["--max-filesize", "1000"],
        &["--max-filesize", "1"],
        &["--max-filesize", "10000", "--max-depth", "2"],
        &["--sort", "path"],
        &["--sortr", "path"],
        &["--sort", "path", "--hidden", "-g", "!*.log"],
    ];
    for flags in flags {
        compare("limits", &extra, flags);
    }
    for flags in [&["--ignore-file-case-insensitive"][..], &[]] {
        compare("ci", &gitignore("KEEP.txt\nupper.rs\n*.LOG\n"), flags);
    }
}

#[test]
fn explicit_ignore_files_match_ripgrep() {
    if !rg_is_available() {
        return skip_notice("explicit_ignore_files_match_ripgrep");
    }
    let rules = Tree::new("oracle_rules");
    rules.file("one", "*.log\nfoo/\n");
    rules.file("two", "!b.log\n*.o\n");
    let one = rules.path("one");
    let two = rules.path("two");
    let (one, two) = (one.to_str().unwrap(), two.to_str().unwrap());
    compare("ignore-file", &[], &["--ignore-file", one]);
    compare(
        "ignore-files",
        &[],
        &["--ignore-file", one, "--ignore-file", two],
    );
    compare(
        "ignore-files order",
        &[],
        &["--ignore-file", two, "--ignore-file", one],
    );
    compare(
        "ignore-file + gitignore",
        &gitignore("!b.log\n"),
        &["--ignore-file", one],
    );
}

#[test]
fn nested_roots_and_parents_match_ripgrep() {
    if !rg_is_available() {
        return skip_notice("nested_roots_and_parents_match_ripgrep");
    }
    let tree = Tree::new("oracle_nested");
    tree.dir("repo/.git");
    for path in [
        "repo/a.log",
        "repo/pkg/b.log",
        "repo/pkg/c.txt",
        "repo/pkg/sub/d.txt",
        "repo/pkg/sub/deep/e.txt",
        "repo/other/f.txt",
        "repo/vend/g.txt",
        "repo/vend/h.log",
        "repo/vend/i.txt",
    ] {
        tree.file(path, "x\n");
    }
    tree.file("repo/.gitignore", "*.log\n/pkg/sub/deep\nother/\n");
    tree.file("repo/pkg/.ignore", "c.txt\n");
    tree.file("repo/pkg/sub/.gitignore", "!d.txt\n");
    tree.dir("repo/vend/.git");
    tree.file("repo/vend/.gitignore", "g.txt\n");
    tree.file("repo/vend/.ignore", "i.txt\n");
    for start in [
        "repo",
        "repo/pkg",
        "repo/pkg/sub",
        "repo/pkg/sub/deep",
        "repo/other",
    ] {
        for flags in [
            &[][..],
            &["--no-ignore-parent"],
            &["--no-ignore-vcs"],
            &["--hidden"],
        ] {
            let start = tree.path(start);
            let expected = sorted(rg_paths(tree.root(), Some(&start), flags));
            let actual = sorted(walk_paths(tree.root(), &start, flags));
            assert_eq!(actual, expected, "start {start:?} flags {flags:?}");
        }
    }
}

#[test]
fn a_git_file_and_missing_git_match_ripgrep() {
    if !rg_is_available() {
        return skip_notice("a_git_file_and_missing_git_match_ripgrep");
    }
    for git in ["file", "none"] {
        let tree = Tree::new("oracle_git");
        for path in ["a.log", "b.txt", "sub/c.log"] {
            tree.file(path, "x\n");
        }
        tree.file(".gitignore", "*.log\n");
        if git == "file" {
            tree.file(".git", "gitdir: /nonexistent\n");
        }
        for flags in [&[][..], &["--no-require-git"]] {
            let expected = sorted(rg_paths(tree.root(), None, flags));
            let actual = sorted(walk_paths(tree.root(), tree.root(), flags));
            assert_eq!(actual, expected, "git {git} flags {flags:?}");
        }
    }
}

#[cfg(unix)]
#[test]
fn symlinks_match_ripgrep() {
    if !rg_is_available() {
        return skip_notice("symlinks_match_ripgrep");
    }
    let tree = Tree::new("oracle_links");
    tree.dir(".git");
    tree.files(&["real/a.txt", "real/sub/b.txt", "top.txt"]);
    tree.symlink("real", "dirlink");
    tree.symlink("real/a.txt", "filelink");
    tree.symlink("missing", "broken");
    tree.symlink("..", "real/sub/up");
    tree.symlink("sub", "real/sublink");
    tree.file(".gitignore", "sublink\n");
    for flags in [
        &[][..],
        &["-L"],
        &["-L", "--hidden"],
        &["-L", "-g", "!dirlink"],
    ] {
        let expected = sorted(rg_paths(tree.root(), None, flags));
        let actual = sorted(walk_paths(tree.root(), tree.root(), flags));
        assert_eq!(actual, expected, "flags {flags:?}");
    }
    tree.file(".gitignore", "broken\nreal/sub/up\n");
    let flags = ["-L"];
    let expected = sorted(rg_paths(tree.root(), None, &flags));
    let actual = sorted(walk_paths(tree.root(), tree.root(), &flags));
    assert_eq!(actual, expected, "ignored broken link and loop");
}

#[test]
fn the_global_gitignore_matches_ripgrep() {
    if !rg_is_available() {
        return skip_notice("the_global_gitignore_matches_ripgrep");
    }
    let homes = Tree::new("oracle_homes");
    homes.file(
        "explicit/.gitconfig",
        "[core]\n\texcludesFile = ~/my_global\n",
    );
    homes.file("explicit/my_global", "*.rs\n!c.rs\n");
    homes.file("default/.config/git/ignore", "*.txt\n");
    homes.file("xdg/git/ignore", "*.py\n/docs/\n");
    homes.file("both/.gitconfig", "[user]\n\tname = x\n");
    homes.file("both/.config/git/ignore", "*.log\n");
    homes.file(
        "xdgconfig/git/config",
        "[core]\nexcludesfile = /nonexistent/file\n",
    );
    let setups = [
        ("explicit", None),
        ("default", None),
        ("both", None),
        ("default", Some("xdg")),
        ("default", Some("xdgconfig")),
    ];
    for (home, xdg) in setups {
        let environment = Environment::new(
            &homes.path(home),
            xdg.map(|name| homes.path(name)).as_deref(),
        );
        for git in [true, false] {
            let tree = Tree::new("oracle_global");
            for path in UNIVERSE {
                tree.file(path, "x\n");
            }
            if git {
                tree.dir(".git");
            }
            for flags in [&[][..], &["--no-require-git"]] {
                let expected = sorted(rg_paths_in(tree.root(), None, flags, &environment));
                let cfg = translate(tree.root(), flags);
                let mut cfg = cfg;
                cfg.ignore_flags.global = true;
                let outcome =
                    super::support::run_with_env(tree.root(), &cfg, &environment.ignore_env());
                assert_eq!(
                    sorted(outcome.paths),
                    expected,
                    "home {home} xdg {xdg:?} git {git} flags {flags:?}"
                );
            }
        }
    }
}
