//! Black-box tests of the `neog` binary: arguments in, bytes and exit status out.
//!
//! Every expectation was checked against `rg 16.0.0`. The tests build their own trees under
//! the target directory and never read the repository, so they do not depend on where they
//! run.

#![cfg(test)]

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A directory with a `.git` marker, so ignore files apply, removed when dropped.
struct Tree(PathBuf);

impl Tree {
    fn new(label: &str) -> Self {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = base.join(format!("cli_{label}_{}_{unique}", std::process::id()));
        fs::remove_dir_all(&root).ok();
        fs::create_dir_all(root.join(".git")).unwrap();
        Self(root)
    }

    fn write(&self, relative: &str, contents: &[u8]) -> &Self {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
        self
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_neog"));
        command
            .current_dir(&self.0)
            .env_remove("RIPGREP_CONFIG_PATH")
            .env_remove("RIPGREP_THREADS")
            .args(args)
            // A readable stdin makes a search with no path read stdin instead of the tree, and
            // CI runners give the test process one.
            .stdin(Stdio::null());
        command
    }

    fn run(&self, args: &[&str]) -> Run {
        Self::finish(self.command(args))
    }

    /// Runs with `path` as the whole of `PATH`, which decides which `zstd` the search finds.
    fn run_with_path(&self, args: &[&str], path: &OsStr) -> Run {
        let mut command = self.command(args);
        command.env("PATH", path);
        Self::finish(command)
    }

    fn finish(mut command: Command) -> Run {
        let output = command.stdin(Stdio::null()).output().unwrap();
        Run {
            stdout: output.stdout,
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            code: output.status.code().unwrap(),
        }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

struct Run {
    stdout: Vec<u8>,
    stderr: String,
    code: i32,
}

impl Run {
    fn out(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

fn sample() -> Tree {
    let tree = Tree::new("sample");
    tree.write(
        "src/lib.rs",
        b"pub fn foo() -> u32 {\n    42\n}\n// foo bar baz\n",
    )
    .write("src/main.rs", b"fn main() {\n    let foo = 1;\n}\n")
    .write("docs/readme.md", b"Title\nfoo is here.\n")
    .write(".gitignore", b"target/\n*.log\n")
    .write("target/out.txt", b"build foo\n")
    .write("a.log", b"noise foo\n")
    .write(".hidden/h.txt", b"secret foo\n");
    tree
}

#[test]
fn lines_come_back_with_numbers_and_paths_in_sorted_order() {
    let run = sample().run(&["-n", "foo", "--sort", "path"]);
    assert_eq!(
        run.out(),
        "docs/readme.md:2:foo is here.\n\
         src/lib.rs:1:pub fn foo() -> u32 {\n\
         src/lib.rs:4:// foo bar baz\n\
         src/main.rs:2:    let foo = 1;\n"
    );
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
}

#[test]
fn exit_status_is_0_for_a_match_and_1_for_none() {
    let tree = sample();
    assert_eq!(tree.run(&["foo"]).code, 0);
    let none = tree.run(&["zzz-not-here"]);
    assert_eq!((none.code, none.out().as_str()), (1, ""));
}

#[test]
fn a_missing_file_makes_the_status_2_even_with_matches() {
    let tree = sample();
    let run = tree.run(&["foo", "src/lib.rs", "nonexistent"]);
    assert_eq!(
        run.out(),
        "src/lib.rs:pub fn foo() -> u32 {\nsrc/lib.rs:// foo bar baz\n"
    );
    assert_eq!(run.code, 2);
    assert_eq!(
        run.stderr,
        "neog: nonexistent: No such file or directory (os error 2)\n"
    );
}

#[test]
fn no_messages_hides_the_text_but_not_the_status() {
    let tree = sample();
    let run = tree.run(&["--no-messages", "foo", "src/lib.rs", "nonexistent"]);
    assert_eq!((run.code, run.stderr.as_str()), (2, ""));
    assert!(!run.stdout.is_empty());
}

#[test]
fn quiet_prints_nothing_and_a_match_outranks_errors() {
    let tree = sample();
    let run = tree.run(&["-q", "foo", "src/lib.rs", "nonexistent"]);
    assert_eq!((run.code, run.out().as_str()), (0, ""));
    assert_eq!(
        tree.run(&["-q", "zzz", "src/lib.rs", "nonexistent"]).code,
        2
    );
}

#[test]
fn a_bad_pattern_or_flag_or_type_is_a_status_2_error() {
    let tree = sample();
    let bad_regex = tree.run(&["("]);
    assert_eq!(bad_regex.code, 2);
    assert!(
        bad_regex.stderr.starts_with("neog: regex parse error:"),
        "{}",
        bad_regex.stderr
    );
    let bad_type = tree.run(&["-t", "nonsense", "foo"]);
    assert_eq!(bad_type.code, 2);
    assert_eq!(bad_type.stderr, "neog: unrecognized file type: nonsense\n");
    assert_eq!(tree.run(&["--no-such-flag", "foo"]).code, 2);
}

#[test]
fn files_lists_paths_and_exits_1_when_there_are_none() {
    let tree = sample();
    let run = tree.run(&["--files", "--sort", "path"]);
    assert_eq!(run.out(), "docs/readme.md\nsrc/lib.rs\nsrc/main.rs\n");
    assert_eq!(run.code, 0);
    let none = tree.run(&["--files", "-g", "*.nothing"]);
    assert_eq!((none.code, none.out().as_str()), (1, ""));
}

#[test]
fn type_list_prints_the_table() {
    let run = sample().run(&["--type-list"]);
    assert_eq!(run.code, 0);
    assert!(
        run.out().starts_with("ada: *.adb, *.ads\n"),
        "{}",
        run.out()
    );
    assert!(run.out().contains("\nrust: *.rs\n"));
}

#[test]
fn help_and_version_exit_0() {
    let tree = sample();
    let version = tree.run(&["--version"]);
    assert_eq!(version.code, 0);
    let first = format!(
        "neog {} (rg 16.0.0 compatible)\n",
        env!("CARGO_PKG_VERSION")
    );
    assert!(version.out().starts_with(&first));
    for flag in ["-h", "--help"] {
        let run = tree.run(&[flag]);
        assert_eq!(run.code, 0);
        assert!(run.out().contains("USAGE:"));
    }
}

#[test]
fn stdin_is_searched_when_asked_and_when_piped() {
    let tree = sample();
    let mut child = tree
        .command(&["-n", "foo"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"no\nfoo here\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "2:foo here\n");
    let mut dash = tree
        .command(&["foo", "-", "src/main.rs"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    dash.stdin.take().unwrap().write_all(b"foo\n").unwrap();
    let output = dash.wait_with_output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<stdin>:foo\nsrc/main.rs:    let foo = 1;\n"
    );
}

#[test]
fn stats_and_json_end_with_their_summary() {
    let tree = sample();
    let stats = tree.run(&["--stats", "foo", "src/lib.rs"]).out();
    assert!(
        stats.contains(
            "\n2 matches\n2 matched lines\n1 files contained matches\n1 files searched\n"
        )
    );
    let json = tree.run(&["--json", "foo", "src/lib.rs"]).out();
    let lines: Vec<&str> = json.lines().collect();
    assert!(lines[0].starts_with("{\"type\":\"begin\""));
    assert!(lines[lines.len() - 1].starts_with("{\"data\":{\"elapsed_total\""));
    assert!(lines[lines.len() - 1].ends_with("\"type\":\"summary\"}"));
}

#[test]
fn a_walk_that_searches_nothing_is_an_error() {
    let tree = sample();
    let run = tree.run(&["foo", "-g", "*.nothing"]);
    assert_eq!(run.code, 2);
    assert!(
        run.stderr.starts_with("neog: No files were searched"),
        "{}",
        run.stderr
    );
    let explicit = tree.run(&["foo", "-g", "*.nothing", "."]);
    assert_eq!(explicit.code, 1);
}

#[test]
fn files_without_match_decides_the_status_even_when_quiet() {
    let tree = sample();
    assert_eq!(
        tree.run(&["-q", "--files-without-match", "foo", "src/lib.rs"])
            .code,
        1
    );
    assert_eq!(
        tree.run(&["-q", "--files-without-match", "zzz", "src/lib.rs"])
            .code,
        0
    );
    assert_eq!(
        tree.run(&["--files-without-match", "zzz", "src/lib.rs"])
            .out(),
        "src/lib.rs\n"
    );
}

#[test]
fn replacement_resolves_named_groups() {
    let run = sample().run(&["-r", "<${word}>", "(?P<word>fo+)", "src/main.rs"]);
    assert_eq!(run.out(), "    let <foo> = 1;\n");
}

#[test]
fn ignore_flags_follow_rg() {
    let tree = sample();
    tree.write(".rgignore", b"docs/\n")
        .write(".git/info/exclude", b"excluded.txt\n")
        .write("excluded.txt", b"foo\n");
    let list = |flags: &[&str]| {
        let mut args = flags.to_vec();
        args.extend(["-l", "foo", "--sort", "path"]);
        tree.run(&args).out()
    };
    assert_eq!(list(&[]), "src/lib.rs\nsrc/main.rs\n");
    assert_eq!(
        list(&["--no-ignore-dot"]),
        "docs/readme.md\nsrc/lib.rs\nsrc/main.rs\n"
    );
    let vcs = "a.log\nexcluded.txt\nsrc/lib.rs\nsrc/main.rs\ntarget/out.txt\n";
    assert_eq!(list(&["--no-ignore-vcs"]), vcs);
    assert_eq!(
        list(&["--no-ignore-vcs", "--ignore-exclude"]),
        vcs,
        "vcs turns the exclude file off"
    );
    assert_eq!(
        list(&["--no-ignore-vcs", "--ignore-vcs"]),
        "src/lib.rs\nsrc/main.rs\n"
    );
}

#[test]
fn parallel_workers_never_interleave_the_output_of_one_file() {
    let tree = Tree::new("parallel");
    let line = "needle padding padding padding padding padding padding padding\n";
    let body = line.repeat(20_000);
    for file in 0..6 {
        tree.write(&format!("f{file}.txt"), body.as_bytes());
    }
    let run = tree.run(&["-j", "4", "needle"]);
    assert_eq!(run.code, 0);
    assert_eq!(run.stdout.len(), 6 * 20_000 * (line.len() + 6 + 1));
    let text = run.out();
    let mut names: Vec<&str> = text
        .lines()
        .map(|row| row.split(':').next().unwrap())
        .collect();
    names.dedup();
    assert_eq!(
        names.len(),
        6,
        "each file is one contiguous block: {names:?}"
    );
}

/// Many small files that each match, so each worker batches output across files.
fn small_files(tree: &Tree, count: usize, body: &str) {
    for file in 0..count {
        tree.write(&format!("d{}/f{file:04}.txt", file % 7), body.as_bytes());
    }
}

#[test]
fn batched_files_keep_the_context_separator_between_files_and_nowhere_else() {
    let tree = Tree::new("batch_sep");
    small_files(&tree, 600, "before\nneedle\nafter\nfar\nfar\n");
    let run = tree.run(&["-j", "4", "-C1", "needle"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    let text = run.out();
    assert!(!text.starts_with("--\n") && !text.ends_with("--\n"));
    let blocks: Vec<&str> = text.split("--\n").collect();
    assert_eq!(
        blocks.len(),
        600,
        "one separator between each pair of files"
    );
    for block in blocks {
        assert_eq!(block.lines().count(), 3, "{block:?}");
        let names: Vec<&str> = block
            .lines()
            .map(|row| &row[..row.find([':', '-']).unwrap()])
            .collect();
        assert!(names.iter().all(|name| *name == names[0]), "{block:?}");
    }
}

#[test]
fn batched_files_keep_the_heading_blank_line_between_files() {
    let tree = Tree::new("batch_heading");
    small_files(&tree, 600, "needle\n");
    let run = tree.run(&["-j", "4", "--heading", "needle"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    let text = run.out();
    assert!(!text.starts_with('\n') && !text.ends_with("\n\n"));
    let blocks: Vec<&str> = text.split("\n\n").collect();
    assert_eq!(blocks.len(), 600);
    for block in blocks {
        let rows: Vec<&str> = block.trim_end().lines().collect();
        assert!(rows[0].contains(".txt") && rows.len() == 2, "{block:?}");
        assert_eq!(rows[1], "needle");
    }
}

#[test]
fn a_large_file_streams_between_batched_small_files_without_a_split() {
    let tree = Tree::new("batch_stream");
    small_files(&tree, 800, "needle small\n");
    let line = "needle padding padding padding padding padding padding padding\n";
    for file in 0..3 {
        tree.write(&format!("big{file}.txt"), line.repeat(30_000).as_bytes());
    }
    let ordered = tree.run(&["-j", "1", "--sort", "path", "needle"]);
    let batched = tree.run(&["-j", "4", "needle"]);
    assert_eq!((batched.code, batched.stderr.as_str()), (0, ""));
    let mut want: Vec<&[u8]> = ordered
        .stdout
        .split_inclusive(|byte| *byte == b'\n')
        .collect();
    let mut got: Vec<&[u8]> = batched
        .stdout
        .split_inclusive(|byte| *byte == b'\n')
        .collect();
    want.sort_unstable();
    got.sort_unstable();
    assert!(want == got, "every line appears once");
    let text = batched.out();
    let mut names: Vec<&str> = text
        .lines()
        .map(|row| row.split(':').next().unwrap())
        .collect();
    names.dedup();
    assert_eq!(names.len(), 803, "each file is one contiguous block");
}

/// Files whose output is under and over what a worker holds before it takes the stdout lock, so
/// a run has to keep their lines together both ways.
fn files_around_the_hold_limit(tree: &Tree) -> usize {
    let hold =
        neog_common::limits::SINK_HOLD_BYTES.max(neog_common::limits::OUTPUT_BUFFER_CAPACITY);
    let line = "needle padding padding padding padding padding padding padding\n";
    let sizes = [hold + hold / 4, hold / 2, hold / 8, hold + hold / 8];
    for (index, size) in sizes.iter().enumerate() {
        let lines = size / (line.len() + 12);
        tree.write(&format!("big{index}.txt"), line.repeat(lines).as_bytes());
    }
    sizes.len()
}

#[test]
fn files_around_the_hold_limit_stay_contiguous_and_complete_at_j4() {
    let tree = Tree::new("hold_contiguous");
    let big = files_around_the_hold_limit(&tree);
    small_files(&tree, 300, "needle small\n");
    let ordered = tree.run(&["-j", "1", "--sort", "path", "needle"]);
    let run = tree.run(&["-j", "4", "needle"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    let split = |bytes: &[u8]| -> Vec<Vec<u8>> {
        let mut rows: Vec<Vec<u8>> = bytes
            .split_inclusive(|b| *b == b'\n')
            .map(<[u8]>::to_vec)
            .collect();
        rows.sort_unstable();
        rows
    };
    assert!(
        split(&run.stdout) == split(&ordered.stdout),
        "every line appears once"
    );
    let text = run.out();
    let mut names: Vec<&str> = text
        .lines()
        .map(|row| row.split(':').next().unwrap())
        .collect();
    names.dedup();
    assert_eq!(names.len(), 300 + big, "each file is one contiguous block");
}

#[test]
fn files_around_the_hold_limit_keep_the_heading_separators_at_j4() {
    let tree = Tree::new("hold_heading");
    let big = files_around_the_hold_limit(&tree);
    small_files(&tree, 100, "needle small\n");
    let run = tree.run(&["-j", "4", "--heading", "needle"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    let text = run.out();
    assert!(!text.starts_with('\n') && !text.ends_with("\n\n"));
    let blocks: Vec<&str> = text.split("\n\n").collect();
    assert_eq!(
        blocks.len(),
        100 + big,
        "one blank line between each pair of files"
    );
    for block in blocks {
        let (name, rows) = block.split_once('\n').unwrap();
        assert!(name.contains(".txt") && !name.contains(':'), "{name:?}");
        assert!(rows.lines().all(|row| row.starts_with("needle")));
    }
}

#[test]
fn a_pipe_that_closes_inside_a_batch_ends_the_run_quietly() {
    let tree = Tree::new("batch_pipe");
    small_files(&tree, 6_000, "needle\n");
    for args in [&["-j", "4", "-l", "needle"][..], &["-j", "4", "needle"]] {
        let mut child = tree
            .command(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut first = [0_u8; 4];
        stdout.read_exact(&mut first).unwrap();
        drop(stdout);
        let mut stderr = String::new();
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(0), "{args:?}");
        assert_eq!(stderr, "", "{args:?}");
    }
}

/// A tree of slow files, because `--pre` starts a process for each, where one file in
/// `every` matches. The `--pre` script logs each file it is given, so a test can count how many
/// files a run searched. Returns the arguments that make a run search the tree.
#[cfg(unix)]
fn slow_sparse_tree(tree: &Tree, files: usize, every: usize) -> Vec<String> {
    use std::os::unix::fs::PermissionsExt;
    for file in 0..files {
        let body: &[u8] = if file % every == 0 {
            b"needle\n"
        } else {
            b"hay\n"
        };
        tree.write(&format!("files/d{}/f{file:04}.txt", file % 7), body);
    }
    let log = tree.0.join("tools/searched.log");
    let script = format!(
        "#!/bin/sh\necho \"$1\" >> '{}'\ncat \"$1\"\n",
        log.display()
    );
    tree.write("tools/spy.sh", script.as_bytes());
    let spy = tree.0.join("tools/spy.sh");
    fs::set_permissions(&spy, fs::Permissions::from_mode(0o755)).unwrap();
    ["--pre", spy.to_str().unwrap(), "-j", "4"]
        .map(str::to_owned)
        .to_vec()
}

#[cfg(unix)]
#[test]
fn the_first_line_of_a_piped_parallel_run_arrives_while_it_runs_and_a_closed_pipe_stops_it() {
    let tree = Tree::new("early_pipe");
    let files = 1_200;
    let mut args = slow_sparse_tree(&tree, files, 20);
    args.extend(["-l", "needle", "files"].map(str::to_owned));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut child = tree.command(&args).stdout(Stdio::piped()).spawn().unwrap();
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut stdout, &mut first).unwrap();
    assert!(first.starts_with("files/"), "{first:?}");
    assert!(
        child.try_wait().unwrap().is_none(),
        "the first line came after the run was over"
    );
    drop(stdout);
    assert_eq!(child.wait().unwrap().code(), Some(0));
    let searched = fs::read_to_string(tree.0.join("tools/searched.log"))
        .unwrap()
        .lines()
        .count();
    assert!(
        searched < files / 2,
        "a closed pipe left {searched} of {files} files searched"
    );
}

/// Runs with stdout on `/dev/full`, where every write fails with `ENOSPC`.
#[cfg(target_os = "linux")]
fn run_to_a_full_disk(tree: &Tree, args: &[&str]) -> Run {
    let mut command = tree.command(args);
    command.stdout(
        fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap(),
    );
    let output = command.output().unwrap();
    Run {
        stdout: output.stdout,
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        code: output.status.code().unwrap(),
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_write_error_in_a_batching_run_is_reported_once_and_names_a_file() {
    let tree = Tree::new("full_batch");
    small_files(&tree, 60, "needle\n");
    // A few files whose output is too large to batch, written one at a time.
    for file in 0..6 {
        let body = "needle padding padding padding padding\n".repeat(2_000);
        tree.write(&format!("big{file}.txt"), body.as_bytes());
    }
    for args in [
        &["-j", "4", "-l", "needle"][..],
        &["-j", "4", "-C1", "needle"],
        &["-j", "4", "needle"],
    ] {
        let run = run_to_a_full_disk(&tree, args);
        assert_eq!(run.code, 2, "{args:?}");
        let lines: Vec<&str> = run.stderr.lines().collect();
        assert_eq!(lines.len(), 1, "{args:?}: {:?}", run.stderr);
        assert!(
            lines[0].starts_with("neog: ") && lines[0].contains(".txt: No space left on device"),
            "{args:?}: the message names a file: {:?}",
            run.stderr
        );
    }
}

#[test]
fn a_closed_pipe_stops_the_run_and_the_status_follows_what_matched() {
    let tree = Tree::new("pipe");
    let body = "needle in a haystack\n".repeat(200_000);
    tree.write("big.txt", body.as_bytes());
    for file in 0..4_000 {
        tree.write(&format!("many/file_with_a_long_name_{file:05}.txt"), b"x\n");
    }
    // `rg` writes while it searches with one worker, so the file whose output is lost has not
    // matched yet. With several workers it prints a finished file, so it has.
    let cases = [
        (vec!["-j", "1", "needle", "big.txt"], 1),
        (vec!["-j", "4", "needle", "."], 0),
        (vec!["--files"], 0),
    ];
    for (args, code) in cases {
        let mut child = tree.command(&args).stdout(Stdio::piped()).spawn().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut first = [0_u8; 4];
        stdout.read_exact(&mut first).unwrap();
        drop(stdout);
        assert_eq!(child.wait().unwrap().code(), Some(code), "{args:?}");
    }
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut child = Command::new("gzip")
        .arg("-c")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(data).unwrap();
    child.wait_with_output().unwrap().stdout
}

#[test]
fn search_zip_decompresses_by_extension_and_by_content() {
    let tree = Tree::new("zip");
    let packed = gzip(b"hello world\nbye\n");
    tree.write("a.gz", &packed)
        .write("b.txt", &packed)
        .write("plain.txt", b"hello plain\n");
    let run = tree.run(&["-z", "hello", "--sort", "path"]);
    assert_eq!(
        run.out(),
        "a.gz:hello world\nb.txt:hello world\nplain.txt:hello plain\n"
    );
    let raw = tree.run(&["hello", "a.gz"]);
    assert_eq!((raw.code, raw.out().as_str()), (1, ""));
}

#[test]
fn a_failing_decompressor_is_reported_with_its_standard_error() {
    let tree = Tree::new("zipfail");
    tree.write("bad.gz", b"not gzip data\n");
    let run = tree.run(&["-z", "hello", "bad.gz"]);
    assert_eq!(run.code, 2);
    let rule = "-".repeat(79);
    assert_eq!(
        run.stderr,
        format!("neog: bad.gz: \n{rule}\ngzip: bad.gz: not in gzip format\n{rule}\n")
    );
}

fn zstd(data: &[u8], checksum: bool) -> Vec<u8> {
    zstd_with(data, if checksum { &["--check"] } else { &[] })
}

fn zstd_with(data: &[u8], args: &[&str]) -> Vec<u8> {
    let mut child = Command::new("zstd")
        .args(["-q", "-c"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    // The tool writes while it reads, so a large input needs a writer of its own.
    let writer = std::thread::spawn({
        let data = data.to_vec();
        move || input.write_all(&data).unwrap()
    });
    let output = child.wait_with_output().unwrap().stdout;
    writer.join().unwrap();
    output
}

#[test]
fn search_zip_reads_every_frame_of_a_zstd_file() {
    let tree = Tree::new("zstframes");
    let mut packed = zstd(b"alpha needle\n", true);
    packed.extend(zstd(b"beta needle\n", true));
    tree.write("multi.zst", &packed);
    let run = tree.run(&["-z", "needle", "multi.zst"]);
    assert_eq!(run.out(), "alpha needle\nbeta needle\n");
    assert_eq!(run.code, 0);
}

#[test]
fn search_zip_reports_a_zstd_checksum_mismatch() {
    let tree = Tree::new("zstsum");
    let mut packed = zstd(b"alpha needle\n", true);
    *packed.last_mut().unwrap() ^= 1;
    tree.write("bad.zst", &packed);
    let run = tree.run(&["-z", "needle", "bad.zst"]);
    assert_eq!(run.code, 2);
    let rule = "-".repeat(79);
    assert_eq!(
        run.stderr,
        format!(
            "neog: bad.zst: \n{rule}\nbad.zst : Decoding error (36) : \
             Restored data doesn't match checksum\n{rule}\n"
        )
    );
}

/// A `PATH` whose `zstd` appends a line to `zstd.log` and then runs the real tool, so a test
/// can tell whether the search started the tool at all.
#[cfg(unix)]
fn spy_on_zstd(tree: &Tree) -> OsString {
    use std::os::unix::fs::PermissionsExt;
    let search = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&search)
        .map(|directory| directory.join("zstd"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let log = tree.0.join("zstd.log");
    let script = format!(
        "#!/bin/sh\necho started >> '{}'\nexec '{}' \"$@\"\n",
        log.display(),
        real.display()
    );
    tree.write("spy/zstd", script.as_bytes());
    let spy = tree.0.join("spy/zstd");
    fs::set_permissions(&spy, fs::Permissions::from_mode(0o755)).unwrap();
    let mut paths = vec![tree.0.join("spy")];
    paths.extend(std::env::split_paths(&search));
    std::env::join_paths(paths).unwrap()
}

/// How many times the spy `zstd` ran.
#[cfg(unix)]
fn zstd_starts(tree: &Tree) -> usize {
    fs::read_to_string(tree.0.join("zstd.log")).map_or(0, |log| log.lines().count())
}

/// A frame that names dictionary 7 and holds `alpha needle\n` in one raw block.
const DICTIONARY_FRAME: [u8; 23] = [
    0x28, 0xb5, 0x2f, 0xfd, 0x21, 0x07, 13, 0x69, 0, 0, b'a', b'l', b'p', b'h', b'a', b' ', b'n',
    b'e', b'e', b'd', b'l', b'e', b'\n',
];

fn framed_error(name: &str, message: &str) -> String {
    let rule = "-".repeat(79);
    format!("neog: {name}: \n{rule}\n{name} : {message}\n{rule}\n")
}

/// `zstd` calls a file with no frame truncated, and so does `rg`, so the tool words the error.
#[cfg(unix)]
#[test]
fn search_zip_reports_an_empty_zstd_file_like_the_tool() {
    let tree = Tree::new("zstempty");
    tree.write("empty.zst", b"");
    let path = spy_on_zstd(&tree);
    let run = tree.run_with_path(&["-z", "needle", "empty.zst"], &path);
    let rule = "-".repeat(79);
    let message =
        format!("neog: empty.zst: \n{rule}\nzstd: empty.zst: unexpected end of file\n{rule}\n");
    assert_eq!((run.out().as_str(), run.stderr, run.code), ("", message, 2));
    assert_eq!(zstd_starts(&tree), 1);
}

#[cfg(unix)]
#[test]
fn search_zip_skips_a_skippable_zstd_frame() {
    let tree = Tree::new("zstskip");
    let mut packed = zstd(b"alpha needle\n", true);
    packed.extend([0x5a, 0x2a, 0x4d, 0x18, 3, 0, 0, 0, b'n', b'e', b'e']);
    packed.extend(zstd(b"beta needle\n", true));
    tree.write("skip.zst", &packed);
    let path = spy_on_zstd(&tree);
    let run = tree.run_with_path(&["-z", "needle", "skip.zst"], &path);
    assert_eq!(run.out(), "alpha needle\nbeta needle\n");
    assert_eq!(run.code, 0);
    assert_eq!(zstd_starts(&tree), 0);
}

#[cfg(unix)]
#[test]
fn search_zip_sends_a_dictionary_zstd_file_to_the_tool() {
    let tree = Tree::new("zstdict");
    tree.write("dict.zst", &DICTIONARY_FRAME);
    let path = spy_on_zstd(&tree);
    let run = tree.run_with_path(&["-z", "needle", "dict.zst"], &path);
    assert_eq!(run.code, 2);
    assert_eq!(
        run.stderr,
        framed_error("dict.zst", "Decoding error (36) : Dictionary mismatch")
    );
    assert_eq!(zstd_starts(&tree), 1);
}

/// `zstd -d` stops at a window above its default 128 MiB, and so does `rg`, so the tool words
/// the error.
#[cfg(unix)]
#[test]
fn search_zip_sends_a_zstd_file_with_a_large_window_to_the_tool() {
    let tree = Tree::new("zstwindow");
    tree.write("wide.zst", &zstd_with(b"alpha needle\n", &["--long=28"]));
    let path = spy_on_zstd(&tree);
    let run = tree.run_with_path(&["-z", "needle", "wide.zst"], &path);
    assert_eq!((run.out().as_str(), run.code), ("", 2));
    assert!(run.stderr.contains("Window size larger than maximum"));
    assert_eq!(zstd_starts(&tree), 1);
}

/// Bytes that `zstd` stores as they are, with `needle` on three lines.
fn incompressible_text(bytes: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut text: Vec<u8> = (0..bytes)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            u8::try_from(state >> 56).unwrap()
        })
        .collect();
    for at in [100, bytes / 2, bytes - 200] {
        text[at..at + 8].copy_from_slice(b"\nneedle\n");
    }
    text
}

#[cfg(unix)]
#[test]
fn search_zip_sends_a_large_zstd_file_to_the_tool() {
    let tree = Tree::new("zstlarge");
    let text = incompressible_text(2 * 1024 * 1024);
    let packed = zstd(&text, true);
    assert!(packed.len() > 2 * 1024 * 1024 && text.len() <= 2 * 1024 * 1024);
    tree.write("large.zst", &packed);
    let path = spy_on_zstd(&tree);
    let run = tree.run_with_path(&["-z", "-a", "-c", "needle", "large.zst"], &path);
    assert_eq!((run.out().as_str(), run.code), ("3\n", 0));
    assert_eq!(zstd_starts(&tree), 1);
}

/// Lines of eight bytes, `bytes` in all.
fn needle_lines(bytes: usize) -> Vec<u8> {
    b"needle!\n".repeat(bytes / 8)
}

#[cfg(unix)]
#[test]
fn search_zip_decodes_a_zstd_file_of_the_largest_size_in_process() {
    let tree = Tree::new("zstedge");
    let text = needle_lines(2 * 1024 * 1024);
    tree.write("edge.zst", &zstd(&text, true));
    let path = spy_on_zstd(&tree);
    let run = tree.run_with_path(&["-z", "-c", "needle", "edge.zst"], &path);
    assert_eq!((run.out(), run.code), (format!("{}\n", text.len() / 8), 0));
    assert_eq!(zstd_starts(&tree), 0);
}

#[cfg(unix)]
#[test]
fn search_zip_sends_a_zstd_file_one_line_over_the_largest_size_to_the_tool() {
    let tree = Tree::new("zstover");
    let text = needle_lines(2 * 1024 * 1024 + 8);
    tree.write("over.zst", &zstd(&text, true));
    let path = spy_on_zstd(&tree);
    let run = tree.run_with_path(&["-z", "-c", "needle", "over.zst"], &path);
    assert_eq!((run.out(), run.code), (format!("{}\n", text.len() / 8), 0));
    assert_eq!(zstd_starts(&tree), 1);
}

#[cfg(unix)]
#[test]
fn search_zip_sends_a_zstd_file_with_a_large_decoded_size_to_the_tool() {
    let tree = Tree::new("zstcontent");
    let text = b"needle\n".repeat(500_000);
    let packed = zstd_with(&text, &["--stream-size=3500000"]);
    assert!(packed.len() < 80 * 1024);
    tree.write("repeat.zst", &packed);
    let path = spy_on_zstd(&tree);
    let run = tree.run_with_path(&["-z", "-c", "needle", "repeat.zst"], &path);
    assert_eq!((run.out().as_str(), run.code), ("500000\n", 0));
    assert_eq!(zstd_starts(&tree), 1);
}

/// A file from a pipe declares no size, so the search finds out only while it decodes.
#[cfg(unix)]
#[test]
fn search_zip_sends_a_zstd_file_that_decodes_to_a_large_size_to_the_tool() {
    let tree = Tree::new("zstundeclared");
    let packed = zstd(&b"needle\n".repeat(500_000), true);
    assert!(packed.len() < 80 * 1024);
    tree.write("repeat.zst", &packed);
    let path = spy_on_zstd(&tree);
    let run = tree.run_with_path(&["-z", "-c", "needle", "repeat.zst"], &path);
    assert_eq!((run.out().as_str(), run.code), ("500000\n", 0));
    assert_eq!(zstd_starts(&tree), 1);
}

#[cfg(unix)]
#[test]
fn search_zip_reports_a_corrupt_zstd_payload_like_the_tool() {
    let tree = Tree::new("zstpayload");
    let text: Vec<u8> = (0..200)
        .flat_map(|line| format!("needle {line} alpha beta gamma\n").into_bytes())
        .collect();
    let mut packed = zstd(&text, true);
    // A byte in the literals: the blocks still decode, so only the checksum notices.
    packed[40] ^= 1;
    tree.write("bad.zst", &packed);
    let path = spy_on_zstd(&tree);
    let run = tree.run_with_path(&["-z", "needle", "bad.zst"], &path);
    assert_eq!(run.code, 2);
    // `zstd` writes none of the frame it fails to verify, so no match is printed.
    assert_eq!(run.out(), "");
    let message = "Decoding error (36) : Restored data doesn't match checksum";
    assert_eq!(run.stderr, framed_error("bad.zst", message));
    assert_eq!(zstd_starts(&tree), 1);
}

#[cfg(unix)]
#[test]
fn search_zip_decodes_zstd_when_the_tool_is_missing() {
    let tree = Tree::new("zstnotool");
    let mut packed = zstd(b"alpha needle\n", true);
    packed.extend(zstd(b"beta needle\n", true));
    tree.write("multi.zst", &packed);
    tree.write("empty/keep", b"");
    let nowhere = tree.0.join("empty");
    let run = tree.run_with_path(&["-z", "needle", "multi.zst"], nowhere.as_os_str());
    assert_eq!(run.out(), "alpha needle\nbeta needle\n");
    assert_eq!(run.code, 0);
}

#[cfg(unix)]
#[test]
fn search_zip_searches_a_dictionary_zstd_file_as_it_is_when_the_tool_is_missing() {
    let tree = Tree::new("zstnotooldict");
    tree.write("dict.zst", &DICTIONARY_FRAME);
    tree.write("empty/keep", b"");
    let nowhere = tree.0.join("empty");
    let run = tree.run_with_path(&["-z", "-a", "needle", "dict.zst"], nowhere.as_os_str());
    assert_eq!((run.stdout, run.code), (DICTIONARY_FRAME.to_vec(), 0));
}

#[cfg(unix)]
#[test]
fn search_zip_reports_an_unreadable_gzip_file_like_the_tool() {
    use std::os::unix::fs::PermissionsExt;
    let tree = Tree::new("gzlocked");
    tree.write("locked.gz", &gzip(b"alpha needle\n"));
    let locked = tree.0.join("locked.gz");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&locked).is_ok() {
        eprintln!("running with privileges that ignore file modes; nothing to check");
        return;
    }
    let run = tree.run(&["-z", "needle", "locked.gz"]);
    assert_eq!(run.code, 2);
    let rule = "-".repeat(79);
    assert_eq!(
        run.stderr,
        format!("neog: locked.gz: \n{rule}\ngzip: locked.gz: Permission denied\n{rule}\n")
    );
}

/// Runs `-z needle name` on a FIFO that a writer fills once with `data`. A search that opens
/// the FIFO twice, once itself and once through the tool, waits for a second writer for ever,
/// so the run has a watchdog. Returns the run's stdout, stderr and status.
#[cfg(unix)]
fn zip_search_of_a_fifo(label: &str, name: &str, data: &[u8]) -> Run {
    use std::time::{Duration, Instant};
    let tree = Tree::new(label);
    let fifo = tree.0.join(name);
    let made = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(made.success());
    let writer = std::thread::spawn({
        let (fifo, data) = (fifo.clone(), data.to_vec());
        move || fs::write(fifo, data).ok()
    });
    let (out, err) = (tree.0.join("out.txt"), tree.0.join("err.txt"));
    let mut child = tree
        .command(&["-z", "needle", name])
        .stdout(fs::File::create(&out).unwrap())
        .stderr(fs::File::create(&err).unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            // Lets a decompressor that waits for a writer finish.
            drop(fs::OpenOptions::new().write(true).open(&fifo));
            panic!("the search of {name} did not finish");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    writer.join().unwrap();
    Run {
        stdout: fs::read(out).unwrap(),
        stderr: fs::read_to_string(err).unwrap(),
        code: status.code().unwrap(),
    }
}

/// `rg` starts the tool on a FIFO and shows what the tool says.
#[cfg(unix)]
#[test]
fn search_zip_of_a_fifo_with_trailing_bytes_goes_to_the_zstd_tool() {
    let mut data = zstd(b"alpha needle\n", true);
    data.extend_from_slice(b"garbage");
    let run = zip_search_of_a_fifo("zstfifo", "pipe.zst", &data);
    assert_eq!(run.out(), "alpha needle\n");
    let rule = "-".repeat(79);
    assert_eq!(
        run.stderr,
        format!("neog: pipe.zst: \n{rule}\nzstd: pipe.zst: unsupported format\n{rule}\n")
    );
    assert_eq!(run.code, 2);
}

#[cfg(unix)]
#[test]
fn search_zip_of_a_fifo_with_trailing_bytes_goes_to_the_gzip_tool() {
    let mut data = gzip(b"alpha needle\n");
    data.extend_from_slice(b"garbage");
    let run = zip_search_of_a_fifo("gzfifo", "pipe.gz", &data);
    assert_eq!(run.out(), "alpha needle\n");
    let rule = "-".repeat(79);
    let message = "gzip: pipe.gz: decompression OK, trailing garbage ignored";
    assert_eq!(
        run.stderr,
        format!("neog: pipe.gz: \n{rule}\n{message}\n{rule}\n")
    );
    assert_eq!(run.code, 2);
}

#[cfg(unix)]
#[test]
fn pre_runs_the_command_with_the_path_and_searches_its_output() {
    use std::os::unix::fs::PermissionsExt;
    let tree = Tree::new("pre");
    tree.write("upper.sh", b"#!/bin/sh\ntr a-z A-Z < \"$1\"\n")
        .write("data.txt", b"hello world\n")
        .write("data.skip", b"hello skip\n");
    fs::set_permissions(tree.0.join("upper.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    let run = tree.run(&["--pre", "./upper.sh", "HELLO", "data.txt"]);
    assert_eq!(run.out(), "HELLO WORLD\n");
    let globbed = tree.run(&[
        "--pre",
        "./upper.sh",
        "--pre-glob",
        "*.txt",
        "-i",
        "hello",
        "--sort",
        "path",
        "data.txt",
        "data.skip",
    ]);
    assert_eq!(
        globbed.out(),
        "data.txt:HELLO WORLD\ndata.skip:hello skip\n"
    );
    let missing = tree.run(&["--pre", "./nonexistent", "hello", "data.txt"]);
    assert_eq!(missing.code, 2);
    assert!(
        missing
            .stderr
            .contains("preprocessor command could not start"),
        "{}",
        missing.stderr
    );
}

#[cfg(unix)]
#[test]
fn an_unreadable_file_is_named_without_a_dot_prefix_and_makes_the_status_2() {
    use std::os::unix::fs::PermissionsExt;
    let tree = sample();
    tree.write("locked.txt", b"foo\n");
    let locked = tree.0.join("locked.txt");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&locked).is_ok() {
        eprintln!("running with privileges that ignore file modes; nothing to check");
        return;
    }
    let implicit = tree.run(&["-l", "foo", "--sort", "path"]);
    assert_eq!(implicit.out(), "docs/readme.md\nsrc/lib.rs\nsrc/main.rs\n");
    assert_eq!(
        implicit.stderr,
        "neog: locked.txt: Permission denied (os error 13)\n"
    );
    assert_eq!(implicit.code, 2);
    let quiet = tree.run(&["--no-messages", "-l", "foo", "locked.txt"]);
    assert_eq!((quiet.stderr.as_str(), quiet.code), ("", 2));
}

#[test]
fn files_are_separated_once_whatever_the_worker_count() {
    let tree = Tree::new("separators");
    for file in 0..8 {
        tree.write(&format!("f{file}.txt"), b"before\nneedle\nafter\n");
    }
    for threads in ["1", "2", "4"] {
        let context = tree.run(&["-j", threads, "-A1", "needle"]).out();
        assert_eq!(
            context.lines().filter(|line| *line == "--").count(),
            7,
            "-j{threads}"
        );
        let heading = tree.run(&["-j", threads, "--heading", "needle"]).out();
        assert_eq!(
            heading.lines().filter(|line| line.is_empty()).count(),
            7,
            "-j{threads}"
        );
        let plain = tree.run(&["-j", threads, "needle"]).out();
        assert_eq!(
            plain.lines().count(),
            8,
            "no separator without context or heading"
        );
    }
}

/// What `rg 16.0.0` prints for `-U 'foo\nbar'` over three regions of this file.
const BLOCKS: &[u8] = b"a\nfoo\nbar\nbaz\nfoo\nbar\nxfoo\nbar foo\nbar\n";

#[test]
fn a_multiline_match_counts_per_match_for_c_and_per_line_for_stats() {
    let tree = Tree::new("block_counts");
    tree.write("m.txt", BLOCKS);
    assert_eq!(tree.run(&["-U", "-c", "foo\\nbar", "m.txt"]).out(), "4\n");
    let both = tree
        .run(&["-U", "-c", "--stats", "foo\\nbar", "m.txt"])
        .out();
    assert!(
        both.starts_with("4\n\n4 matches\n7 matched lines\n"),
        "{both}"
    );
    tree.write("n.txt", b"foo foo\nfoo\nbar\n");
    assert_eq!(tree.run(&["-U", "-c", "foo", "n.txt"]).out(), "2\n");
}

#[test]
fn a_multiline_match_is_one_message_in_json_and_one_replacement() {
    let tree = Tree::new("block_json");
    tree.write("m.txt", b"a\nfoo\nbar\nb\n");
    let json = tree.run(&["-U", "--json", "foo\\nbar", "m.txt"]).out();
    assert_eq!(json.matches("\"type\":\"match\"").count(), 1, "{json}");
    assert!(
        json.contains("\"lines\":{\"text\":\"foo\\nbar\\n\"}"),
        "{json}"
    );
    let replaced = tree.run(&["-U", "-r", "<$0>", "foo\\nbar", "m.txt"]).out();
    assert_eq!(replaced, "<foo\nbar>\n");
}

#[test]
fn stats_count_printed_bytes_without_colour_and_with_the_binary_warning() {
    let tree = Tree::new("printed_bytes");
    tree.write("t.txt", b"foo bar\nbaz\n");
    let coloured = tree
        .run(&["--color", "always", "--stats", "foo", "t.txt"])
        .out();
    assert!(coloured.contains("\n8 bytes printed\n"), "{coloured:?}");
    tree.write("b.dat", b"foo\0bar\n");
    let binary = tree.run(&["--stats", "foo", "b.dat"]).out();
    let warning = "binary file matches (found \"\\0\" byte around offset 3)\n";
    assert!(binary.starts_with(warning), "{binary:?}");
    let expected = format!("\n{} bytes printed\n", warning.len());
    assert!(binary.contains(&expected), "{binary:?}");
}

#[test]
fn stdin_from_a_file_is_searched_in_the_reads_rg_makes() {
    let tree = Tree::new("stdin_windows");
    let mut data = Vec::new();
    while data.len() < 40_000 {
        data.extend_from_slice(b"foo before 00001\n");
    }
    data.extend_from_slice(b"\0\nfoo after\n");
    tree.write("in.bin", &data);
    let input = fs::File::open(tree.0.join("in.bin")).unwrap();
    let output = tree
        .command(&["foo"])
        .stdin(Stdio::from(input))
        .output()
        .unwrap();
    // `rg` takes 8 KiB from stdin first. Those lines print, then the next read holds the NUL
    // and only the binary warning follows.
    let first = 8177 + "binary file matches (found \"\\0\" byte around offset 40001)\n".len();
    assert_eq!(output.stdout.len(), first);
}

#[test]
fn crlf_keeps_the_terminator_of_an_lf_input_on_every_printed_line() {
    let tree = Tree::new("crlf_lf");
    tree.write("lf2.txt", b"xa\nya\nza\n");
    let run = tree.run(&["--crlf", "a", "lf2.txt"]);
    assert_eq!((run.out().as_str(), run.code), ("xa\nya\nza\n", 0));
    let run = tree.run(&["--crlf", "-c", "a", "lf2.txt"]);
    assert_eq!(run.out(), "3\r\n");
    tree.write("mixed.txt", b"xa\r\nya\nza\r\n");
    let run = tree.run(&["--crlf", "a", "mixed.txt"]);
    assert_eq!(run.out(), "xa\r\nya\nza\r\n");
}

#[test]
fn a_replacement_that_changes_the_line_count_of_a_block_prints_the_lines_it_has() {
    let tree = Tree::new("block_replace");
    tree.write("p.txt", b"foo1\nbar1\n")
        .write("q.txt", b"a\nb\nc\nd\n");
    let run = tree.run(&["-U", "foo1\\nbar", "-r", "X", "p.txt"]);
    assert_eq!((run.out().as_str(), run.code), ("X1\n", 0));
    let run = tree.run(&["-U", "a\\nb", "-r", "X", "-A1", "q.txt"]);
    assert_eq!(run.out(), "X\nc\n");
    let more = ["-U", "-n", "-b", "--column", "a\\nb", "-r", "X\nY", "q.txt"];
    assert_eq!(tree.run(&more).out(), "1:1:0:X\n2:1:2:Y\n");
    let colour = ["-U", "--color=always", "-n", "a\\nb", "-r", "X\nY", "q.txt"];
    let expected = "\x1b[0m\x1b[32m1\x1b[0m:\x1b[0m\x1b[1m\x1b[31mX\x1b[0m\n\
                    \x1b[0m\x1b[32m2\x1b[0m:\x1b[0m\x1b[1m\x1b[31mY\x1b[0m\n";
    assert_eq!(tree.run(&colour).out(), expected);
    let emptied = tree.run(&["-U", "a\\nb\\n", "-r", "", "q.txt"]);
    assert_eq!((emptied.out().as_str(), emptied.code), ("", 0));
    let vim = tree.run(&["-U", "--vimgrep", "a\\nb\\n", "-r", "", "q.txt"]);
    assert_eq!(vim.out(), "");
}

#[test]
fn count_with_only_matching_and_invert_counts_the_lines_that_do_not_match() {
    let tree = Tree::new("count_o_v");
    tree.write("q.txt", b"a\nb\nc\nd\n");
    for flags in [["-c", "-v", "-o"], ["-o", "-v", "-c"]] {
        let mut args = flags.to_vec();
        args.extend(["a", "q.txt"]);
        let run = tree.run(&args);
        assert_eq!((run.out().as_str(), run.code), ("3\n", 0), "{flags:?}");
    }
    let run = tree.run(&["--count-matches", "-v", "-o", "a", "q.txt"]);
    assert_eq!(run.out(), "3\n");
}

#[test]
fn json_replacement_fills_in_capture_groups() {
    let tree = Tree::new("json_captures");
    tree.write("m.txt", b"foo1\nbar1\n");
    let numbered = tree
        .run(&["--json", "-r", "<$1>", "(foo)\\d", "m.txt"])
        .out();
    assert!(
        numbered.contains("\"replacement\":{\"text\":\"<foo>\"}"),
        "{numbered}"
    );
    let named = tree
        .run(&["--json", "-r", "<${w}>", "(?P<w>bar)\\d", "m.txt"])
        .out();
    assert!(
        named.contains("\"replacement\":{\"text\":\"<bar>\"}"),
        "{named}"
    );
}

#[test]
fn quiet_with_stats_searches_every_file() {
    let tree = Tree::new("quiet_stats");
    tree.write("f1", b"a\n").write("f2", b"a\n");
    let run = tree.run(&["-j1", "-q", "--stats", "a", "f1", "f2"]);
    let head = "\n2 matches\n2 matched lines\n2 files contained matches\n2 files searched\n\
                0 bytes printed\n4 bytes searched\n";
    assert!(run.out().starts_with(head), "{}", run.out());
    assert_eq!(run.code, 0);
    let quick = tree.run(&["-j1", "-q", "a", "f1", "f2"]);
    assert_eq!((quick.out().as_str(), quick.code), ("", 0));
}

#[test]
fn multiline_only_matching_drops_empty_matches_that_the_line_path_prints() {
    let tree = Tree::new("block_empty");
    tree.write("m.txt", b"a\n\nb\n");
    for pattern in ["^$", "$"] {
        let run = tree.run(&["-U", "-o", pattern, "m.txt"]);
        assert_eq!((run.out().as_str(), run.code), ("", 0), "{pattern}");
    }
    // A pattern without an anchor that cannot span lines takes the line path, as in `rg`.
    assert_eq!(tree.run(&["-U", "-o", "a*", "m.txt"]).out(), "a\n\n\n\n");
    assert_eq!(tree.run(&["-o", "^$", "m.txt"]).out(), "\n");
}
