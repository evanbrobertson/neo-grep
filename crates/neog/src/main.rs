//! The `neog` binary: parses the command line and wires the library crates together.
//!
//! The flow is `neog_flags` -> `neog_walk` -> `neog_search` -> `neog_printer`. Each worker
//! thread owns its buffers and printer; the exit status follows `rg 16.0.0`.

#![deny(unsafe_code)]

mod exit;
mod external;
mod files;
mod help;
mod modes;
mod search;
mod sink;
mod worker;

use std::process::ExitCode;
use std::time::Instant;

use neog_common::{Diagnostic, ErrorSink, Severity};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    let started = Instant::now();
    let parse_errors = ErrorSink::new(false);
    let parsed = match neog_flags::parse_from_env(&parse_errors) {
        Ok(parsed) => parsed,
        Err(error) => {
            parse_errors.report(&Diagnostic::new(Severity::Fatal, error.message));
            return ExitCode::from(exit::EXIT_ERROR);
        }
    };
    let errors = ErrorSink::new(parsed.printer.no_messages);
    ExitCode::from(modes::run(parsed, &errors, started))
}
