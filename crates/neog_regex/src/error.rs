//! The ways a pattern set can fail to compile, with the exact text `rg 16.0.0` prints.

use std::fmt;

/// Why `compile_engine` rejected a pattern set.
///
/// `Display` renders the message without the program-name prefix, so the binary prints
/// `rg: <message>` or `neog: <message>` itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// The regex syntax parser rejected the pattern. Holds the parser's own rendering.
    Syntax(String),
    /// The pattern can match the line terminator, which a line-oriented search forbids.
    LineTerminatorNotAllowed {
        /// The forbidden byte: `\n`, `\r` (under `--crlf`), or NUL (under `--null-data`).
        byte: u8,
    },
    /// The pattern needs the NUL byte, which binary detection makes impossible to match.
    NulByteBanned,
    /// The compiled program is over `--regex-size-limit` or the engine refused the pattern.
    Build(String),
    /// The request needs a feature this build does not have, such as PCRE2.
    Unsupported(&'static str),
}

const MULTILINE_HINT: &str = "Consider enabling multiline mode with the --multiline flag \
(or -U for short).\nWhen multiline mode is enabled, new line characters can be matched.";

const TEXT_MODE_HINT: &str = "Consider enabling text mode with the --text flag (or -a for \
short). Otherwise,\nbinary detection is enabled and matching a NUL byte is impossible.";

impl fmt::Display for CompileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(message) | Self::Build(message) => formatter.write_str(message),
            Self::LineTerminatorNotAllowed { byte } => {
                let literal: String = char::from(*byte).escape_debug().collect();
                write!(
                    formatter,
                    "the literal \"{literal}\" is not allowed in a regex\n\n{MULTILINE_HINT}"
                )
            }
            Self::NulByteBanned => write!(
                formatter,
                "pattern contains \"\\0\" but it is impossible to match\n\n{TEXT_MODE_HINT}"
            ),
            Self::Unsupported(what) => write!(formatter, "{what}"),
        }
    }
}

impl std::error::Error for CompileError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_terminator_message_matches_rg() {
        let text = CompileError::LineTerminatorNotAllowed { byte: b'\n' }.to_string();
        assert!(text.starts_with("the literal \"\\n\" is not allowed in a regex\n\n"));
        assert!(text.ends_with("new line characters can be matched."));
        let cr = CompileError::LineTerminatorNotAllowed { byte: b'\r' }.to_string();
        assert!(cr.contains("\"\\r\""));
        let nul = CompileError::LineTerminatorNotAllowed { byte: 0 }.to_string();
        assert!(nul.contains("\"\\0\""));
    }

    #[test]
    fn nul_message_matches_rg() {
        let text = CompileError::NulByteBanned.to_string();
        assert!(text.starts_with("pattern contains \"\\0\" but it is impossible to match"));
        assert!(text.contains("binary detection is enabled"));
    }
}
