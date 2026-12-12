//! `RIPGREP_CONFIG_PATH`: a file of arguments, one per line, that go before the command line.

use std::ffi::{OsStr, OsString};
use std::io::Read;

use neog_common::{Diagnostic, ErrorSink, Severity};

use crate::values::os_from_bytes;

/// The arguments in a config file's bytes.
///
/// Each line is trimmed of ASCII whitespace, and an empty
/// line or one starting with `#` is skipped. Every other line is one literal argument.
pub(crate) fn parse_config_bytes(contents: &[u8]) -> Vec<OsString> {
    let body = contents;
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
    match read_file(path) {
        Ok(contents) => parse_config_bytes(&contents),
        Err(detail) => {
            let message =
                format!("failed to read the file specified in RIPGREP_CONFIG_PATH: {detail}");
            error_sink.report(&Diagnostic::new(Severity::Warning, message));
            assert!(
                !error_sink.has_error(),
                "a warning never sets the exit status"
            );
            Vec::new()
        }
    }
}

/// Reads `path`. `rg` names the file when it cannot be opened and says nothing of it when
/// the read fails, as it does for a directory.
fn read_file(path: &OsStr) -> Result<Vec<u8>, String> {
    let mut file = std::fs::File::open(path)
        .map_err(|error| format!("{}: {error}", path.to_string_lossy()))?;
    let mut contents = Vec::new();
    file.read_to_end(&mut contents)
        .map_err(|error| error.to_string())?;
    Ok(contents)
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
    fn a_leading_bom_stays_in_the_first_argument_as_it_does_in_rg() {
        assert_eq!(lines(b"\xEF\xBB\xBF-c\n"), ["\u{feff}-c"]);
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
