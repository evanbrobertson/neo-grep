//! The real printer through the split search. The workers write the matching lines
//! themselves when the printer says that its output is a prefix, the line and a terminator,
//! so these tests run `Printer` over a file of 3 MiB with the split probe off and compare the
//! bytes with `rg --no-mmap`. A drift between the prefix the printer offers and what it writes
//! for one line shows here.

use std::ffi::OsString;
use std::path::Path;

use neog_common::{ErrorSink, PrinterSink, SearchTarget};
use neog_flags::{CliEnv, parse_args};
use neog_printer::Printer;
use neog_search::SearchRunner;

use crate::support::oracle::{available, run_rg_plain};
use crate::support::{Collector, scratch, worker};

const THREADS: usize = 6;

/// A needle on about one line in six, so every chunk has matches and the lines are short
/// enough that a chunk holds thousands.
fn lines(size: usize, terminator: impl Fn(usize) -> &'static [u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(size + 128);
    let mut index = 0_usize;
    while data.len() < size {
        let word = [
            "alpha",
            "beta needle",
            "gamma",
            "delta",
            "epsilon",
            "zeta needle gamma",
        ];
        data.extend_from_slice(word[index % word.len()].as_bytes());
        data.extend_from_slice(format!(" {index}").as_bytes());
        data.extend_from_slice(terminator(index));
        index += 1;
    }
    data
}

fn write(name: &str, data: &[u8]) -> std::path::PathBuf {
    let path = scratch("printer").join(name);
    std::fs::write(&path, data).expect("write the file");
    path
}

/// Searches `path` with the arguments `flags` and `needle` through the real printer on
/// `THREADS` threads, and returns the bytes written and whether the file was split.
fn neog(flags: &[&str], needle: &str, path: &Path) -> (Vec<u8>, bool, bool) {
    let mut args: Vec<OsString> = flags.iter().map(OsString::from).collect();
    args.extend(["-e", needle, "--"].map(OsString::from));
    args.push(path.as_os_str().to_owned());
    let env = CliEnv::default();
    let errors = ErrorSink::with_writer(false, Box::new(std::io::sink()));
    let parsed = parse_args(&args, &env, &errors).expect("the arguments parse");
    let (engine, mut context) = worker(&parsed.search);
    let mut runner = SearchRunner::new(&parsed.search, &engine).expect("runner");
    runner.set_file_threads(THREADS);
    runner.set_split_probe(false);
    let mut printer = Printer::new(&parsed.printer, &parsed.search);
    let direct = printer.plain_chunk_prefix().is_some();
    let mut collector = Collector::default();
    let target = SearchTarget::explicit(path);
    context
        .search_target(&runner, target, &mut printer, &mut collector)
        .expect("the search runs");
    (collector.written, runner.split_files() == 1, direct)
}

/// Requires `neog` and `rg` to write the same bytes for `flags`, and the file to be split.
/// Returns whether the workers could write the lines themselves.
fn agrees(flags: &[&str], needle: &str, path: &Path) -> bool {
    let (ours, split, direct) = neog(flags, needle, path);
    let mut rg_args = flags.to_vec();
    rg_args.extend(["-e", needle]);
    let theirs = run_rg_plain(&rg_args, path);
    let first = ours.iter().zip(&theirs).position(|(a, b)| a != b);
    assert!(
        ours == theirs,
        "{flags:?} {needle:?}: {} and {} bytes differ at {first:?}",
        ours.len(),
        theirs.len()
    );
    assert!(split, "{flags:?} {needle:?}: the file was not split");
    direct
}

#[test]
fn the_workers_write_the_lines_rg_writes() {
    if !available() {
        return;
    }
    let lf = write("lf.txt", &lines(3 << 20, |_| b"\n"));
    // A last line that matches and has no terminator, which the writer must end as the
    // printer does.
    let ending = |mut data: Vec<u8>| {
        data.extend_from_slice(b"last needle line");
        data
    };
    let unterminated = write("unterminated.txt", &ending(lines(3 << 20, |_| b"\n")));
    let mixed_unterminated = write(
        "mixed-unterminated.txt",
        &ending(lines(
            3 << 20,
            |index| {
                if index % 3 == 0 { b"\n" } else { b"\r\n" }
            },
        )),
    );
    let nul_unterminated = write("nul-unterminated.txt", &ending(lines(3 << 20, |_| b"\0")));
    let mixed = write(
        "mixed.txt",
        &lines(
            3 << 20,
            |index| if index % 3 == 0 { b"\n" } else { b"\r\n" },
        ),
    );
    let nul = write("nul.txt", &lines(3 << 20, |_| b"\0"));
    let mut direct = 0;
    let mut check = |flags: &[&str], path: &Path| {
        direct += usize::from(agrees(flags, "needle", path));
    };
    for path in [&lf, &unterminated] {
        check(&["-H"], path);
        check(&[], path);
        check(&["-H", "--field-match-separator="], path);
        check(&["-H", "--field-match-separator=::"], path);
        check(&["-H", "--path-separator=#"], path);
        check(&["-H", "-0"], path);
        check(&["-v", "-H"], path);
        check(&["-v"], path);
    }
    for path in [&mixed, &mixed_unterminated] {
        check(&["-H"], path);
        check(&["-H", "--crlf"], path);
        check(&["-H", "--crlf", "-v"], path);
    }
    for path in [&nul, &nul_unterminated] {
        check(&["--null-data", "-H"], path);
        check(&["--null-data", "-H", "-v"], path);
    }
    assert!(
        direct == 24,
        "{direct} runs let the workers write the lines"
    );
}
