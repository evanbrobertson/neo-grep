//! Errors and warnings that cross crate boundaries, and the sink that prints them.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::types::CachePadded;

/// How serious a diagnostic is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The run cannot continue: a bad flag or an invalid regex. Exit 2.
    Fatal,
    /// One input failed, such as an unreadable file. The run continues, and the exit status
    /// is 2 unless `-q` found a match.
    NonFatal,
    /// Worth saying, but it never changes the exit status, such as an unreadable
    /// `RIPGREP_CONFIG_PATH`.
    Warning,
}

/// One message for stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// How serious it is.
    pub severity: Severity,
    /// The path it is about, if any.
    pub path: Option<PathBuf>,
    /// What went wrong, without the program name or path.
    pub message: String,
}

impl Diagnostic {
    /// A diagnostic with no path.
    pub fn new(severity: Severity, message: impl Into<String>) -> Self {
        Self {
            severity,
            path: None,
            message: message.into(),
        }
    }

    /// A diagnostic about `path`.
    pub fn with_path(
        severity: Severity,
        path: impl Into<PathBuf>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity,
            path: Some(path.into()),
            message: message.into(),
        }
    }

    /// The line to print: `program: path: message`, or `program: message` with no path.
    pub fn render(&self, program: &str) -> String {
        assert!(!program.is_empty());
        match &self.path {
            Some(path) => format!("{program}: {}: {}\n", path.display(), self.message),
            None => format!("{program}: {}\n", self.message),
        }
    }
}

/// The program name that prefixes every diagnostic.
pub const PROGRAM_NAME: &str = "neog";

const _: () = assert!(!PROGRAM_NAME.is_empty());

/// A thread-safe place to report diagnostics.
///
/// Printing is serialized so lines from two threads never mix. `--no-messages` silences
/// `NonFatal` and `Warning` text, but a `NonFatal` report always sets the error flag, so the
/// exit status stays 2. A `Fatal` report always prints, as `rg` does.
pub struct ErrorSink {
    has_nonfatal_error: CachePadded<AtomicBool>,
    has_fatal_error: CachePadded<AtomicBool>,
    no_messages: bool,
    program: String,
    writer: Mutex<Box<dyn Write + Send>>,
}

impl std::fmt::Debug for ErrorSink {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ErrorSink")
            .field("has_nonfatal_error", &self.has_nonfatal_error())
            .field("has_fatal_error", &self.has_fatal_error())
            .field("no_messages", &self.no_messages)
            .finish_non_exhaustive()
    }
}

impl ErrorSink {
    /// A sink that writes to stderr. `no_messages` is `--no-messages`.
    pub fn new(no_messages: bool) -> Self {
        Self::with_writer(no_messages, Box::new(std::io::stderr()))
    }

    /// A sink that writes to `writer`, for tests and for embedding.
    pub fn with_writer(no_messages: bool, writer: Box<dyn Write + Send>) -> Self {
        Self {
            has_nonfatal_error: CachePadded::new(AtomicBool::new(false)),
            has_fatal_error: CachePadded::new(AtomicBool::new(false)),
            no_messages,
            program: PROGRAM_NAME.to_owned(),
            writer: Mutex::new(writer),
        }
    }

    /// Replaces the program name in rendered lines.
    #[must_use]
    pub fn with_program(mut self, program: &str) -> Self {
        assert!(!program.is_empty());
        program.clone_into(&mut self.program);
        self
    }

    /// Records the diagnostic and prints it unless it is silenced.
    pub fn report(&self, diagnostic: &Diagnostic) {
        assert!(
            !diagnostic.message.is_empty(),
            "a diagnostic says what went wrong"
        );
        match diagnostic.severity {
            Severity::Fatal => self.has_fatal_error.store(true, Ordering::Relaxed),
            Severity::NonFatal => self.has_nonfatal_error.store(true, Ordering::Relaxed),
            Severity::Warning => {}
        }
        let silenced = self.no_messages && diagnostic.severity != Severity::Fatal;
        if !silenced {
            self.print(diagnostic);
        }
    }

    fn print(&self, diagnostic: &Diagnostic) {
        let line = diagnostic.render(&self.program);
        assert!(line.ends_with('\n'));
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        // A closed stderr leaves nowhere to report the failure, so the error is dropped.
        writer
            .write_all(line.as_bytes())
            .and_then(|()| writer.flush())
            .ok();
    }

    /// True once any `NonFatal` diagnostic was reported, printed or not.
    pub fn has_nonfatal_error(&self) -> bool {
        self.has_nonfatal_error.load(Ordering::Relaxed)
    }

    /// True once any `Fatal` diagnostic was reported.
    pub fn has_fatal_error(&self) -> bool {
        self.has_fatal_error.load(Ordering::Relaxed)
    }

    /// True when the run must exit 2 unless a match is found under `-q`.
    pub fn has_error(&self) -> bool {
        self.has_nonfatal_error() || self.has_fatal_error()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[derive(Clone, Default)]
    struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedBuffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl SharedBuffer {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    fn sink(no_messages: bool) -> (ErrorSink, SharedBuffer) {
        let buffer = SharedBuffer::default();
        (
            ErrorSink::with_writer(no_messages, Box::new(buffer.clone())),
            buffer,
        )
    }

    #[test]
    fn nonfatal_prints_and_sets_the_flag() {
        let (sink, buffer) = sink(false);
        assert!(!sink.has_nonfatal_error());
        sink.report(&Diagnostic::with_path(
            Severity::NonFatal,
            "a/b",
            "Permission denied",
        ));
        assert!(sink.has_nonfatal_error() && sink.has_error());
        assert_eq!(buffer.text(), "neog: a/b: Permission denied\n");
    }

    #[test]
    fn no_messages_silences_text_but_not_the_flag() {
        let (sink, buffer) = sink(true);
        sink.report(&Diagnostic::new(Severity::NonFatal, "unreadable"));
        assert!(sink.has_nonfatal_error());
        assert_eq!(buffer.text(), "");
    }

    #[test]
    fn warning_prints_but_never_sets_an_error_flag() {
        let (sink, buffer) = sink(false);
        sink.report(&Diagnostic::new(Severity::Warning, "config unreadable"));
        assert!(!sink.has_error());
        assert_eq!(buffer.text(), "neog: config unreadable\n");
        let (quiet, quiet_buffer) = self::sink(true);
        quiet.report(&Diagnostic::new(Severity::Warning, "config unreadable"));
        assert!(!quiet.has_error());
        assert_eq!(quiet_buffer.text(), "");
    }

    #[test]
    fn fatal_always_prints_and_is_an_error() {
        let (sink, buffer) = sink(true);
        sink.report(&Diagnostic::new(Severity::Fatal, "regex parse error"));
        assert!(sink.has_fatal_error() && sink.has_error());
        assert!(!sink.has_nonfatal_error());
        assert_eq!(buffer.text(), "neog: regex parse error\n");
    }

    #[test]
    fn program_name_is_configurable() {
        let buffer = SharedBuffer::default();
        let sink = ErrorSink::with_writer(false, Box::new(buffer.clone())).with_program("rg");
        sink.report(&Diagnostic::new(Severity::Warning, "x"));
        assert_eq!(buffer.text(), "rg: x\n");
    }

    #[test]
    fn threads_never_interleave_lines() {
        let (sink, buffer) = sink(false);
        std::thread::scope(|scope| {
            for thread in 0..4 {
                let sink = &sink;
                scope.spawn(move || {
                    for index in 0..50 {
                        let message = format!("thread {thread} message {index}");
                        sink.report(&Diagnostic::new(Severity::NonFatal, message));
                    }
                });
            }
        });
        let text = buffer.text();
        assert_eq!(text.lines().count(), 200);
        assert!(text.lines().all(|line| line.starts_with("neog: thread ")));
        assert!(sink.has_nonfatal_error());
    }
}
