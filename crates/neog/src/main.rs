//! The `neog` binary: parses the command line and wires the library crates together.
//!
//! The flow is `neog_flags` -> `neog_walk` -> `neog_search` -> `neog_printer`. Each worker
//! thread owns its buffers and printer; the exit status follows `rg 16.0.0`.

#![forbid(unsafe_code)]

mod exit;
mod external;
mod files;
mod help;
mod modes;
mod observed;
mod search;
mod sink;
mod sorted_par;
mod worker;

use std::ffi::OsString;
use std::process::ExitCode;
use std::time::Instant;

use neog_common::{Diagnostic, ErrorSink, Severity};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// True when `--no-messages` is the last of it and `--messages` on the command line, so a
/// warning raised while parsing (such as an unreadable config file) can be silenced.
fn silences_messages(args: &[OsString]) -> bool {
    let mut silent = false;
    for arg in args.iter().take_while(|arg| *arg != "--") {
        if arg == "--no-messages" {
            silent = true;
        } else if arg == "--messages" {
            silent = false;
        }
    }
    silent
}

fn main() -> ExitCode {
    let started = Instant::now();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let parse_errors = ErrorSink::new(silences_messages(&args));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_last_message_flag_before_the_double_dash_wins() {
        assert!(silences_messages(&args(&["--no-messages", "x"])));
        assert!(!silences_messages(&args(&[
            "--no-messages",
            "--messages",
            "x"
        ])));
        assert!(!silences_messages(&args(&["x", "--", "--no-messages"])));
        assert!(!silences_messages(&args(&["x"])));
    }
}
