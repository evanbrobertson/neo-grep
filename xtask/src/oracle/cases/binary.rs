//! Encodings, BOMs, and binary-file handling at the 64 KiB detection boundaries.

use super::{Case, Need, batch};
use crate::oracle::fixtures::content::nul_file;

/// The NUL fixtures and their offsets.
const NUL_FILES: [(&str, usize); 5] = [
    ("nul0", 0),
    ("nul100", 100),
    ("nul40k", 40 * 1024),
    ("nul70k", 70 * 1024),
    ("nul150k", 150 * 1024),
];

fn encodings() -> Vec<Case> {
    batch(
        "encoding",
        &[
            &["^foo", "enc/bom8.txt"],
            &["-E", "none", "^foo", "enc/bom8.txt"],
            &["--no-encoding", "^foo", "enc/bom8.txt"],
            &["-b", "foo", "enc/bom8.txt"],
            &["-o", "^foo", "enc/bom8.txt"],
            &["-c", "foo", "enc/bom8.txt"],
            &["foo", "enc/utf16le.txt"],
            &["foo", "enc/utf16be.txt"],
            &["-n", "foo", "enc/utf16le.txt"],
            &["-b", "foo", "enc/utf16be.txt"],
            &["-o", "caf.", "enc/utf16le.txt"],
            &["^foo", "enc/utf16le.txt"],
            &["-E", "none", "foo", "enc/utf16le.txt"],
            &["-E", "none", "-a", "f.o", "enc/utf16le.txt"],
            &["-E", "utf-16le", "foo", "enc/utf16le.txt"],
            &["-E", "utf-16be", "foo", "enc/utf16be.txt"],
            &["-E", "latin1", "caf\u{e9}", "enc/latin1.txt"],
            &["-E", "latin1", "-o", "foo", "enc/latin1.txt"],
            &["-E", "iso-8859-1", "na\u{ef}ve", "enc/latin1.txt"],
            &["-E", "latin1", "-n", "foo", "enc/utf8.txt"],
            &["foo", "enc/latin1.txt"],
            &["-a", "foo", "enc/latin1.txt"],
            &["foo", "enc/invalid.txt"],
            &["-n", "foo", "enc/invalid.txt"],
            &["-o", "(?-u)foo \\xff", "enc/invalid.txt"],
            &["--json", "-E", "latin1", "foo", "enc/latin1.txt"],
        ],
    )
}

fn implicit_and_explicit() -> Vec<Case> {
    let mut cases = Vec::new();
    for (name, _) in NUL_FILES {
        let file = format!("{name}.dat");
        let path = format!("nul/{file}");
        let implicit = ["--sort", "path", "foo", "nul", "-g", &file];
        cases.push(Case::new("nul-implicit", &implicit).no_mmap());
        cases.push(Case::new("nul-explicit", &["foo", &path]).no_mmap());
        cases.push(Case::new("nul-explicit", &["-c", "foo", &path]).no_mmap());
        cases.push(Case::new("nul-explicit", &["-n", "-o", "foo", &path]).no_mmap());
        let counts = ["-c", "--sort", "path", "foo", "nul", "-g", &file];
        cases.push(Case::new("nul-implicit", &counts).no_mmap());
    }
    cases
}

fn binary_flags() -> Vec<Case> {
    let mut cases = Vec::new();
    for flag in ["-a", "--binary", "--text"] {
        cases.push(Case::new("nul-flag", &[flag, "--sort", "path", "-c", "foo", "nul"]).no_mmap());
        cases.push(Case::new("nul-flag", &[flag, "foo", "nul/nul100.dat"]).no_mmap());
        cases.push(Case::new("nul-flag", &[flag, "foo", "nul/nul70k.dat"]).no_mmap());
    }
    for args in [
        &["--sort", "path", "-c", "foo", "nul"][..],
        &["--sort", "path", "-l", "foo", "nul"],
        &["--sort", "path", "--count-matches", "foo", "nul"],
        &["--sort", "path", "--files-without-match", "foo", "nul"],
        &["--sort", "path", "-v", "-c", "foo", "nul"],
        &["--sort", "path", "-v", "zzz", "nul", "-g", "nul70k.dat"],
        &["--sort", "path", "-n", "foo", "nul", "-g", "nul70k.dat"],
        &["--sort", "path", "--json", "foo", "nul"],
        &["--sort", "path", "--stats", "foo", "nul"],
        &["--sort", "path", "-q", "foo", "nul"],
        &[
            "--sort",
            "path",
            "-A",
            "1",
            "foo",
            "nul",
            "-g",
            "nul150k.dat",
        ],
        &[
            "--sort",
            "path",
            "--no-messages",
            "foo",
            "nul",
            "-g",
            "nul150k.dat",
        ],
        &["--sort", "path", "--null-data", "-c", "foo", "nul"],
        &[
            "--sort",
            "path",
            "-U",
            "foo\\nlast",
            "nul",
            "-g",
            "nul100.dat",
        ],
        &["foo", "nul/only.dat"],
        &["--sort", "path", "foo", "nul/only.dat", "nul"],
    ] {
        cases.push(Case::new("nul-mode", args).no_mmap());
    }
    cases
}

/// Binary data with no line terminator, found by a walk and named on the command line.
fn nul_without_terminator() -> Vec<Case> {
    let mut cases = Vec::new();
    for args in [
        &["--sort", "path", "foo", "nulnt"][..],
        &["--sort", "path", "-c", "foo", "nulnt"],
        &["--sort", "path", "--stats", "foo", "nulnt"],
        &["--sort", "path", "--stats", "-v", "zzz", "nulnt"],
        &["--sort", "path", "--json", "foo", "nulnt"],
        &["--sort", "path", "-l", "foo", "nulnt"],
        &["--sort", "path", "-a", "-c", "foo", "nulnt"],
        &["--sort", "path", "--binary", "--stats", "foo", "nulnt"],
        &["--stats", "foo", "nulnt/zeros.dat"],
        &["foo", "nulnt/text_nul.dat"],
        &["--stats", "foo", "nulnt/line_nul.dat"],
    ] {
        cases.push(Case::new("nul-unterminated", args).no_mmap());
    }
    cases
}

/// Lines longer than `rg`'s buffer, with a NUL: how many lines come before the binary
/// message depends on how far `rg` has read, which grows with the line.
fn long_lines_with_nul() -> Vec<Case> {
    let mut cases = Vec::new();
    for file in ["longnul/mid.txt", "longnul/end.txt"] {
        for args in [
            &["-n", "needle"][..],
            &["-c", "needle"],
            &["-H", "-o", "needle"],
            &["-v", "-c", "needle"],
            &["-v", "-n", "[qwe]{300}"],
            &["--stats", "-c", "needle"],
            &["--stats", "-v", "needle"],
            &["--stats", "-n", "needle"],
            &["-a", "-c", "needle"],
        ] {
            let mut full = args.to_vec();
            full.push(file);
            cases.push(Case::new("nul-long-line", &full).no_mmap());
        }
        let walked = [
            "--sort",
            "path",
            "-n",
            "needle",
            "longnul",
            "-g",
            &file[8..],
        ];
        cases.push(Case::new("nul-long-line", &walked).no_mmap());
        let stats = [
            "--sort",
            "path",
            "--stats",
            "needle",
            "longnul",
            "-g",
            &file[8..],
        ];
        cases.push(Case::new("nul-long-line", &stats).no_mmap());
    }
    // `-v` stops at the first line it shows once NUL is known, and has read to the end of the
    // next line that matches, or of its buffer.
    for file in [
        "invnul/needles.txt",
        "invnul/plain.txt",
        "invnul/tail.txt",
        "invnul/first.txt",
    ] {
        for args in [
            &["--stats", "-v", "needle"][..],
            &["--stats", "-v", "-n", "needle"],
            &["--stats", "-v", "-A1", "needle"],
            &["--stats", "-v", "-m1", "needle"],
            &["--stats", "-v", "x"],
            &["-v", "-c", "needle"],
            &["--stats", "needle"],
        ] {
            let mut full = args.to_vec();
            full.push(file);
            cases.push(Case::new("nul-invert", &full).no_mmap());
        }
    }
    cases
}

fn stdin_binary() -> Vec<Case> {
    let mut cases = Vec::new();
    for (_, offset) in NUL_FILES {
        let bytes = nul_file(offset);
        cases.push(Case::new("nul-stdin", &["foo", "-"]).stdin(&bytes));
        cases.push(Case::new("nul-stdin", &["-c", "foo"]).stdin(&bytes));
        cases.push(Case::new("nul-stdin", &["-a", "-c", "foo"]).stdin(&bytes));
    }
    cases.push(Case::new("nul-stdin", &["--binary", "foo"]).stdin(&nul_file(100)));
    cases.push(Case::new("nul-stdin", &["--json", "foo"]).stdin(&nul_file(100)));
    cases.push(Case::new("nul-stdin", &["-v", "zzz"]).stdin(b"a\0b\nc\n"));
    cases.push(Case::new("nul-stdin", &["-o", "b"]).stdin(b"a\0b\nc\n"));
    cases
}

fn proc_version() -> Vec<Case> {
    let proc = Need::ProcVersion;
    vec![
        Case::new("proc", &["Linux", "/proc/version"]).need(proc),
        Case::new("proc", &["-c", "Linux", "/proc/version"]).need(proc),
        Case::new("proc", &["-n", "-o", "Linux", "/proc/version"]).need(proc),
        Case::new("proc", &["Linux", "/proc/version"])
            .no_mmap()
            .need(proc),
        Case::new("proc", &["--json", "-m1", "Linux", "/proc/version"]).need(proc),
    ]
}

pub fn cases() -> Vec<Case> {
    let mut cases = encodings();
    cases.extend(implicit_and_explicit());
    cases.extend(binary_flags());
    cases.extend(nul_without_terminator());
    cases.extend(long_lines_with_nul());
    cases.extend(stdin_binary());
    cases.extend(proc_version());
    cases
}
