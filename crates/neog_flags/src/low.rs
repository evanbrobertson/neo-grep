//! `LowArgs`: the state that flags edit while the command line is read.
//!
//! Flags that need no outside facts write straight into the frozen config structs. The ones
//! that depend on a terminal, on the paths, or on each other (`-A` with `-C`, `-n` with a
//! terminal) stay pending here until `resolve` has seen everything.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use neog_common::{
    ColorChoice, ColorSpec, ContextConfig, GlobPattern, InFileDelimiter, InFileSpec, PrinterConfig,
    SearchConfig, TypeDef, TypeEdit, WalkConfig,
};

use crate::RunMode;
use crate::colors::default_specs;
use crate::values::{os_bytes, parse_u64, to_text};

/// Where a pattern comes from, kept in command-line order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PatternSource {
    /// `-e PATTERN`.
    Regexp(String),
    /// `-f FILE`; `-` is stdin.
    File(PathBuf),
}

/// What a search prints. The last mode flag on the command line wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchMode {
    Standard,
    Count,
    CountMatches,
    FilesWithMatches,
    FilesWithoutMatch,
    Json,
}

/// What the program does. The last of `--files`, `--type-list`, and the search mode flags
/// wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Search(SearchMode),
    Files,
    Types,
}

/// `-A`, `-B`, `-C`, and `--passthru` before they are combined. `-A` and `-B` win over `-C`
/// whatever the order, and `--passthru` discards context given before it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ContextPending {
    before: Option<u64>,
    after: Option<u64>,
    both: Option<u64>,
    /// `--passthru` is the latest context flag.
    pub passthru: bool,
}

impl ContextPending {
    fn leave_passthru(&mut self) {
        let was_set = self.before.is_some() || self.after.is_some() || self.both.is_some();
        if self.passthru {
            *self = Self::default();
            assert!(!was_set, "passthru held no line counts");
        }
        assert!(!self.passthru);
    }

    pub(crate) fn set_before(&mut self, lines: u64) {
        self.leave_passthru();
        self.before = Some(lines);
        assert!(!self.passthru);
        assert_eq!(
            self.resolved().before,
            lines,
            "-B always wins for the lines before"
        );
    }

    pub(crate) fn set_after(&mut self, lines: u64) {
        self.leave_passthru();
        self.after = Some(lines);
        assert!(!self.passthru);
        assert_eq!(
            self.resolved().after,
            lines,
            "-A always wins for the lines after"
        );
    }

    pub(crate) fn set_both(&mut self, lines: u64) {
        self.leave_passthru();
        self.both = Some(lines);
        assert!(self.both.is_some() && !self.passthru);
        assert!(self.resolved().before >= self.before.unwrap_or(0));
    }

    pub(crate) fn set_passthru(&mut self) {
        *self = Self {
            passthru: true,
            ..Self::default()
        };
        assert!(self.passthru);
        assert!(
            self.resolved().is_zero(),
            "passthru prints every line, not context"
        );
    }

    /// The lines of context. A passthru search has none; it prints every line instead.
    pub(crate) fn resolved(&self) -> ContextConfig {
        if self.passthru {
            assert!(self.before.is_none() && self.after.is_none() && self.both.is_none());
            return ContextConfig::default();
        }
        let (before, after) = match (self.before, self.after, self.both) {
            (None, None, Some(lines)) => (lines, lines),
            (before, after, both) => (before.or(both).unwrap_or(0), after.or(both).unwrap_or(0)),
        };
        assert!(self.both.is_none() || before >= self.before.unwrap_or(0));
        assert!(self.both.is_none() || after >= self.after.unwrap_or(0));
        ContextConfig { before, after }
    }
}

/// A `--type-add` or `--type-clear` before its definition has been checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RawTypeEdit {
    Add(String),
    Clear(String),
}

/// `NAME:GLOB` or `NAME:include:TYPE,TYPE`. A type table is needed to expand an include, so
/// it stays one `include:TYPE,TYPE` entry in the globs for the walker to expand.
fn parse_type_definition(definition: &str) -> Result<TypeDef, String> {
    let invalid = || "invalid definition (format is type:glob, e.g., html:*.html)".to_owned();
    let parts: Vec<&str> = definition.split(':').collect();
    let valid_name = |name: &str| !name.is_empty() && name.chars().all(char::is_alphanumeric);
    let glob = match parts.as_slice() {
        [name, glob] if valid_name(name) && !glob.is_empty() => (*glob).to_owned(),
        [name, "include", types] if valid_name(name) && !types.is_empty() => {
            format!("include:{types}")
        }
        _ => return Err(invalid()),
    };
    let name = parts[0].to_owned();
    assert!(!name.is_empty() && !glob.is_empty());
    assert!(name.chars().all(char::is_alphanumeric));
    Ok(TypeDef {
        name,
        globs: vec![glob],
    })
}

/// The parse state. Built once per run by `LowArgs::new`.
#[derive(Debug)]
pub(crate) struct LowArgs {
    /// `-h`, `--help`, `-V`, `--version`, `--pcre2-version`: the latest wins and skips the
    /// search.
    pub special: Option<RunMode>,
    pub mode: Mode,
    pub quiet: bool,
    pub debug: bool,
    pub trace: bool,
    pub stats: bool,
    /// `--no-ignore-vcs` is the latest word on VCS ignores. `rg` also turns off `.git/info/exclude`
    /// and the global gitignore then, whatever `--ignore-exclude` or `--ignore-global` said.
    pub no_ignore_vcs: bool,
    pub patterns: Vec<PatternSource>,
    pub positional: Vec<OsString>,
    pub walk: WalkConfig,
    pub search: SearchConfig,
    pub printer: PrinterConfig,
    pub context: ContextPending,
    pub type_edits: Vec<RawTypeEdit>,
    /// `-g` and `-G` globs, as written (`-G` adds the `!`).
    pub globs: Vec<String>,
    pub iglobs: Vec<String>,
    pub glob_case_insensitive: bool,
    pub heading: Option<bool>,
    pub line_number: Option<bool>,
    pub column: Option<bool>,
    pub with_filename: Option<bool>,
    /// `-j`; `None` for unset and for `-j 0`.
    pub threads: Option<usize>,
    pub color: ColorChoice,
    pub colors: [ColorSpec; 5],
    pub hostname_bin: Option<OsString>,
}

impl LowArgs {
    pub(crate) fn new() -> Self {
        let walk = WalkConfig::default();
        let search = SearchConfig::default();
        assert!(
            walk.preopen_files && search.unicode,
            "the defaults are rg's defaults"
        );
        assert!(walk.ignore_flags.vcs && walk.ignore_flags.require_git);
        Self {
            special: None,
            mode: Mode::Search(SearchMode::Standard),
            quiet: false,
            debug: false,
            trace: false,
            stats: false,
            no_ignore_vcs: false,
            patterns: Vec::new(),
            positional: Vec::new(),
            walk,
            search,
            printer: PrinterConfig::default(),
            context: ContextPending::default(),
            type_edits: Vec::new(),
            globs: Vec::new(),
            iglobs: Vec::new(),
            glob_case_insensitive: false,
            heading: None,
            line_number: None,
            column: None,
            with_filename: None,
            threads: None,
            color: ColorChoice::Auto,
            colors: default_specs(),
            hostname_bin: None,
        }
    }

    /// `-e`.
    pub(crate) fn push_regexp(&mut self, value: &OsStr) -> Result<(), String> {
        let before = self.patterns.len();
        let pattern = to_text(value).map_err(|_| "pattern is not valid UTF-8".to_owned())?;
        self.patterns
            .push(PatternSource::Regexp(pattern.to_owned()));
        assert_eq!(self.patterns.len(), before + 1);
        assert!(matches!(
            self.patterns.last(),
            Some(PatternSource::Regexp(_))
        ));
        Ok(())
    }

    /// `-g`, `--iglob`, and `-G`. A `-G` glob is a `-g` glob with a `!` in front.
    pub(crate) fn push_glob(
        &mut self,
        value: &OsStr,
        negate: bool,
        insensitive: bool,
    ) -> Result<(), String> {
        let glob = to_text(value)?;
        let text = if negate {
            format!("!{glob}")
        } else {
            glob.to_owned()
        };
        assert_eq!(text.starts_with('!'), negate || glob.starts_with('!'));
        let before = self.globs.len() + self.iglobs.len();
        if insensitive {
            self.iglobs.push(text);
        } else {
            self.globs.push(text);
        }
        assert_eq!(self.globs.len() + self.iglobs.len(), before + 1);
        Ok(())
    }

    /// `--in` and `--in0`.
    pub(crate) fn push_in_file(&mut self, value: &OsStr, delimiter: InFileDelimiter) {
        let before = self.walk.in_files.len();
        let path = PathBuf::from(value);
        self.walk.in_files.push(InFileSpec { path, delimiter });
        assert_eq!(self.walk.in_files.len(), before + 1);
        assert!(
            self.walk
                .in_files
                .last()
                .is_some_and(|spec| spec.delimiter == delimiter)
        );
    }

    /// `--pre-glob`.
    pub(crate) fn push_pre_glob(&mut self, value: &OsStr) -> Result<(), String> {
        let pattern = to_text(value)?.to_owned();
        let glob = GlobPattern {
            pattern,
            case_insensitive: false,
        };
        assert!(!glob.case_insensitive, "--pre-glob is case sensitive");
        self.search.pre_globs.push(glob);
        assert!(!self.search.pre_globs.is_empty());
        Ok(())
    }

    /// `--type-add`: kept as written until `finish_type_edits`, because `rg` reports a bad
    /// definition only after it knows no special mode such as `--help` ends the run first.
    pub(crate) fn push_type_add(&mut self, value: &OsStr) -> Result<(), String> {
        let definition = to_text(value)?.to_owned();
        self.type_edits.push(RawTypeEdit::Add(definition));
        Ok(())
    }

    /// Checks every `--type-add` and moves the edits, in order, to `walk.types.edits`.
    pub(crate) fn finish_type_edits(&mut self) -> Result<(), String> {
        let mut edits = Vec::with_capacity(self.type_edits.len());
        for raw in std::mem::take(&mut self.type_edits) {
            edits.push(match raw {
                RawTypeEdit::Add(definition) => TypeEdit::Add(parse_type_definition(&definition)?),
                RawTypeEdit::Clear(name) => TypeEdit::Clear(name),
            });
        }
        assert!(self.type_edits.is_empty());
        assert!(
            edits
                .iter()
                .all(|edit| !matches!(edit, TypeEdit::Add(def) if def.globs.is_empty()))
        );
        self.walk.types.edits = edits;
        Ok(())
    }

    /// `--no-ignore` and `--ignore`: every automatic ignore source except `--ignore-file`.
    pub(crate) fn set_ignore_sources(&mut self, honour: bool) {
        let flags = &mut self.walk.ignore_flags;
        flags.vcs = honour;
        flags.parent = honour;
        flags.global = honour;
        flags.dot = honour;
        flags.rgignore = honour;
        flags.exclude = honour;
        self.no_ignore_vcs = !honour;
        assert_eq!(flags.vcs, honour);
        assert_eq!(flags.dot && flags.rgignore, honour);
    }

    /// `-u`: the first use is `--no-ignore`, the second adds `--hidden`, and the third
    /// adds `--binary`. A fourth is an error.
    pub(crate) fn add_unrestricted(&mut self) -> Result<(), String> {
        if self.walk.unrestricted_level >= 3 {
            return Err("flag can only be repeated up to 3 times".to_owned());
        }
        let level = self.walk.unrestricted_level + 1;
        assert!((1..=3).contains(&level));
        assert!(level > self.walk.unrestricted_level);
        self.walk.unrestricted_level = level;
        match level {
            1 => self.set_ignore_sources(false),
            2 => self.walk.hidden = true,
            _ => self.search.binary_mode = neog_common::BinaryMode::Convert,
        }
        Ok(())
    }

    /// `--path-separator`: one byte, or empty to restore the default.
    pub(crate) fn set_path_separator(&mut self, value: &OsStr) -> Result<(), String> {
        let separator = crate::values::unescape(&os_bytes(value));
        assert!(separator.len() <= os_bytes(value).len());
        assert!(separator.len() != 1 || !value.is_empty());
        self.printer.path_separator = match separator.as_slice() {
            [] => None,
            [byte] => Some(*byte),
            _ => {
                return Err(format!(
                    "A path separator must be exactly one byte, but the given separator is {} \
                     bytes: {}\nIn some shells on Windows '/' is automatically expanded. Use \
                     '//' instead.",
                    separator.len(),
                    value.to_string_lossy()
                ));
            }
        };
        assert_eq!(self.printer.path_separator.is_none(), separator.is_empty());
        Ok(())
    }

    /// `-A`, `-B`, `-C` all take a line count.
    pub(crate) fn context_lines(
        &mut self,
        value: &OsStr,
        set: fn(&mut ContextPending, u64),
    ) -> Result<(), String> {
        let lines = parse_u64(value)?;
        set(&mut self.context, lines);
        assert!(!self.context.passthru, "a context flag ends passthru");
        Ok(())
    }
}
