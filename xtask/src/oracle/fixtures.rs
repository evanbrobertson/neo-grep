//! The deterministic fixture tree every case runs in. It lives in a temporary directory
//! that is removed, with its permissions restored first, when the `Fixture` is dropped.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

pub mod content;

use content::{
    FUZZ_FILES, LONG_LINE_BYTES, MANY_LINES, NulAt, SplitEndings, ZIP_NUL_OFFSETS,
    ZSTD_DICTIONARY_FRAME, ZSTD_SKIPPABLE_FRAME, fuzz_file, invalid_word_text, long_line_text,
    noisy_foo_lines, nul_file, parallel_file, split_text, utf8_text, utf16_text, wide_text,
    words_text, zip_nul_file,
};

/// Files that are made unreadable (mode 000) and the directory that is made untraversable.
const LOCKED_PATHS: [&str; 3] = [
    "perm/unreadable.txt",
    "perm/nomatch_unreadable.txt",
    "perm/denied_dir",
];

/// The compressors the `-z` cases use, with the extension each one writes.
const COMPRESSORS: [(&str, &str); 6] = [
    ("gzip", "gz"),
    ("bzip2", "bz2"),
    ("xz", "xz"),
    ("lz4", "lz4"),
    ("zstd", "zst"),
    ("brotli", "br"),
];

/// Makes the directory of each fixture of this process distinct.
static BUILDS: AtomicUsize = AtomicUsize::new(0);

/// A built fixture tree.
#[derive(Debug)]
pub struct Fixture {
    root: PathBuf,
    tools: Vec<&'static str>,
    locked_works: bool,
}

#[cfg(unix)]
fn make_link(target: &str, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn make_link(_target: &str, _link: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("symlinks need unix"))
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

fn tool_exists(name: &str) -> bool {
    Command::new(name)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

impl Fixture {
    fn put(&self, relative: &str, bytes: &[u8]) -> Result<(), String> {
        assert!(!relative.starts_with('/'), "fixture paths are relative");
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| format!("{relative}: {error}"))?;
        }
        fs::write(&path, bytes).map_err(|error| format!("{relative}: {error}"))
    }

    fn link(&self, relative: &str, target: &str) -> Result<(), String> {
        let path = self.root.join(relative);
        make_link(target, &path).map_err(|error| format!("{relative}: {error}"))
    }

    fn mode(&self, relative: &str, mode: u32) -> Result<(), String> {
        set_mode(&self.root.join(relative), mode).map_err(|error| format!("{relative}: {error}"))
    }

    /// The directory the cases run in.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether the external tool is on `PATH`.
    pub fn has_tool(&self, name: &str) -> bool {
        self.tools.contains(&name)
    }

    /// Whether mode 000 really makes a file unreadable (it does not for root).
    pub fn locked_files_work(&self) -> bool {
        self.locked_works
    }

    /// Builds the whole tree in a fresh temporary directory.
    pub fn build() -> Result<Self, String> {
        let serial = BUILDS.fetch_add(1, Ordering::Relaxed);
        let name = format!("neog-oracle-{}-{serial}", std::process::id());
        let root = std::env::temp_dir().join(name);
        if root.exists() {
            restore_and_remove(&root);
        }
        fs::create_dir_all(&root).map_err(|error| format!("{}: {error}", root.display()))?;
        let mut fixture = Self {
            root,
            tools: Vec::new(),
            locked_works: false,
        };
        fixture.populate()?;
        assert!(fixture.root.join("enc/utf8.txt").is_file());
        Ok(fixture)
    }

    fn populate(&mut self) -> Result<(), String> {
        self.build_encodings()?;
        self.build_nul_files()?;
        self.build_ignore_trees()?;
        self.build_links()?;
        self.build_limits()?;
        self.build_filter_tree()?;
        self.build_parallel_tree()?;
        self.build_inputs()?;
        self.build_compressed()?;
        self.build_permissions()?;
        self.build_regressions()
    }

    /// Small files for the cases that pin one bug each, in `fix/` and `zip/`.
    fn build_regressions(&self) -> Result<(), String> {
        self.put("fix/caps.txt", b"foo1 foo2\nbar1\nfoo3\nbaz\n")?;
        self.put("fix/nt.txt", b"a\nb")?;
        self.put("fix/nt3.txt", b"foo\nbar\nfoo")?;
        self.put("fix/m3.txt", b"a\nb\nc\n")?;
        self.put("fix/mv.txt", b"a\n\nb\nc\n")?;
        self.put("fix/crlf.txt", b"x y\r\nzz\r\nq\n")?;
        self.put(
            "fix/t1.txt",
            b"ab\ncd\nef\ngh\nij\nkl\nmn\nop\nqr\nst\nuv\n",
        )?;
        self.put("fix/r1.txt", b"a b\nc\n")?;
        self.put("fix/r2.txt", b"ab\nab\n")?;
        self.put("fix/r4.txt", b"a\nb\nc\nd\n")?;
        self.put("fix/adj.txt", b"foo1\nbar1\nfoo2\nbar2\n")?;
        self.put("fix/gap.txt", b"foo1\nbar1\n\nfoo2\nbar2\n")?;
        self.put("fix/e4.txt", b"a\n\n\nb\nc\nd\n")?;
        self.put("fix/anchor.txt", b"one\ntwo\nthree\0\nab\nfoo\n")?;
        self.put("fixz/zz.txt", b"foo1\nbar\0x\n")?;
        let mut binary = b"abcdefghi\n".repeat(3);
        binary.extend_from_slice(b"abcde\0\nqux\nafter qux\n");
        self.put("fix/bin36.dat", &binary)?;
        for offset in ZIP_NUL_OFFSETS {
            self.put(&format!("zip/n{offset:05}.dat"), &zip_nul_file(offset))?;
        }
        for index in 0..FUZZ_FILES {
            self.put(&format!("fuzz/f{index:02}.txt"), &fuzz_file(index))?;
        }
        Ok(())
    }

    fn build_encodings(&self) -> Result<(), String> {
        self.put("enc/utf8.txt", &utf8_text())?;
        self.put(
            "enc/invalid.txt",
            b"foo \xff\xfe bar\nvalid foo line\nfoo \xc3\x28 end\n",
        )?;
        let bom = [
            b"\xef\xbb\xbf".as_slice(),
            b"foo at start\nsecond foo\nbar\n",
        ]
        .concat();
        self.put("enc/bom8.txt", &bom)?;
        let text = "foo in utf16\nsecond line foo\nbar\ncaf\u{e9} foo\n";
        self.put("enc/utf16le.txt", &utf16_text(text, true))?;
        self.put("enc/utf16be.txt", &utf16_text(text, false))?;
        self.put("enc/latin1.txt", b"caf\xe9 foo\nna\xefve foo\nplain foo\n")?;
        self.put("enc/fold.txt", &wide_text())?;
        self.put("enc/words.txt", &words_text())?;
        self.put("enc/wordinv.txt", &invalid_word_text(false))?;
        self.put("enc/wordinv1.txt", &invalid_word_text(true))?;
        self.put(
            "enc/crlf.txt",
            b"foo one\r\nfoo two\nbar three\r\nfoo four\r\n\r\nend\n",
        )?;
        self.put("enc/nonl.txt", b"foo first\nfoo last no newline")?;
        self.put("enc/empty.txt", b"")?;
        self.put("enc/nomatch.txt", b"nothing to see\nmore text\n")?;
        self.put("enc/multiline.txt", b"start\nfoo\nbar\nend\nfoo bar\nbaz\n")?;
        self.put("enc/nulsep.txt", b"foo one\0bar two\0foo three\0")?;
        let lines: Vec<String> = (1..=40)
            .map(|index| match index {
                5 | 6 | 12 | 20 | 21 | 30 | 38 => format!("match {index}\n"),
                _ => format!("line {index}\n"),
            })
            .collect();
        self.put("ctx/ctx.txt", lines.concat().as_bytes())?;
        self.put(
            "ctx/ctx2.txt",
            b"one\ntwo\nmatch three\nfour\nfive\nsix\nseven\nmatch eight\nnine\n",
        )
    }

    fn build_nul_files(&self) -> Result<(), String> {
        for (name, offset) in [
            ("nul0", 0),
            ("nul100", 100),
            ("nul40k", 40 * 1024),
            ("nul70k", 70 * 1024),
            ("nul150k", 150 * 1024),
        ] {
            self.put(&format!("nul/{name}.dat"), &nul_file(offset))?;
        }
        self.put("nul/only.dat", b"binary\0foo\nfoo again\n")?;
        // Binary data with no line terminator for hundreds of KiB, so the search must decide
        // from a partial line.
        self.put("nulnt/zeros.dat", &vec![0; 700 * 1024])?;
        self.put("longnul/mid.txt", &long_line_text(NulAt::Middle))?;
        self.put("longnul/end.txt", &long_line_text(NulAt::NearEnd))?;
        // Short files whose NUL turns into a line end in the middle of lines that `-v` shows.
        self.put(
            "invnul/needles.txt",
            &[
                b"needle a\n".repeat(10),
                b"nee\0dle\n".to_vec(),
                b"needle b\n".repeat(10),
            ]
            .concat(),
        )?;
        self.put(
            "invnul/plain.txt",
            &[
                b"x a\n".repeat(10),
                b"xx\0xx\n".to_vec(),
                b"x b\n".repeat(10),
            ]
            .concat(),
        )?;
        self.put("invnul/tail.txt", b"foo\nbar\nba\0z")?;
        self.put("invnul/first.txt", b"x\0x\nfoo\nbar\n")?;
        let mut text = b"foo".to_vec();
        text.resize(300 * 1024, b'x');
        text.extend_from_slice(b"\0foo after");
        self.put("nulnt/text_nul.dat", &text)?;
        let mut lines = b"foo first\n".to_vec();
        lines.resize(lines.len() + 300 * 1024, b'x');
        lines.extend_from_slice(b"\0foo after\n");
        self.put("nulnt/line_nul.dat", &lines)
    }

    fn build_ignore_trees(&self) -> Result<(), String> {
        self.put("ign/.git/HEAD", b"ref: refs/heads/main\n")?;
        self.put("ign/.git/info/exclude", b"excluded_by_info.txt\n")?;
        let git = [
            "*.log",
            "build/",
            "/rootonly.txt",
            "foo/",
            "!foo/bar.txt",
            "!keep.log",
            "*.tmp",
            "!important.tmp",
            "shared.txt",
        ];
        self.put("ign/.gitignore", format!("{}\n", git.join("\n")).as_bytes())?;
        self.put("ign/.ignore", b"dot_ignored.txt\n!shared.txt\n")?;
        self.put("ign/.rgignore", b"rg_ignored.txt\n!dot_ignored.txt\n")?;
        self.put("ign/sub/.gitignore", b"*.dat\n!keep.dat\n")?;
        self.put("ign/rev/.gitignore", b"!x.dat\n*.dat\n")?;
        self.put("ign/inv/.gitignore", b"\xff\xfe.txt\nignored_inv.txt\n")?;
        self.put("wt/.git", b"gitdir: ../ign/.git/worktrees/wt\n")?;
        self.put("wt/.gitignore", b"wt_ignored.txt\n")?;
        for path in [
            "ign/visible.txt",
            "ign/app.log",
            "ign/keep.log",
            "ign/note.tmp",
            "ign/important.tmp",
            "ign/rootonly.txt",
            "ign/sub/rootonly.txt",
            "ign/build/out.txt",
            "ign/foo/bar.txt",
            "ign/foo/other.txt",
            "ign/sub/foo",
            "ign/dot_ignored.txt",
            "ign/rg_ignored.txt",
            "ign/shared.txt",
            "ign/excluded_by_info.txt",
            "ign/sub/a.dat",
            "ign/sub/keep.dat",
            "ign/rev/x.dat",
            "ign/inv/ignored_inv.txt",
            "ign/inv/seen.txt",
            "ign/.hidden.txt",
            "ign/.hiddendir/inside.txt",
            "wt/wt_ignored.txt",
            "wt/wt_seen.txt",
        ] {
            self.put(path, format!("foo in {path}\n").as_bytes())?;
        }
        Ok(())
    }

    fn build_links(&self) -> Result<(), String> {
        self.put("link/real.txt", b"foo in link real\n")?;
        self.link("link/broken", "missing_target")?;
        self.put("linkok/real.txt", b"foo in linkok real\n")?;
        self.put("linkok/sub/inner.txt", b"foo in linkok inner\n")?;
        self.link("linkok/valid", "real.txt")?;
        self.link("linkok/dirlink", "sub")?;
        self.put("linkign/.git/HEAD", b"ref: refs/heads/main\n")?;
        self.put("linkign/.gitignore", b"ignored_broken\n")?;
        self.put("linkign/real.txt", b"foo in linkign real\n")?;
        self.link("linkign/ignored_broken", "nowhere")?;
        self.put("loop/a.txt", b"foo in loop a\n")?;
        self.link("loop/self", ".")
    }

    fn build_limits(&self) -> Result<(), String> {
        let line = [
            b"foo bar baz qux ".repeat(LONG_LINE_BYTES / 16),
            b"\n".to_vec(),
        ]
        .concat();
        self.put("long/single.txt", &line)?;
        self.put("big/lf.txt", &split_text(SplitEndings::Lf))?;
        self.put("big/mixed.txt", &split_text(SplitEndings::Mixed))?;
        let big = [
            b"first line\n".to_vec(),
            vec![b'x'; 70_000],
            b"\nfoo target\nafter\n".to_vec(),
        ];
        self.put("long/before.txt", &big.concat())?;
        let many: Vec<String> = (1..=MANY_LINES)
            .map(|index| format!("foo line {index}\n"))
            .collect();
        self.put("many/many.txt", many.concat().as_bytes())?;
        self.put("pat/patterns.txt", b"foo\ncaf\n")?;
        self.put("pat/blank.txt", b"foo\n\n")?;
        self.put("pat/crlf.txt", b"foo\r\nbar\r\n")
    }

    fn build_filter_tree(&self) -> Result<(), String> {
        for (path, text) in [
            ("proj/src/main.rs", "fn main() { foo(); }\n"),
            ("proj/src/lib.rs", "pub fn foo() {}\n"),
            ("proj/scripts/run.py", "def foo(): pass\n"),
            ("proj/docs/readme.md", "# foo readme\n"),
            ("proj/docs/guide.markdown", "foo guide\n"),
            ("proj/web/app.js", "function foo() {}\n"),
            ("proj/web/style.css", ".foo { color: red; }\n"),
            ("proj/web/page.html", "<p>foo</p>\n"),
            ("proj/data/f1.txt", "foo data 1\n"),
            ("proj/data/f2.txt", "foo data 2\n"),
            ("proj/data/f10.txt", "foo data 10\n"),
            ("proj/data/UPPER.TXT", "foo upper\n"),
            ("proj/deep/a/b/c/d.txt", "foo deep\n"),
            ("proj/top.txt", "foo top\n"),
            ("proj/Makefile", "foo:\n\techo foo\n"),
            ("proj/.hidden/h.txt", "foo hidden dir\n"),
            ("proj/.hiddenfile", "foo hidden file\n"),
        ] {
            self.put(path, text.as_bytes())?;
        }
        self.put(
            "proj/big.txt",
            format!("foo big\n{}", "pad\n".repeat(2048)).as_bytes(),
        )
    }

    fn build_parallel_tree(&self) -> Result<(), String> {
        for index in 0..40_usize {
            let path = format!("par/d{}/f{index:02}.txt", index % 5);
            self.put(&path, &parallel_file(index, 30 + (index % 7) * 10))?;
        }
        for index in 0..3_usize {
            self.put(
                &format!("par/big{index}.txt"),
                &parallel_file(100 + index, 20_000),
            )?;
        }
        self.put("par/binary.dat", b"foo before\0foo after\n")
    }

    fn build_inputs(&self) -> Result<(), String> {
        self.put("lists/paths.txt", b"enc/utf8.txt\nenc/crlf.txt\n")?;
        self.put("lists/paths0.bin", b"enc/utf8.txt\0enc/nonl.txt\0")?;
        self.put("lists/mixed.txt", b"ctx\nenc/nonl.txt\n")?;
        self.put(
            "cfg/valid.rc",
            b"# comment\n\n--smart-case\n  -n  \n--max-columns=80\n",
        )?;
        self.put("cfg/bom.rc", b"\xef\xbb\xbf-n\n")?;
        self.put("cfg/bad.rc", b"--no-such-flag-xyz\n")?;
        self.put("cfg/threads.rc", b"--threads=1\n--sort=path\n")?;
        self.put("pre/upper.sh", b"#!/bin/sh\ntr a-z A-Z < \"$1\"\n")?;
        self.mode("pre/upper.sh", 0o755)?;
        self.put("pre/data.up", b"foo lower\nbar lower\n")?;
        self.put("pre/data.txt", b"foo plain\n")?;
        // Fail after the output, with and without a message on standard error.
        self.put("pre/fail-quiet.sh", b"#!/bin/sh\ncat \"$1\"\nexit 3\n")?;
        self.mode("pre/fail-quiet.sh", 0o755)?;
        self.put(
            "pre/fail-loud.sh",
            b"#!/bin/sh\ncat \"$1\"\necho oops >&2\nexit 3\n",
        )?;
        self.mode("pre/fail-loud.sh", 0o755)?;
        self.put("home/.config/keep", b"")
    }

    fn build_compressed(&mut self) -> Result<(), String> {
        let text: &[u8] = b"foo compressed line\nsecond bar\n";
        self.put("comp/plain.txt", text)?;
        for (tool, extension) in COMPRESSORS {
            if !tool_exists(tool) {
                continue;
            }
            self.tools.push(tool);
            let plain = self.root.join("comp/plain.txt");
            let output = Command::new(tool)
                .arg("-c")
                .arg(&plain)
                .stdin(Stdio::null())
                .output()
                .map_err(|error| format!("{tool}: {error}"))?;
            assert!(output.status.success(), "{tool} compresses a file");
            self.put(&format!("comp/data.txt.{extension}"), &output.stdout)?;
        }
        if self.has_tool("zstd") {
            self.build_zstd_edges()?;
        }
        Ok(())
    }

    /// `.zst` files that `neog` decodes in process only when it can, and hands to `zstd` when
    /// not: no data, only a skippable frame, trailing bytes, a skippable frame between two, a
    /// dictionary, a large window, a corrupt payload, and files above each size limit.
    fn build_zstd_edges(&mut self) -> Result<(), String> {
        // Under 8 KiB of output, so that `zstd` makes at most one write to standard output before
        // it reports trailing bytes: its output goes through stdio in blocks of 4 KiB, and the
        // message is written between the block and the rest. A search that quits at the first
        // match can close the pipe only after that block is out, so the message is always
        // written, whether the next write finds the pipe open (exit 1) or closed (`SIGPIPE`),
        // and `rg` and `neog` always report it. With two or more blocks before the message, a
        // reader that closes after the first one kills `zstd` before it has a message, and
        // the outcome depends on timing for `rg` too.
        let lines: Vec<u8> = (0..200)
            .flat_map(|line| format!("foo {line} alpha beta gamma\n").into_bytes())
            .collect();
        assert!(
            lines.len() < 8 * 1024,
            "one block of output before the message"
        );
        let frame = zstd_frame(&lines, &["--check"])?;
        let mut multi = zstd_frame(b"foo first\n", &["--check"])?;
        multi.extend_from_slice(&ZSTD_SKIPPABLE_FRAME);
        multi.extend(zstd_frame(b"foo second\n", &["--check"])?);
        let mut corrupt = frame.clone();
        // A byte in the literals: the blocks still decode, so only the checksum notices.
        corrupt[40] ^= 1;
        let mut trailing = frame.clone();
        trailing.extend_from_slice(b"junk");
        self.put("zst/empty.zst", b"")?;
        self.put("zst/skippable.zst", &ZSTD_SKIPPABLE_FRAME)?;
        self.put("zst/trailing.zst", &trailing)?;
        self.put("zst/plain.zst", &frame)?;
        self.put("zst/multi.zst", &multi)?;
        self.put("zst/dictionary.zst", &ZSTD_DICTIONARY_FRAME)?;
        self.put(
            "zst/window.zst",
            &zstd_frame(b"foo wide\n", &["--long=28"])?,
        )?;
        self.put("zst/payload.zst", &corrupt)?;
        self.put(
            "zst/big.zst",
            &zstd_frame(&noisy_foo_lines(3 * 1024 * 1024), &[])?,
        )?;
        self.put(
            "zst/repeat.zst",
            &zstd_frame(&b"foo\n".repeat(600_000), &[])?,
        )
    }

    fn build_permissions(&mut self) -> Result<(), String> {
        self.put("perm/ok.txt", b"foo ok\n")?;
        self.put("perm/unreadable.txt", b"foo secret\n")?;
        self.put("perm/nomatch_unreadable.txt", b"bar secret\n")?;
        self.put("perm/denied_dir/inner.txt", b"foo inner secret\n")?;
        for path in LOCKED_PATHS {
            self.mode(path, 0o000)?;
        }
        self.locked_works = fs::read(self.root.join("perm/unreadable.txt")).is_err();
        Ok(())
    }
}

/// `data` compressed by `zstd` from a pipe, so the frame does not declare a window that fits
/// the data.
fn zstd_frame(data: &[u8], args: &[&str]) -> Result<Vec<u8>, String> {
    let mut child = Command::new("zstd")
        .args(["-q", "-c"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| format!("zstd: {error}"))?;
    let mut input = child.stdin.take().ok_or("zstd has no standard input")?;
    let output = std::thread::scope(|scope| {
        scope.spawn(move || input.write_all(data));
        child.wait_with_output()
    });
    let output = output.map_err(|error| format!("zstd: {error}"))?;
    assert!(output.status.success(), "zstd compresses a pipe");
    Ok(output.stdout)
}

/// Restores the locked modes, then removes the tree.
fn restore_and_remove(root: &Path) {
    let mut restored = 0_usize;
    for path in LOCKED_PATHS {
        let mode = if path.ends_with("denied_dir") {
            0o755
        } else {
            0o644
        };
        // A path is missing when a build failed half way; removal below still runs.
        restored += usize::from(set_mode(&root.join(path), mode).is_ok());
    }
    assert!(restored <= LOCKED_PATHS.len());
    if fs::remove_dir_all(root).is_err() {
        eprintln!("oracle: could not remove {}", root.display());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        restore_and_remove(&self.root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_is_built_and_removed_on_drop() {
        let fixture = Fixture::build().unwrap();
        let root = fixture.root().to_path_buf();
        assert!(root.join("enc/utf8.txt").is_file());
        assert!(root.join("nul/nul150k.dat").is_file());
        assert!(root.join("ign/.git/HEAD").is_file());
        assert!(root.join("wt/.git").is_file());
        assert_eq!(
            fs::metadata(root.join("long/single.txt")).unwrap().len(),
            10 * 1024 * 1024 + 1
        );
        drop(fixture);
        assert!(!root.exists());
    }

    #[test]
    fn locked_files_are_restored_before_removal() {
        let fixture = Fixture::build().unwrap();
        let root = fixture.root().to_path_buf();
        assert_eq!(
            fixture.locked_files_work(),
            fs::read(root.join("perm/unreadable.txt")).is_err()
        );
        drop(fixture);
        assert!(!root.exists());
    }

    #[test]
    fn nul_files_hold_the_nul_at_the_stated_offset() {
        for offset in [0_usize, 100, 40 * 1024, 70 * 1024, 150 * 1024] {
            let bytes = nul_file(offset);
            assert_eq!(bytes.iter().position(|&byte| byte == 0), Some(offset));
            assert!(bytes.windows(3).any(|window| window == b"foo"));
        }
    }
}
