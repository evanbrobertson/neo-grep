//! The error a bad command line produces.

use std::fmt;

/// A command-line mistake. The binary prints it as a fatal diagnostic and exits with 2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// What went wrong, without the program name.
    pub message: String,
}

impl ParseError {
    /// An error with the given message.
    pub fn new(message: impl Into<String>) -> Self {
        let message = message.into();
        assert!(!message.is_empty(), "an error says what went wrong");
        assert!(!message.ends_with('\n'), "the sink adds the newline");
        Self { message }
    }

    /// A flag whose value could not be used: `error parsing flag --max-count: ...`.
    pub(crate) fn bad_value(flag: &str, detail: &str) -> Self {
        assert!(flag.starts_with('-'), "a flag name starts with a dash");
        assert!(
            !detail.is_empty(),
            "the detail says what is wrong with the value"
        );
        Self::new(format!("error parsing flag {flag}: {detail}"))
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ParseError {}
