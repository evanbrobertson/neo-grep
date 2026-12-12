//! The exit status of a run, from `rg 16.0.0`'s matrix.

use neog_common::ErrorSink;

/// Everything the status depends on.
#[derive(Debug, Clone, Copy)]
pub struct Outcome {
    /// At least one file matched (or, under `--files`, was listed).
    pub matched: bool,
    /// `-q`: the first match ends the run with success, whatever else went wrong.
    pub quiet: bool,
}

pub const EXIT_MATCH: u8 = 0;
pub const EXIT_NO_MATCH: u8 = 1;
pub const EXIT_ERROR: u8 = 2;

/// 0 for a match, 1 for none, and 2 for any error that a quiet match does not outrank.
///
/// `--no-messages` hides the text of an error but not the error, so the status is still 2. A
/// closed stdout is not an error: the search stops and the status says what matched so far.
pub fn exit_code(outcome: Outcome, errors: &ErrorSink) -> u8 {
    let code = if errors.has_fatal_error() {
        EXIT_ERROR
    } else if outcome.matched && outcome.quiet {
        EXIT_MATCH
    } else if errors.has_error() {
        EXIT_ERROR
    } else if outcome.matched {
        EXIT_MATCH
    } else {
        EXIT_NO_MATCH
    };
    assert!(code <= EXIT_ERROR);
    assert!(code != EXIT_NO_MATCH || !outcome.matched);
    code
}

#[cfg(test)]
mod tests {
    use neog_common::{Diagnostic, Severity};

    use super::*;

    fn code(matched: bool, quiet: bool, severity: Option<Severity>) -> u8 {
        let errors = ErrorSink::with_writer(true, Box::new(Vec::new()));
        if let Some(severity) = severity {
            errors.report(&Diagnostic::new(severity, "problem"));
        }
        exit_code(Outcome { matched, quiet }, &errors)
    }

    #[test]
    fn the_matrix_follows_rg() {
        assert_eq!(code(true, false, None), 0);
        assert_eq!(code(false, false, None), 1);
        assert_eq!(code(true, false, Some(Severity::NonFatal)), 2);
        assert_eq!(code(false, false, Some(Severity::NonFatal)), 2);
        assert_eq!(code(true, true, Some(Severity::NonFatal)), 0);
        assert_eq!(code(false, true, Some(Severity::NonFatal)), 2);
        assert_eq!(code(true, false, Some(Severity::Warning)), 0);
        assert_eq!(code(false, false, Some(Severity::Fatal)), 2);
        assert_eq!(code(true, true, Some(Severity::Fatal)), 2);
    }
}
