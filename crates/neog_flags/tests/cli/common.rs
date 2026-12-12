//! Helpers shared by the test modules.

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use neog_common::ErrorSink;
pub use neog_flags::CliEnv;
use neog_flags::{ParsedArgs, parse_args};

/// A pipe-to-pipe environment with eight cores.
pub fn piped() -> CliEnv {
    CliEnv {
        available_parallelism: 8,
        ..CliEnv::default()
    }
}

/// A colour terminal on stdout.
pub fn tty() -> CliEnv {
    CliEnv {
        is_stdout_tty: true,
        term: Some("xterm-256color".to_owned()),
        ..piped()
    }
}

pub fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

/// An error sink whose output is thrown away.
pub fn quiet_sink() -> ErrorSink {
    ErrorSink::with_writer(false, Box::new(std::io::sink()))
}

/// Parses in a pipe-to-pipe environment.
pub fn parse(args: &[&str]) -> ParsedArgs {
    parse_in(args, &piped())
}

/// Parses in the given environment, and fails the test on an error.
pub fn parse_in(args: &[&str], env: &CliEnv) -> ParsedArgs {
    match parse_args(&os(args), env, &quiet_sink()) {
        Ok(parsed) => parsed,
        Err(error) => panic!("{args:?} should parse: {error}"),
    }
}

/// The message of the error `args` produce.
pub fn error_of(args: &[&str]) -> String {
    error_of_in(args, &piped())
}

/// The message of the error `args` produce in the given environment.
pub fn error_of_in(args: &[&str], env: &CliEnv) -> String {
    match parse_args(&os(args), env, &quiet_sink()) {
        Ok(_) => panic!("{args:?} should not parse"),
        Err(error) => error.message,
    }
}

/// A writer that keeps what it is given, for reading back diagnostics.
#[derive(Clone, Default)]
pub struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Capture {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap_or_else(PoisonError::into_inner)).into_owned()
    }
}

/// A scratch directory that is removed when it goes out of scope.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let process = std::process::id();
        let path = std::env::temp_dir().join(format!("neog_flags_{name}_{process}_{unique}"));
        std::fs::remove_dir_all(&path).ok();
        std::fs::create_dir_all(&path)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        Self(path)
    }

    pub fn path(&self) -> &std::path::Path {
        &self.0
    }

    /// Writes `contents` to `name` and returns the file's path as text.
    pub fn write(&self, name: &str, contents: &[u8]) -> String {
        let file = self.0.join(name);
        std::fs::write(&file, contents)
            .unwrap_or_else(|error| panic!("{}: {error}", file.display()));
        file.to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}
