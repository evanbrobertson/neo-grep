//! Running external commands with inherited output.

use std::path::Path;
use std::process::{Command, Stdio};

/// Runs `program args` in `directory` and fails on a non-zero exit.
///
/// The command's stdin is a pipe that is already closed, as on a CI runner, so a test that
/// forgets to set its child's stdin fails here as it would on CI rather than only there.
pub fn run_command(directory: &Path, program: &str, args: &[&str]) -> Result<(), String> {
    assert!(!program.is_empty());
    let rendered = format!("{program} {}", args.join(" "));
    println!("+ {rendered}");
    let mut child = Command::new(program)
        .args(args)
        .current_dir(directory)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run `{rendered}`: {error}"))?;
    drop(child.stdin.take());
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for `{rendered}`: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("`{rendered}` failed with {status}"))
    }
}

/// Runs `program args` in `directory` and returns its stdout. Fails on a non-zero exit.
pub fn capture_command(directory: &Path, program: &str, args: &[&str]) -> Result<String, String> {
    assert!(!program.is_empty());
    let rendered = format!("{program} {}", args.join(" "));
    let output = Command::new(program)
        .args(args)
        .current_dir(directory)
        .output()
        .map_err(|error| format!("cannot run `{rendered}`: {error}"))?;
    if !output.status.success() {
        return Err(format!("`{rendered}` failed with {}", output.status));
    }
    String::from_utf8(output.stdout).map_err(|error| format!("`{rendered}`: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_stdout_and_reports_failures() {
        let here = Path::new(".");
        assert_eq!(capture_command(here, "echo", &["hi"]).unwrap(), "hi\n");
        assert!(run_command(here, "true", &[]).is_ok());
        assert!(
            run_command(here, "false", &[])
                .unwrap_err()
                .contains("failed")
        );
        assert!(
            capture_command(here, "neog-no-such-program", &[])
                .unwrap_err()
                .contains("cannot run")
        );
    }
}
