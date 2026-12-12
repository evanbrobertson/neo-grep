//! Running one binary once: environment, stdin, timeout, and captured output.

use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// A run that takes longer than this is killed and reported as a failure.
const TIMEOUT: Duration = Duration::from_secs(120);

/// What one run produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    /// The exit code, or the negated signal number when a signal ended the process.
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Everything needed to start one process. The environment is exactly `env`.
#[derive(Debug, Clone, Copy)]
pub struct Invocation<'a> {
    pub program: &'a Path,
    pub args: &'a [String],
    pub env: &'a [(String, String)],
    pub stdin: Option<&'a [u8]>,
    pub cwd: &'a Path,
}

#[cfg(unix)]
fn signal_of(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.signal().map_or(-1, |signal| -signal)
}

#[cfg(not(unix))]
fn signal_of(_status: std::process::ExitStatus) -> i32 {
    -1
}

fn exit_code_of(status: std::process::ExitStatus) -> i32 {
    status.code().unwrap_or_else(|| signal_of(status))
}

/// The input as an unlinked regular file, positioned at its start, as in `program < file`.
///
/// A pipe would hand the program whatever the kernel has moved so far, so `rg` itself
/// finds a NUL byte past the first few KiB at a different read boundary from run to run.
/// A regular file returns the same reads every time.
fn stdin_file(bytes: &[u8]) -> Result<File, String> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let name = format!(
        "neog-oracle-stdin-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let path = std::env::temp_dir().join(name);
    let failed = |error: std::io::Error| format!("cannot prepare stdin: {error}");
    std::fs::write(&path, bytes).map_err(failed)?;
    let opened = File::open(&path);
    std::fs::remove_file(&path).map_err(failed)?;
    opened.map_err(failed)
}

fn spawn(invocation: &Invocation<'_>, stdout: Stdio) -> Result<Child, String> {
    assert!(invocation.cwd.is_dir(), "{}", invocation.cwd.display());
    let stdin = match invocation.stdin {
        Some(bytes) => Stdio::from(stdin_file(bytes)?),
        None => Stdio::null(),
    };
    Command::new(invocation.program)
        .args(invocation.args)
        .env_clear()
        .envs(invocation.env.iter().map(|(key, value)| (key, value)))
        .current_dir(invocation.cwd)
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run {}: {error}", invocation.program.display()))
}

fn drain<R: Read + Send + 'static>(mut source: R) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        // A read error ends the capture; the exit code and the diff will show the problem.
        if source.read_to_end(&mut bytes).is_err() {
            bytes.extend_from_slice(b"<read error>");
        }
        bytes
    })
}

fn wait_with_deadline(child: &mut Child) -> Result<std::process::ExitStatus, String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut pause = Duration::from_micros(200);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if Instant::now() >= deadline => {
                child.kill().map_err(|error| error.to_string())?;
                child.wait().map_err(|error| error.to_string())?;
                return Err(format!("timed out after {}s", TIMEOUT.as_secs()));
            }
            Ok(None) => {
                thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(5));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

fn join_bytes(handle: JoinHandle<Vec<u8>>) -> Result<Vec<u8>, String> {
    handle
        .join()
        .map_err(|_| String::from("output reader panicked"))
}

/// Runs the invocation to completion and captures stdout and stderr separately.
pub fn execute(invocation: &Invocation<'_>) -> Result<Captured, String> {
    let mut child = spawn(invocation, Stdio::piped())?;
    let stdout = child.stdout.take().map(drain);
    let stderr = child.stderr.take().map(drain);
    assert!(
        stdout.is_some() && stderr.is_some(),
        "both streams are piped"
    );
    let status = wait_with_deadline(&mut child)?;
    let stdout = stdout.map_or(Ok(Vec::new()), join_bytes)?;
    let stderr = stderr.map_or(Ok(Vec::new()), join_bytes)?;
    Ok(Captured {
        exit_code: exit_code_of(status),
        stdout,
        stderr,
    })
}

/// Runs the invocation, reads one line of stdout, then closes the pipe, like `| head -n 1`.
/// `stdout` of the result holds only that line.
pub fn execute_closing_stdout(invocation: &Invocation<'_>) -> Result<Captured, String> {
    let mut child = spawn(invocation, Stdio::piped())?;
    let stderr = child.stderr.take().map(drain);
    let pipe = child
        .stdout
        .take()
        .ok_or_else(|| String::from("stdout is not piped"))?;
    let mut reader = BufReader::new(pipe);
    let mut first_line = Vec::new();
    reader
        .read_until(b'\n', &mut first_line)
        .map_err(|error| format!("cannot read stdout: {error}"))?;
    drop(reader);
    let status = wait_with_deadline(&mut child)?;
    let stderr = stderr.map_or(Ok(Vec::new()), join_bytes)?;
    Ok(Captured {
        exit_code: exit_code_of(status),
        stdout: first_line,
        stderr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str, stdin: Option<&[u8]>) -> Captured {
        let args = vec![String::from("-c"), script.to_owned()];
        let invocation = Invocation {
            program: Path::new("/bin/sh"),
            args: &args,
            env: &[(String::from("PATH"), String::from("/usr/bin:/bin"))],
            stdin,
            cwd: Path::new("."),
        };
        execute(&invocation).unwrap()
    }

    #[test]
    fn captures_both_streams_and_the_exit_code() {
        let run = sh("printf out; printf err >&2; exit 3", None);
        assert_eq!(run.stdout, b"out");
        assert_eq!(run.stderr, b"err");
        assert_eq!(run.exit_code, 3);
    }

    #[test]
    fn feeds_stdin_and_uses_a_clean_environment() {
        let run = sh("cat; echo \"[$HOME]\"", Some(b"input\n"));
        assert_eq!(run.stdout, b"input\n[]\n");
    }

    #[test]
    fn reports_a_signal_as_a_negative_code() {
        assert_eq!(sh("kill -9 $$", None).exit_code, -9);
    }

    #[test]
    fn stdin_is_a_regular_file_at_its_start() {
        let run = sh(
            "test -f /dev/stdin && head -c 3 && echo && wc -c",
            Some(b"abcdef"),
        );
        assert_eq!(run.exit_code, 0);
        assert_eq!(run.stdout, b"abc\n3\n".to_vec());
    }

    #[test]
    fn a_program_that_ignores_stdin_is_not_an_error() {
        let big = vec![b'x'; 4 << 20];
        assert_eq!(sh("exit 0", Some(&big)).exit_code, 0);
    }

    #[test]
    fn closing_stdout_after_one_line_stops_the_writer() {
        let args = vec![String::from("-c"), String::from("yes | head -c 100000000")];
        let invocation = Invocation {
            program: Path::new("/bin/sh"),
            args: &args,
            env: &[(String::from("PATH"), String::from("/usr/bin:/bin"))],
            stdin: None,
            cwd: Path::new("."),
        };
        let run = execute_closing_stdout(&invocation).unwrap();
        assert_eq!(run.stdout, b"y\n");
    }
}
