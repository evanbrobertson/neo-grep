//! Traversal, ignore rules, globs, types, path lists, symlinks, preprocessors, and
//! compressed files.

use super::{Case, Need, batch};

fn proj(args: &[&str]) -> Case {
    Case::new("proj", args).cwd("proj")
}

fn ignore_flags() -> Vec<Case> {
    let mut cases = Vec::new();
    for args in [
        &["--sort", "path", "foo"][..],
        &["--sort", "path", "foo", "."],
        &["--sort", "path", "-u", "foo"],
        &["--sort", "path", "-uu", "foo"],
        &["--sort", "path", "-uuu", "foo"],
        &["--sort", "path", "--hidden", "foo"],
        &["--sort", "path", "-.", "foo"],
        &["--sort", "path", "--no-hidden", "--hidden", "foo"],
        &["--sort", "path", "-g", "*.rs", "foo"],
        &["--sort", "path", "-g", "!*.rs", "foo"],
        &["--sort", "path", "-g", "*.rs", "-g", "!lib.rs", "foo"],
        &["--sort", "path", "-g", "**/web/*.js", "foo"],
        &["--sort", "path", "-g", "web/", "foo"],
        &["--sort", "path", "-g", "src", "foo"],
        &["--sort", "path", "-G", "*.md", "foo"],
        &["--sort", "path", "--glob-not", "web", "foo"],
        &["--sort", "path", "-g", "*.txt", "-G", "f1.txt", "foo"],
        &["--sort", "path", "--iglob", "*.TXT", "foo"],
        &["--sort", "path", "--iglob", "f[[:digit:]].txt", "foo"],
        &["--sort", "path", "--iglob", "*[[:upper:]].TXT", "foo"],
        &["--sort", "path", "--iglob", "f[!1].txt", "foo"],
        &[
            "--sort",
            "path",
            "--glob-case-insensitive",
            "-g",
            "*.TXT",
            "foo",
        ],
        &["--sort", "path", "-g", "*.{rs,py}", "foo"],
        &["--sort", "path", "-g", "f?.txt", "foo"],
        &["--sort", "path", "-g", "[", "foo"],
        &["--sort", "path", "--max-depth", "0", "foo"],
        &["--sort", "path", "--max-depth", "1", "foo"],
        &["--sort", "path", "--max-depth", "2", "foo"],
        &["--sort", "path", "-d", "1", "--hidden", "foo"],
        &["--sort", "path", "--max-filesize", "1K", "foo"],
        &["--sort", "path", "--max-filesize", "100", "foo"],
        &["--sort", "path", "--max-filesize", "1M", "foo"],
        &["--sort", "path", "--max-filesize", "1K", "foo", "big.txt"],
    ] {
        cases.push(proj(args));
    }
    cases
}

fn types() -> Vec<Case> {
    let mut cases = Vec::new();
    for args in [
        &["--sort", "path", "-t", "rust", "foo"][..],
        &["--sort", "path", "-t", "py", "-t", "js", "foo"],
        &["--sort", "path", "-T", "rust", "foo"],
        &["--sort", "path", "-t", "md", "foo"],
        &["--sort", "path", "-t", "make", "foo"],
        &["--sort", "path", "-t", "rust", "-T", "rust", "foo"],
        &[
            "--sort",
            "path",
            "--type-add",
            "web:*.{html,css}",
            "-t",
            "web",
            "foo",
        ],
        &[
            "--sort",
            "path",
            "--type-add",
            "src:include:rust,py",
            "-t",
            "src",
            "foo",
        ],
        &[
            "--sort",
            "path",
            "--type-clear",
            "rust",
            "-t",
            "rust",
            "foo",
        ],
        &[
            "--sort",
            "path",
            "--type-clear",
            "py",
            "--type-add",
            "py:*.js",
            "-t",
            "py",
            "foo",
        ],
        &["--sort", "path", "-t", "nosuchtype", "foo"],
        &["--sort", "path", "--type-add", "bad", "-t", "rust", "foo"],
        &["--sort", "path", "-t", "rust", "-g", "!lib.rs", "foo"],
        &["--type-list"],
        &["--type-add", "web:*.html", "--type-list"],
        &["--type-clear", "rust", "--type-list"],
        &["--files", "-t", "rust"],
        &["--files", "--sort", "path", "-T", "txt"],
    ] {
        cases.push(proj(args));
    }
    cases
}

fn listing() -> Vec<Case> {
    let mut cases = Vec::new();
    for args in [
        &["--files", "--sort", "path"][..],
        &["--files", "--sortr", "path"],
        &["--sortr", "path", "foo"],
        &["--files", "--sort", "path", "-g", "*.rs"],
        &["--files", "--sort", "path", "--hidden"],
        &["--files", "--sort", "path", "-0"],
        &["--files", "--sort", "path", "--max-depth", "1"],
        &["--files", "--sort", "path", "src", "web"],
        &["--files", "--sort", "path", "zzz"],
        &["--files", "foo"],
        &["--files", "--sort", "path", "-uuu"],
        &["--files", "--sort", "path", "--color=always"],
        &["--files-with-matches", "--sort", "path", "foo"],
        &["--files-without-match", "--sort", "path", "def"],
        &["-j", "1", "--files"],
        &["-j", "1", "foo"],
        &["-j", "1", "--sort", "path", "foo"],
    ] {
        cases.push(proj(args));
    }
    cases.push(proj(&["--files"]).env("RIPGREP_THREADS", "1"));
    cases.push(proj(&["foo"]).env("RIPGREP_THREADS", "1"));
    cases.push(proj(&["--sort", "path", "foo"]).env("RIPGREP_THREADS", "3"));
    cases.push(proj(&["--sort", "path", "foo"]).env("RIPGREP_THREADS", "1000"));
    cases.push(proj(&["--sort", "path", "foo"]).env("RIPGREP_THREADS", "0"));
    cases.push(proj(&["--sort", "path", "foo"]).env("RIPGREP_THREADS", "abc"));
    cases.push(proj(&["-j", "1", "--sort", "path", "foo"]).env("RIPGREP_THREADS", "8"));
    cases
}

fn path_lists() -> Vec<Case> {
    let list = b"enc/utf8.txt\nenc/nonl.txt\n";
    let mut cases = batch(
        "in",
        &[
            &["--in", "lists/paths.txt", "foo"],
            &["--in", "lists/paths.txt", "-n", "foo", "enc/nonl.txt"],
            &["--in0", "lists/paths0.bin", "foo"],
            &["--in", "lists/mixed.txt", "-c", "--sort", "path", "match"],
            &[
                "--in",
                "lists/paths.txt",
                "--in0",
                "lists/paths0.bin",
                "-c",
                "foo",
            ],
            &["--in", "lists/paths.txt", "--files"],
            &["--in", "lists/missing.txt", "foo"],
            &["--in", "lists/paths.txt", "-e", "foo", "-e", "bar"],
            &["--in", "lists/paths.txt", "-l", "foo"],
            &["--in", "lists/paths.txt", "--no-filename", "foo"],
        ],
    );
    cases.push(Case::new("in", &["--in", "-", "foo"]).stdin(list));
    cases.push(Case::new("in", &["--in", "-", "foo", "-"]).stdin(list));
    cases
        .push(Case::new("in", &["--in0", "-", "-c", "foo"]).stdin(b"enc/utf8.txt\0enc/crlf.txt\0"));
    cases.push(Case::new("in", &["--in", "-", "--files"]).stdin(list));
    cases.push(Case::new("in", &["-e", "foo", "--in", "-"]).stdin(list));
    cases.push(Case::new("in", &["--in", "-", "foo"]).stdin(b""));
    cases.push(Case::new("in", &["--in", "-", "foo"]).stdin(b"nonexistent.txt\nenc/utf8.txt"));
    cases
}

fn prefix_in_enc() -> Vec<Case> {
    let mut cases = Vec::new();
    for args in [
        &["--sort", "path", "foo", "./", "-g", "nonl.txt"][..],
        &["--sort", "path", "foo", ".", "-g", "crlf*"],
        &["--sort", "path", "foo", "./."],
        &["--files", "--sort", "path", "."],
        &["--files", "--sort", "path", "./", "-g", "nonl.txt"],
        &["--files", "--sort", "path", "././"],
    ] {
        cases.push(Case::new("prefix", args).cwd("enc"));
    }
    cases
}

fn prefix_stripping() -> Vec<Case> {
    let mut cases = prefix_in_enc();
    cases.extend(batch(
        "prefix",
        &[
            &["foo", "./enc/nonl.txt"],
            &["--sort", "path", "foo", "./enc"],
            &["--sort", "path", "foo", ".//enc"],
            &["foo", "././enc/nonl.txt"],
            &["foo", "enc/../enc/nonl.txt"],
            &["--files", "--sort", "path", "./enc"],
            &["--files", "--sort", "path", "./proj/src"],
            &["foo", "./enc/utf8.txt", "./enc/crlf.txt"],
            &["--sort", "path", "foo", "proj/src", "proj/web"],
            &["--sort", "path", "foo", "./proj/src", "proj/web"],
            &[
                "-c",
                "--sort",
                "path",
                "foo",
                "./enc/nonl.txt",
                "./enc/crlf.txt",
            ],
            &[
                "--sort",
                "path",
                "--heading",
                "-n",
                "foo",
                "./enc/nonl.txt",
                "./enc/crlf.txt",
            ],
        ],
    ));
    cases
}

fn ignore_trees() -> Vec<Case> {
    let mut cases = batch(
        "ignore",
        &[
            &["--sort", "path", "foo", "ign"],
            &["--sort", "path", "-u", "foo", "ign"],
            &["--sort", "path", "-uu", "foo", "ign"],
            &["--sort", "path", "-uuu", "foo", "ign"],
            &["--sort", "path", "--hidden", "foo", "ign"],
            &["--sort", "path", "--no-ignore", "foo", "ign"],
            &["--sort", "path", "--no-ignore-vcs", "foo", "ign"],
            &["--sort", "path", "--no-ignore-dot", "foo", "ign"],
            &["--sort", "path", "--no-ignore-exclude", "foo", "ign"],
            &["--sort", "path", "--no-ignore-parent", "foo", "ign"],
            &["--sort", "path", "--no-require-git", "foo", "ign"],
            &["--sort", "path", "--no-ignore", "--ignore", "foo", "ign"],
            &[
                "--sort",
                "path",
                "--ignore-file",
                "ign/sub/.gitignore",
                "foo",
                "ign",
            ],
            &[
                "--sort",
                "path",
                "--ignore-file",
                "lists/paths.txt",
                "foo",
                "enc",
            ],
            &["--sort", "path", "--files", "ign"],
            &["--sort", "path", "--files", "--hidden", "ign"],
            &["--sort", "path", "--files", "-uuu", "ign"],
            &["--sort", "path", "-g", "*.log", "foo", "ign"],
            &["--sort", "path", "-g", "!*.txt", "foo", "ign"],
            &["--sort", "path", "foo", "ign/.hidden.txt"],
            &["--sort", "path", "foo", "ign/app.log"],
            &["--sort", "path", "foo", "ign/foo"],
            &["--sort", "path", "foo", "ign/build", "ign/rev"],
            &["--sort", "path", "foo", "ign/inv"],
            &["--sort", "path", "foo", "ign/sub"],
            &["--sort", "path", "foo", "ign/rev"],
            &["--sort", "path", "foo", "wt"],
            &["--sort", "path", "-uu", "foo", "wt"],
            &["--sort", "path", "foo", "ign", "wt"],
            &["--sort", "path", "--files-with-matches", "foo", "ign"],
            &["--sort", "path", "--files-without-match", "foo", "ign"],
        ],
    );
    cases.push(Case::new("ignore", &["--sort", "path", "foo"]).cwd("ign"));
    cases.push(Case::new("ignore", &["--sort", "path", "foo"]).cwd("ign/sub"));
    cases.push(Case::new("ignore", &["--sort", "path", "foo"]).cwd("ign/rev"));
    cases.push(Case::new("ignore", &["--sort", "path", "foo", "."]).cwd("ign/inv"));
    cases.push(Case::new("ignore", &["--sort", "path", "foo"]).cwd("wt"));
    cases
        .push(Case::new("ignore", &["--sort", "path", "--no-ignore-parent", "foo"]).cwd("ign/sub"));
    cases.push(Case::new("ignore", &["--sort", "path", "--hidden", "foo", ".."]).cwd("ign/sub"));
    cases
}

fn symlinks() -> Vec<Case> {
    batch(
        "symlink",
        &[
            &["--sort", "path", "foo", "linkok"],
            &["--sort", "path", "-L", "foo", "linkok"],
            &["--sort", "path", "--follow", "-c", "foo", "linkok"],
            &["--sort", "path", "-L", "--files", "linkok"],
            &["--sort", "path", "--files", "linkok"],
            &["--sort", "path", "foo", "linkok/valid"],
            &["--sort", "path", "foo", "linkok/dirlink"],
            &["--sort", "path", "-L", "-l", "foo", "linkok/valid"],
            &["--sort", "path", "foo", "link"],
            &["--sort", "path", "-L", "foo", "link"],
            &["--sort", "path", "-L", "--no-messages", "foo", "link"],
            &["--sort", "path", "-L", "-q", "foo", "link"],
            &["--sort", "path", "foo", "linkign"],
            &["--sort", "path", "-L", "foo", "linkign"],
            &["--sort", "path", "-L", "--files", "linkign"],
            &["--sort", "path", "-L", "-uuu", "foo", "linkign"],
            &["--sort", "path", "foo", "loop"],
            &["--sort", "path", "-L", "foo", "loop"],
            &["--sort", "path", "-L", "--no-messages", "foo", "loop"],
            &["--sort", "path", "-L", "--files", "loop"],
            &["--sort", "path", "-L", "--max-depth", "3", "foo", "loop"],
            &["--sort", "path", "foo", "linkok/broken-missing"],
        ],
    )
}

/// A failed preprocessor is an error when its output is read to the end, with `<stderr is
/// empty>` for no message. A search that quits at the first match forgives a child that failed
/// silently, and reports one that wrote a message, without the failure prefix.
fn failing_preprocessors() -> Vec<Case> {
    let mut cases = Vec::new();
    for script in ["fail-quiet.sh", "fail-loud.sh"] {
        let pre = format!("@ROOT@/pre/{script}");
        for flags in [&[][..], &["-l"], &["-m1"]] {
            let mut args = vec!["--pre", &pre];
            args.extend(flags);
            args.extend(["foo", "pre/data.txt"]);
            cases.push(Case::new("pre", &args));
        }
    }
    cases
}

fn preprocessors() -> Vec<Case> {
    let pre = "@ROOT@/pre/upper.sh";
    batch(
        "pre",
        &[
            &["--pre", pre, "FOO", "pre", "--sort", "path"],
            &[
                "--pre",
                pre,
                "--pre-glob",
                "*.up",
                "FOO",
                "pre",
                "--sort",
                "path",
            ],
            &[
                "--pre",
                pre,
                "--pre-glob",
                "*.up",
                "foo",
                "pre",
                "--sort",
                "path",
            ],
            &["--pre", pre, "FOO", "pre/data.up"],
            &["--pre", pre, "-c", "FOO", "pre/data.up", "pre/data.txt"],
            &["--pre", pre, "-n", "-o", "LOWER", "pre/data.up"],
            &["--pre", pre, "--json", "FOO", "pre/data.up"],
            &[
                "--pre",
                pre,
                "--pre-glob",
                "*.nomatch",
                "foo",
                "pre/data.up",
            ],
            &["--pre", pre, "-l", "FOO", "pre", "--sort", "path"],
            &["--pre", "@ROOT@/pre/no-such-command", "foo", "pre/data.txt"],
            &["--pre", pre, "--no-pre", "foo", "pre/data.txt"],
            &["--pre", pre, "-z", "FOO", "pre/data.up"],
        ],
    )
}

/// The `.zst` files `neog` decodes itself or hands to `zstd`, one by one and as a tree. The
/// error of a corrupt or dictionary file is the error `zstd` words.
fn zstd_edges() -> Vec<Case> {
    let need = Need::Tool("zstd");
    let mut cases = Vec::new();
    for name in [
        "empty",
        "trailing",
        "plain",
        "multi",
        "dictionary",
        "window",
        "payload",
        "big",
        "repeat",
    ] {
        let path = format!("zst/{name}.zst");
        for flags in [&["-z"][..], &["-z", "-c"], &["-z", "-n", "-o", "fo+"]] {
            let mut args = flags.to_vec();
            args.extend(["foo", &path]);
            cases.push(Case::new("compressed", &args).need(need));
        }
    }
    cases.push(Case::new("compressed", &["--sort", "path", "-z", "-c", "foo", "zst"]).need(need));
    for path in [
        "zst/plain.zst",
        "zst/multi.zst",
        "zst/big.zst",
        "zst/trailing.zst",
        "zst/payload.zst",
    ] {
        cases.push(Case::new("compressed", &["-z", "-l", "foo", path]).need(need));
    }
    // `-l`, above, and these flags quit at the first match. The search still waits for the
    // tool, which reports the bytes after the frame and the damaged payload, so the file is an
    // error and not a match.
    for path in ["zst/trailing.zst", "zst/payload.zst", "zst/big.zst"] {
        for flag in ["-q", "-m1"] {
            cases.push(Case::new("compressed", &["-z", flag, "foo", path]).need(need));
        }
    }
    cases
}

fn compressed() -> Vec<Case> {
    let mut cases = Vec::new();
    for (tool, extension) in [
        ("gzip", "gz"),
        ("bzip2", "bz2"),
        ("xz", "xz"),
        ("lz4", "lz4"),
        ("zstd", "zst"),
        ("brotli", "br"),
    ] {
        let path = format!("comp/data.txt.{extension}");
        let need = Need::Tool(tool);
        cases.push(Case::new("compressed", &["-z", "foo", &path]).need(need));
        cases.push(Case::new("compressed", &["-z", "-c", "foo", &path]).need(need));
        cases.push(Case::new("compressed", &["foo", &path]).need(need));
        cases.push(
            Case::new("compressed", &["-a", "-c", "foo", &path])
                .need(need)
                .no_mmap(),
        );
    }
    cases.extend(zstd_edges());
    let gzip = Need::Tool("gzip");
    cases.push(Case::new("compressed", &["--sort", "path", "-z", "foo", "comp"]).need(gzip));
    cases.push(
        Case::new(
            "compressed",
            &["--sort", "path", "-z", "-n", "-o", "o+", "comp"],
        )
        .need(gzip),
    );
    cases.push(Case::new("compressed", &["-z", "--json", "foo", "comp/data.txt.gz"]).need(gzip));
    cases.push(
        Case::new(
            "compressed",
            &["-z", "--no-search-zip", "foo", "comp/data.txt.gz"],
        )
        .need(gzip),
    );
    cases.push(
        Case::new(
            "compressed",
            &["--search-zip", "-l", "foo", "comp/data.txt.gz"],
        )
        .need(gzip),
    );
    cases
}

pub fn cases() -> Vec<Case> {
    let mut cases = ignore_flags();
    cases.extend(types());
    cases.extend(listing());
    cases.extend(path_lists());
    cases.extend(prefix_stripping());
    cases.extend(ignore_trees());
    cases.extend(symlinks());
    cases.extend(preprocessors());
    cases.extend(failing_preprocessors());
    cases.extend(compressed());
    cases
}
