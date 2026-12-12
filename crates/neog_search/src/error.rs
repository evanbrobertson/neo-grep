//! Errors a file search can return.

use std::fmt;
use std::io;

/// Why a file search stopped without finishing.
#[derive(Debug)]
pub enum SearchError {
    /// The file could not be opened.
    Open(io::Error),
    /// A read failed. Matches found before the failure were already written.
    Read(io::Error),
    /// Writing output failed with something other than a closed pipe.
    Write(io::Error),
    /// The reader of the output went away. The run should stop and exit 0.
    BrokenPipe,
    /// `-E` named an encoding that `encoding_rs` does not know.
    UnknownEncoding(String),
    /// One line is longer than `MAX_LINE_BYTES`.
    LineTooLong,
}

impl SearchError {
    /// Sorts a write failure into `BrokenPipe` or `Write`.
    pub fn from_write(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::BrokenPipe {
            Self::BrokenPipe
        } else {
            Self::Write(error)
        }
    }

    /// True when the run should end quietly because stdout closed.
    pub fn is_broken_pipe(&self) -> bool {
        matches!(self, Self::BrokenPipe)
    }
}

impl fmt::Display for SearchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open(error) | Self::Read(error) | Self::Write(error) => error.fmt(formatter),
            Self::BrokenPipe => formatter.write_str("Broken pipe (os error 32)"),
            Self::UnknownEncoding(label) => write!(formatter, "unknown encoding: {label}"),
            Self::LineTooLong => formatter.write_str("line is too long to search"),
        }
    }
}

impl std::error::Error for SearchError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_pipe_is_separated_from_other_write_errors() {
        let pipe = SearchError::from_write(io::Error::from(io::ErrorKind::BrokenPipe));
        assert!(pipe.is_broken_pipe());
        let other = SearchError::from_write(io::Error::from(io::ErrorKind::PermissionDenied));
        assert!(!other.is_broken_pipe());
        assert!(matches!(other, SearchError::Write(_)));
    }

    #[test]
    fn messages_are_plain() {
        assert_eq!(
            SearchError::UnknownEncoding("x".to_owned()).to_string(),
            "unknown encoding: x"
        );
        assert_eq!(
            SearchError::LineTooLong.to_string(),
            "line is too long to search"
        );
    }
}
