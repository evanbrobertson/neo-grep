//! `RIPGREP_CONFIG_PATH`: a file of arguments, one per line, that go before the command line.

use std::ffi::{OsStr, OsString};

use neog_common::{Diagnostic, ErrorSink, Severity};

use crate::values::os_from_bytes;

const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// The arguments in a config file's bytes.
///
/// A leading UTF-8 BOM is dropped. Each line is trimmed of ASCII whitespace, and an empty
/// line or one starting with `#` is skipped. Every other line is one literal argument.
pub(crate) fn parse_config_bytes(contents: &[u8]) -> Vec<OsString> {
    let body = contents.strip_prefix(UTF8_BOM).unwrap_or(contents);
    let args: Vec<OsString> = body
        .split(|byte| *byte == b'\n')
        .map(<[u8]>::trim_ascii)
        .filter(|line| !line.is_empty() && !line.starts_with(b"#"))
        .map(os_from_bytes)
        .collect();
    assert!(args.len() <= body.len());
    assert!(
        args.iter().all(|arg| !arg.is_empty()),
        "a skipped line is never an argument"
    );
    args
}

/// Reads the config file at `path`. An unreadable file is a warning and yields no arguments:
/// it never makes the run fail.
pub(crate) fn read_config_args(path: &OsStr, error_sink: &ErrorSink) -> Vec<OsString> {
    assert!(!path.is_empty(), "an empty path means no config file");
    assert!(!error_sink.has_fatal_error(), "parsing has not failed yet");
    match std::fs::read(path) {
        Ok(contents) => parse_config_bytes(&contents),
        Err(error) => {
            let message = format!(
                "failed to read the file specified in RIPGREP_CONFIG_PATH: {}: {error}",
                path.to_string_lossy()
            );
            error_sink.report(&Diagnostic::new(Severity::Warning, message));
            assert!(
                !error_sink.has_error(),
                "a warning never sets the exit status"
            );
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(contents: &[u8]) -> Vec<String> {
        parse_config_bytes(contents)
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn blank_lines_comments_and_whitespace_are_dropped() {
        let contents = b"# comment\n\n  --max-count=1  \r\n\t# indented comment\n-g\n*.rs\n";
        assert_eq!(lines(contents), ["--max-count=1", "-g", "*.rs"]);
    }

    #[test]
    fn a_leading_bom_is_stripped_once() {
        assert_eq!(lines(b"\xEF\xBB\xBF-c\n"), ["-c"]);
        assert_eq!(lines(b"-c\n\xEF\xBB\xBF-n\n").len(), 2);
    }

    #[test]
    fn a_missing_file_warns_and_returns_nothing() {
        let sink = ErrorSink::with_writer(false, Box::new(std::io::sink()));
        let args = read_config_args(OsStr::new("/nonexistent/neog-config"), &sink);
        assert!(args.is_empty());
        assert!(!sink.has_fatal_error() && !sink.has_nonfatal_error());
    }
}
