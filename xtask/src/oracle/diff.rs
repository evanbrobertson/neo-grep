//! Comparing two captured runs and explaining the first difference.

use crate::oracle::exec::Captured;

/// How many bytes of context to show on each side of a difference.
const CONTEXT_BYTES: usize = 24;

/// The offset of the first byte where the two slices differ, if they differ.
pub fn first_difference(expected: &[u8], actual: &[u8]) -> Option<usize> {
    let shared = expected
        .iter()
        .zip(actual)
        .position(|(left, right)| left != right);
    match shared {
        Some(offset) => Some(offset),
        None if expected.len() == actual.len() => None,
        None => Some(expected.len().min(actual.len())),
    }
}

fn hex(bytes: &[u8]) -> String {
    let digits: Vec<String> = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    digits.join(" ")
}

fn window(bytes: &[u8], offset: usize) -> &[u8] {
    let start = offset.saturating_sub(CONTEXT_BYTES);
    let end = (offset + CONTEXT_BYTES).min(bytes.len());
    assert!(start <= end);
    &bytes[start..end]
}

fn describe_side(label: &str, bytes: &[u8], offset: usize) -> String {
    let around = window(bytes, offset);
    let marker = bytes.get(offset).map_or_else(
        || String::from("<end of output>"),
        |byte| format!("{byte:#04x}"),
    );
    format!(
        "  {label} ({} bytes), byte at offset: {marker}\n    utf8: {:?}\n    hex:  {}",
        bytes.len(),
        String::from_utf8_lossy(around),
        hex(around),
    )
}

/// Describes where and how a stream differs, or `None` when the streams are equal.
pub fn explain_stream(name: &str, expected: &[u8], actual: &[u8]) -> Option<String> {
    let offset = first_difference(expected, actual)?;
    assert!(offset <= expected.len().min(actual.len()) + 1);
    Some(format!(
        "{name} differs at byte offset {offset}\n{}\n{}",
        describe_side("expected (rg)", expected, offset),
        describe_side("actual (neog)", actual, offset),
    ))
}

/// Compares exit codes, stdout, and stderr. The streams must already be normalized.
/// Returns one paragraph per difference; empty means identical.
pub fn compare_runs(expected: &Captured, actual: &Captured) -> Vec<String> {
    let mut problems = Vec::new();
    if expected.exit_code != actual.exit_code {
        problems.push(format!(
            "exit code differs: expected {} (rg), actual {} (neog)",
            expected.exit_code, actual.exit_code
        ));
    }
    problems.extend(explain_stream("stdout", &expected.stdout, &actual.stdout));
    problems.extend(explain_stream("stderr", &expected.stderr, &actual.stderr));
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(exit_code: i32, stdout: &[u8], stderr: &[u8]) -> Captured {
        Captured {
            exit_code,
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
        }
    }

    #[test]
    fn identical_runs_have_no_problems() {
        let same = run(0, b"a:1\n", b"");
        assert_eq!(compare_runs(&same, &same.clone()), Vec::<String>::new());
    }

    #[test]
    fn a_stdout_byte_difference_is_located() {
        let problems = compare_runs(&run(0, b"foo bar\n", b""), &run(0, b"foo baz\n", b""));
        assert_eq!(problems.len(), 1);
        assert!(
            problems[0].contains("stdout differs at byte offset 6"),
            "{problems:?}"
        );
        assert!(problems[0].contains("0x72"));
        assert!(problems[0].contains("0x7a"));
    }

    #[test]
    fn a_truncated_stdout_points_at_the_end() {
        let problems = compare_runs(&run(0, b"abc\n", b""), &run(0, b"ab", b""));
        assert!(problems[0].contains("offset 2"), "{problems:?}");
        let problems = compare_runs(&run(0, b"ab", b""), &run(0, b"ab\n", b""));
        assert!(problems[0].contains("<end of output>"), "{problems:?}");
    }

    #[test]
    fn an_exit_code_difference_is_reported_alone() {
        let problems = compare_runs(&run(1, b"", b""), &run(2, b"", b""));
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("expected 1 (rg), actual 2 (neog)"));
    }

    #[test]
    fn a_stderr_difference_is_reported() {
        let problems = compare_runs(&run(2, b"", b"rg: a\n"), &run(2, b"", b""));
        assert_eq!(problems.len(), 1);
        assert!(problems[0].starts_with("stderr differs"), "{problems:?}");
    }

    #[test]
    fn invalid_utf8_is_shown_as_hex() {
        let problems = compare_runs(&run(0, b"\xff\xfe", b""), &run(0, b"\xff\xfd", b""));
        assert!(problems[0].contains("ff fe"), "{problems:?}");
    }
}
