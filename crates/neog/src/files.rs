//! `--files`: print the paths the walk would search.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use neog_common::{CachePadded, ErrorSink, SearchTarget, WalkControl};
use neog_flags::ParsedArgs;
use neog_printer::FilesPrinter;

use crate::exit::{Outcome, exit_code};
use crate::sink::{StdoutWriter, drain, lock, open_stdout};

/// Entries gather in a worker's buffer until it holds this many bytes.
const FLUSH_BYTES: usize = 32 * 1024;

struct Shared {
    stdout: Mutex<StdoutWriter>,
    found: CachePadded<AtomicBool>,
    broken_pipe: CachePadded<AtomicBool>,
}

struct Lister<'a> {
    shared: &'a Shared,
    printer: FilesPrinter,
    buffer: Vec<u8>,
}

impl Lister<'_> {
    fn visit(&mut self, target: &SearchTarget<'_>) -> WalkControl {
        let Some(path) = target.path else {
            return WalkControl::Continue;
        };
        if self.shared.broken_pipe.load(Ordering::Relaxed) {
            return WalkControl::Quit;
        }
        self.printer.write_entry(path, &mut self.buffer);
        self.shared.found.store(true, Ordering::Relaxed);
        if self.buffer.len() >= FLUSH_BYTES && !self.flush() {
            return WalkControl::Quit;
        }
        WalkControl::Continue
    }

    /// Writes the buffered entries. Returns false once stdout is closed.
    fn flush(&mut self) -> bool {
        let written = drain(&mut **lock(&self.shared.stdout), &mut self.buffer);
        if written.is_err() {
            self.shared.broken_pipe.store(true, Ordering::Relaxed);
        }
        written.is_ok()
    }
}

impl Drop for Lister<'_> {
    fn drop(&mut self) {
        if !self.buffer.is_empty() {
            self.flush();
        }
    }
}

/// Lists the files and returns the exit status.
pub fn run(parsed: &ParsedArgs, errors: &ErrorSink) -> u8 {
    let shared = Shared {
        stdout: Mutex::new(open_stdout()),
        found: CachePadded::new(AtomicBool::new(false)),
        broken_pipe: CachePadded::new(AtomicBool::new(false)),
    };
    assert!(parsed.walk.files_only);
    if !crate::search::report_missing_single_root(&parsed.walk, errors) {
        neog_walk::walk_parallel(
            &parsed.walk,
            errors,
            |_| Lister {
                shared: &shared,
                printer: FilesPrinter::new(&parsed.printer),
                buffer: Vec::with_capacity(FLUSH_BYTES * 2),
            },
            |lister, target| lister.visit(&target),
        );
    }
    let outcome = Outcome {
        matched: shared.found.load(Ordering::Relaxed),
        quiet: false,
        broken_pipe: shared.broken_pipe.load(Ordering::Relaxed),
    };
    exit_code(outcome, errors)
}
