//! The run modes besides searching: help, version, and the type list.

use std::io::{self, Write};
use std::time::Instant;

use neog_common::{Diagnostic, ErrorSink, Severity};
use neog_flags::{ParsedArgs, RunMode};

use crate::exit::{EXIT_ERROR, EXIT_MATCH, EXIT_NO_MATCH};
use crate::sink::open_stdout;
use crate::{files, help, search};

/// Prints `text` to stdout. A closed pipe ends the run quietly.
fn print_text(text: &str, errors: &ErrorSink) -> u8 {
    let mut stdout = open_stdout();
    let written = stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush());
    match written {
        Ok(()) => EXIT_MATCH,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => EXIT_MATCH,
        Err(error) => {
            errors.report(&Diagnostic::new(Severity::Fatal, error.to_string()));
            EXIT_ERROR
        }
    }
}

fn type_list(parsed: &ParsedArgs, errors: &ErrorSink) -> u8 {
    match neog_ignore::format_type_list(&parsed.walk.types) {
        Ok(text) => print_text(&text, errors),
        Err(error) => {
            errors.report(&Diagnostic::new(Severity::Fatal, error.to_string()));
            EXIT_ERROR
        }
    }
}

/// Runs the mode the command line asked for and returns the exit status.
pub fn run(parsed: ParsedArgs, errors: &ErrorSink, started: Instant) -> u8 {
    let code = match parsed.mode {
        RunMode::HelpShort => print_text(help::SHORT, errors),
        RunMode::HelpLong => print_text(help::LONG, errors),
        RunMode::Version => print_text(&help::version(), errors),
        RunMode::Pcre2Version => {
            let code = print_text(help::PCRE2_UNAVAILABLE, errors);
            code.max(EXIT_NO_MATCH)
        }
        RunMode::TypeList => type_list(&parsed, errors),
        RunMode::Files => files::run(&parsed, errors),
        RunMode::Search => search::run(parsed, errors, started),
    };
    assert!(code <= EXIT_ERROR);
    code
}
