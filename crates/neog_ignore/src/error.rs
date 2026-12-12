//! Errors from compiling globs, file types, and ignore sources.
//!
//! The message texts match `rg 16.0.0`, so the binary can print them verbatim.

use std::fmt;

/// Why one glob failed to compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlobErrorKind {
    /// A `[` with no closing `]`.
    UnclosedClass,
    /// A range such as `[z-a]` whose start is above its end.
    InvalidRange(char, char),
    /// A `}` with no `{`.
    UnopenedAlternates,
    /// A `{` with no `}`.
    UnclosedAlternates,
    /// A `\` at the end of the pattern.
    DanglingEscape,
    /// Brace groups multiply out to more alternatives than the compiler allows.
    TooManyAlternates,
}

impl fmt::Display for GlobErrorKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnclosedClass => formatter.write_str("unclosed character class; missing ']'"),
            Self::InvalidRange(start, end) => {
                write!(formatter, "invalid range; '{start}' > '{end}'")
            }
            Self::UnopenedAlternates => formatter
                .write_str("unopened alternate group; missing '{' (maybe escape '}' with '[}]'?)"),
            Self::UnclosedAlternates => formatter
                .write_str("unclosed alternate group; missing '}' (maybe escape '{' with '[{]'?)"),
            Self::DanglingEscape => formatter.write_str("dangling '\\'"),
            Self::TooManyAlternates => formatter.write_str("too many alternate groups"),
        }
    }
}

/// A glob that does not compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobError {
    /// The pattern as the user wrote it.
    pub glob: String,
    /// What is wrong with it.
    pub kind: GlobErrorKind,
}

impl fmt::Display for GlobError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "error parsing glob '{}': {}",
            self.glob, self.kind
        )
    }
}

impl std::error::Error for GlobError {}

/// An error that stops the walk before it starts. Each one is a bad flag value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoreError {
    /// A `-g`, `--iglob`, `-G`, or type glob that does not compile.
    Glob(GlobError),
    /// A `--type-add` that is not `name:glob` or `name:include:a,b`.
    InvalidTypeDefinition,
    /// A `-t` or `-T` that names no known type.
    UnrecognizedType(String),
}

impl fmt::Display for IgnoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Glob(error) => error.fmt(formatter),
            Self::InvalidTypeDefinition => {
                formatter.write_str("invalid definition (format is type:glob, e.g., html:*.html)")
            }
            Self::UnrecognizedType(name) => write!(formatter, "unrecognized file type: {name}"),
        }
    }
}

impl std::error::Error for IgnoreError {}

impl From<GlobError> for IgnoreError {
    fn from(error: GlobError) -> Self {
        Self::Glob(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_match_ripgrep() {
        let error = GlobError {
            glob: "[".to_owned(),
            kind: GlobErrorKind::UnclosedClass,
        };
        assert_eq!(
            error.to_string(),
            "error parsing glob '[': unclosed character class; missing ']'"
        );
        let range = GlobErrorKind::InvalidRange('z', 'a');
        assert_eq!(range.to_string(), "invalid range; 'z' > 'a'");
        assert_eq!(GlobErrorKind::DanglingEscape.to_string(), "dangling '\\'");
        let unknown = IgnoreError::UnrecognizedType("bogus".to_owned());
        assert_eq!(unknown.to_string(), "unrecognized file type: bogus");
        assert_eq!(
            IgnoreError::InvalidTypeDefinition.to_string(),
            "invalid definition (format is type:glob, e.g., html:*.html)"
        );
    }
}
