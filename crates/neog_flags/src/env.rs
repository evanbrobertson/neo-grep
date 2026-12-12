//! The facts about the process that change how arguments resolve.
//!
//! Parsing reads them from a `CliEnv` and never from the process, so a test builds any
//! environment it likes without touching the real one.

use std::ffi::OsString;
use std::io::IsTerminal;

/// Terminal, stdin, and environment-variable facts that flag resolution depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliEnv {
    /// Stdout is a terminal: enables headings, line numbers, and colour by default.
    pub is_stdout_tty: bool,
    /// Stdin is a file, a pipe, or a socket, so a search with no path may read it.
    pub is_stdin_readable_pipe: bool,
    /// `NO_COLOR` is set. `rg` honours it even when the value is empty.
    pub no_color: bool,
    /// The `TERM` variable.
    pub term: Option<String>,
    /// The `RIPGREP_CONFIG_PATH` variable.
    pub ripgrep_config_path: Option<OsString>,
    /// The `RIPGREP_THREADS` variable, unparsed so that a bad value becomes an error.
    pub ripgrep_threads: Option<String>,
    /// The machine's parallelism, for the default thread count.
    pub available_parallelism: usize,
}

impl Default for CliEnv {
    /// A pipe-to-pipe environment: no terminal, no stdin, no variables, one core.
    fn default() -> Self {
        Self {
            is_stdout_tty: false,
            is_stdin_readable_pipe: false,
            no_color: false,
            term: None,
            ripgrep_config_path: None,
            ripgrep_threads: None,
            available_parallelism: 1,
        }
    }
}

impl CliEnv {
    /// Reads the facts from the running process.
    pub fn from_process() -> Self {
        let available_parallelism = std::thread::available_parallelism().map_or(1, usize::from);
        assert!(available_parallelism >= 1);
        let config_path = std::env::var_os("RIPGREP_CONFIG_PATH");
        assert!(
            config_path
                .as_ref()
                .is_none_or(|path| !path.as_encoded_bytes().contains(&0))
        );
        Self {
            is_stdout_tty: std::io::stdout().is_terminal(),
            is_stdin_readable_pipe: stdin_is_readable(),
            no_color: std::env::var_os("NO_COLOR").is_some(),
            term: std::env::var_os("TERM").map(|term| term.to_string_lossy().into_owned()),
            ripgrep_config_path: std::env::var_os("RIPGREP_CONFIG_PATH"),
            ripgrep_threads: std::env::var_os("RIPGREP_THREADS")
                .map(|threads| threads.to_string_lossy().into_owned()),
            available_parallelism,
        }
    }

    /// Whether `--color=auto` may colour the output: a terminal that is not `dumb`, with
    /// `NO_COLOR` unset. A missing `TERM` also disables colour, except on Windows.
    pub(crate) fn auto_color_allowed(&self) -> bool {
        let term_allows = match &self.term {
            Some(term) => term != "dumb",
            None => cfg!(windows),
        };
        let allowed = self.is_stdout_tty && term_allows && !self.no_color;
        assert!(!allowed || self.is_stdout_tty, "colour needs a terminal");
        assert!(!allowed || !self.no_color, "NO_COLOR always wins");
        allowed
    }
}

/// `rg`'s heuristic: stdin is readable when it is a file, a pipe, or a socket. A terminal or
/// `/dev/null` is not.
#[cfg(unix)]
fn stdin_is_readable() -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::metadata("/dev/stdin").is_ok_and(|metadata| {
        let kind = metadata.file_type();
        kind.is_file() || kind.is_fifo() || kind.is_socket()
    })
}

#[cfg(not(unix))]
fn stdin_is_readable() -> bool {
    !std::io::stdin().is_terminal()
}
