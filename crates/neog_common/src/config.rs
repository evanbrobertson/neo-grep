//! Frozen configuration structs for walking, searching, and printing.
//!
//! `neog_flags` builds these from the command line. Every other crate only reads them. They
//! cover every `rg 16.0.0` flag, resolved: a field holds the final value after precedence,
//! negation, and implication (`-uuu`, `--vimgrep`, `--pretty`) have been applied.

use std::fs::File;
use std::path::{Path, PathBuf};

use crate::arena::{IoArenaConfig, ReplacementTemplate};
use crate::limits::MAX_WORKERS;

/// Which ignore sources the walker honours. `true` means honour. All default to `true`
/// except `case_insensitive`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IgnoreFlags {
    /// `.gitignore` files (`--no-ignore-vcs` clears it).
    pub vcs: bool,
    /// Ignore files in parent directories (`--no-ignore-parent` clears it).
    pub parent: bool,
    /// The global gitignore (`--no-ignore-global` clears it).
    pub global: bool,
    /// `.ignore` files (`--no-ignore-dot` clears it).
    pub dot: bool,
    /// `.rgignore` files. `--no-ignore` clears it along with the others.
    pub rgignore: bool,
    /// `.git/info/exclude` (`--no-ignore-exclude` clears it).
    pub exclude: bool,
    /// Files named by `--ignore-file` (`--no-ignore-files` clears it).
    pub custom_files: bool,
    /// Honour `.gitignore` only inside a git repository (`--no-require-git` clears it).
    pub require_git: bool,
    /// Match `--ignore-file` patterns case-insensitively (`--ignore-file-case-insensitive`).
    pub case_insensitive: bool,
}

impl Default for IgnoreFlags {
    fn default() -> Self {
        Self {
            vcs: true,
            parent: true,
            global: true,
            dot: true,
            rgignore: true,
            exclude: true,
            custom_files: true,
            require_git: true,
            case_insensitive: false,
        }
    }
}

/// Field that `--sort` and `--sortr` order by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortField {
    /// No ordering: parallel, unsorted.
    #[default]
    None,
    /// File path.
    Path,
    /// Modification time.
    Modified,
    /// Access time.
    Accessed,
    /// Creation time.
    Created,
}

/// Direction of a sort.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortDirection {
    /// `--sort`.
    #[default]
    Ascending,
    /// `--sortr`.
    Descending,
}

/// `--sort` and `--sortr`. Any field other than `None` forces a single thread.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SortConfig {
    /// What to order by.
    pub field: SortField,
    /// Which way.
    pub direction: SortDirection,
}

/// A file type: a name and the globs that select it (`--type-add 'name:glob'`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeDef {
    /// Type name, as in `-t name`.
    pub name: String,
    /// Globs that belong to the type.
    pub globs: Vec<String>,
}

/// One `--type-add` or `--type-clear`, kept in command-line order because order matters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeEdit {
    /// `--type-add`: add globs to a type, creating it when needed.
    Add(TypeDef),
    /// `--type-clear`: remove every glob from the named type.
    Clear(String),
}

/// `-t`, `-T`, `--type-add`, and `--type-clear`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TypeConfig {
    /// Edits to the built-in type table, in order.
    pub edits: Vec<TypeEdit>,
    /// Types to search (`-t`).
    pub select: Vec<String>,
    /// Types to skip (`-T` and `--type-not`).
    pub negate: Vec<String>,
}

/// A `-g`, `--iglob`, `-G`, or `--glob-not` pattern. A leading `!` negates it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobPattern {
    /// The glob text.
    pub pattern: String,
    /// True for `--iglob` and for `-g` under `--glob-case-insensitive`.
    pub case_insensitive: bool,
}

/// Delimiter of a path list read by `--in` or `--in0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InFileDelimiter {
    /// `--in`: one path per line.
    Newline,
    /// `--in0`: NUL-separated paths.
    Nul,
}

/// One `--in` or `--in0` argument. A path of `-` reads the list from stdin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InFileSpec {
    /// The list file.
    pub path: PathBuf,
    /// How its entries are separated.
    pub delimiter: InFileDelimiter,
}

/// Everything the walker needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkConfig {
    /// Explicit paths, in order. Every one is searched even when an ignore rule hides it.
    pub paths: Vec<PathBuf>,
    /// `--in` and `--in0` lists, in order. Their entries are explicit paths that follow
    /// `paths`.
    pub in_files: Vec<InFileSpec>,
    /// Visit stdin as an explicit target. The binary does this itself; the walker never
    /// reads stdin for content.
    pub search_stdin: bool,
    /// Worker threads (`-j`, `RIPGREP_THREADS`). Use `effective_threads` to read it.
    pub threads: usize,
    /// The thread count the user, the environment, or the default asked for, before a single
    /// file or `--sort` lowers `threads` to 1: `-j`, then `RIPGREP_THREADS`, then the machine's
    /// parallelism up to 12. It sizes the pool of a `--sort` run and the threads that search
    /// one large file.
    pub requested_threads: usize,
    /// `--max-depth`.
    pub max_depth: Option<usize>,
    /// `--max-filesize`, in bytes.
    pub max_filesize: Option<u64>,
    /// `-L/--follow`.
    pub follow_symlinks: bool,
    /// `--one-file-system`.
    pub one_file_system: bool,
    /// `-./--hidden`.
    pub hidden: bool,
    /// Count of `-u` flags, 0 to 3. The flags crate has already applied its meaning to
    /// `ignore_flags`, `hidden`, and `SearchConfig::binary_mode`.
    pub unrestricted_level: u8,
    /// Which ignore sources apply.
    pub ignore_flags: IgnoreFlags,
    /// `--ignore-file` paths, lowest precedence first.
    pub ignore_files: Vec<PathBuf>,
    /// `-g`, `--iglob`, `-G`, and `--glob-not`, in order.
    pub globs: Vec<GlobPattern>,
    /// File type selection.
    pub types: TypeConfig,
    /// `--sort` and `--sortr`.
    pub sort: SortConfig,
    /// `--files`: list files instead of searching them.
    pub files_only: bool,
    /// Open regular files in the walker and pass the descriptor on. False when `--pre` or
    /// `--files` is active.
    pub preopen_files: bool,
    /// Strip a leading `./` from paths found under an implicit `.` root.
    pub strip_cwd_prefix: bool,
}

impl Default for WalkConfig {
    fn default() -> Self {
        Self {
            paths: Vec::new(),
            in_files: Vec::new(),
            search_stdin: false,
            threads: 1,
            requested_threads: 1,
            max_depth: None,
            max_filesize: None,
            follow_symlinks: false,
            one_file_system: false,
            hidden: false,
            unrestricted_level: 0,
            ignore_flags: IgnoreFlags::default(),
            ignore_files: Vec::new(),
            globs: Vec::new(),
            types: TypeConfig::default(),
            sort: SortConfig::default(),
            files_only: false,
            preopen_files: true,
            strip_cwd_prefix: false,
        }
    }
}

impl WalkConfig {
    /// Thread count clamped to `1..=MAX_WORKERS`, and 1 when sorting.
    pub fn effective_threads(&self) -> usize {
        let threads = if self.sort.field == SortField::None {
            self.threads
        } else {
            1
        };
        let clamped = threads.clamp(1, MAX_WORKERS);
        assert!(clamped >= 1);
        assert!(clamped <= MAX_WORKERS);
        clamped
    }
}

/// `-i`, `-s`, and `-S`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CaseMode {
    /// Case-sensitive (the default and `-s`).
    #[default]
    Sensitive,
    /// `-i`.
    Insensitive,
    /// `-S`: insensitive unless a literal in the pattern is uppercase.
    Smart,
}

/// How to treat files that contain NUL bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BinaryMode {
    /// The default. Implicit files quit at the first NUL. Explicit files and stdin convert.
    /// See `effective_binary_mode`.
    #[default]
    Quit,
    /// `--binary`: convert NUL bytes to line terminators and keep searching.
    Convert,
    /// `-a/--text`: no binary detection.
    Text,
}

/// `-E/--encoding` and `--no-encoding`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum EncodingMode {
    /// Strip a UTF-8 BOM and decode UTF-16 when a BOM says so.
    #[default]
    Auto,
    /// `-E none` or `--no-encoding`: search raw bytes.
    None,
    /// `-E label`: decode with the named encoding.
    Named(String),
}

/// `-A`, `-B`, and `-C`, in lines.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextConfig {
    /// Lines of context before a match.
    pub before: u64,
    /// Lines of context after a match.
    pub after: u64,
}

impl ContextConfig {
    /// True when no context is requested.
    pub fn is_zero(&self) -> bool {
        self.before == 0 && self.after == 0
    }
}

/// Which dedicated search loop the searcher may use. The flags crate precomputes it from
/// the command line and the pattern, so the searcher never reads `PrinterConfig`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SearchFastPath {
    /// The general monomorphized loop.
    #[default]
    General,
    /// `-l`, `-q`, `--files-without-match`: stop at the first match.
    Exists,
    /// `--count-matches` and `-c -o`.
    CountMatches,
    /// `-c`.
    CountLines,
    /// `-v` printing whole lines with no decoration.
    InvertBulk,
}

/// Regex engine choice (`--engine`, `-P`, `--auto-hybrid-regex`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RegexEngineChoice {
    /// The default Rust regex engine.
    #[default]
    Default,
    /// `-P/--pcre2`. Feature-gated and not built in Phase 1.
    Pcre2,
    /// `--engine auto`: Rust regex, then PCRE2 when the pattern needs it.
    Auto,
}

/// Everything the regex compiler and the searcher need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchConfig {
    /// Patterns from `-e`, `-f`, or the first positional, in order.
    pub patterns: Vec<String>,
    /// `-F`.
    pub fixed_strings: bool,
    /// `-i`, `-s`, `-S`.
    pub case_mode: CaseMode,
    /// `-w`.
    pub word_regexp: bool,
    /// `-x`.
    pub line_regexp: bool,
    /// `-v`.
    pub invert_match: bool,
    /// `-U`.
    pub multiline: bool,
    /// `--multiline-dotall`.
    pub multiline_dotall: bool,
    /// `--crlf`.
    pub crlf: bool,
    /// `--null-data`: NUL is the line terminator.
    pub null_data: bool,
    /// `--no-unicode` clears it.
    pub unicode: bool,
    /// `--engine`, `-P`, `--auto-hybrid-regex`.
    pub engine: RegexEngineChoice,
    /// `--regex-size-limit`, in bytes.
    pub regex_size_limit: Option<usize>,
    /// `--dfa-size-limit`, in bytes.
    pub dfa_size_limit: Option<usize>,
    /// `-a`, `--binary`, and the default.
    pub binary_mode: BinaryMode,
    /// `-E`.
    pub encoding: EncodingMode,
    /// `-m/--max-count`, in matching lines per file.
    pub max_count: Option<u64>,
    /// `--max-bytes`, per file.
    pub max_bytes: Option<u64>,
    /// `-A`, `-B`, `-C`.
    pub context: ContextConfig,
    /// `--passthru`.
    pub passthru: bool,
    /// `--stop-on-nonmatch`: stop a file at the first non-matching line after a match.
    pub stop_on_nonmatch: bool,
    /// `-z/--search-zip`.
    pub search_zip: bool,
    /// `--pre`.
    pub pre_command: Option<PathBuf>,
    /// `--pre-glob`. Empty means every file.
    pub pre_globs: Vec<GlobPattern>,
    /// The printer shows line numbers, so the searcher must count lines.
    pub need_line_numbers: bool,
    /// `-r` references capture groups, so the searcher must fill `CaptureSlots`.
    pub need_captures: bool,
    /// The printer writes one short line per file: `-l`, `-c`, `--count-matches`, `-q`, or
    /// `--files-without-match`. It sizes the output buffer.
    pub summary_output: bool,
    /// The printer reads match spans (colour, `-o`, `--vimgrep`, `--column`, `-r`, `--stats`,
    /// `--json`, `--count-matches`). It decides whether the span slab is allocated up front.
    pub need_spans: bool,
    /// Precomputed fast path.
    pub fast_path: SearchFastPath,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            patterns: Vec::new(),
            fixed_strings: false,
            case_mode: CaseMode::default(),
            word_regexp: false,
            line_regexp: false,
            invert_match: false,
            multiline: false,
            multiline_dotall: false,
            crlf: false,
            null_data: false,
            unicode: true,
            engine: RegexEngineChoice::default(),
            regex_size_limit: None,
            dfa_size_limit: None,
            binary_mode: BinaryMode::default(),
            encoding: EncodingMode::default(),
            max_count: None,
            max_bytes: None,
            context: ContextConfig::default(),
            passthru: false,
            stop_on_nonmatch: false,
            search_zip: false,
            pre_command: None,
            pre_globs: Vec::new(),
            need_line_numbers: false,
            need_captures: false,
            summary_output: false,
            need_spans: false,
            fast_path: SearchFastPath::default(),
        }
    }
}

impl SearchConfig {
    /// The byte that ends a line: NUL under `--null-data`, else `\n`.
    pub fn line_terminator(&self) -> u8 {
        if self.null_data { b'\0' } else { b'\n' }
    }

    /// The optional arena buffers this search needs.
    pub fn io_arena_config(&self) -> IoArenaConfig {
        let config = IoArenaConfig {
            needs_context: !self.context.is_zero() || self.passthru,
            needs_captures: self.need_captures,
            needs_multiline: self.multiline,
            is_summary: self.summary_output,
            needs_spans: self.need_spans || self.need_captures,
        };
        assert!(!self.passthru || config.needs_context);
        assert_eq!(config.needs_multiline, self.multiline);
        assert!(!config.needs_captures || config.needs_spans);
        config
    }
}

/// How a summary printer reports each file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SummaryKind {
    /// `-c`: matching lines per file.
    Count,
    /// `--count-matches`: matches per file.
    CountMatches,
    /// `-l`: paths that match.
    FilesWithMatches,
    /// `--files-without-match`: paths that do not match.
    FilesWithoutMatch,
    /// `-q`: print nothing.
    Quiet,
}

/// Which printer runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OutputMode {
    /// Lines, with context and decoration.
    #[default]
    Standard,
    /// One summary per file.
    Summary(SummaryKind),
    /// `--json`: JSON Lines.
    Json,
}

/// `--color`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ColorChoice {
    /// Never colour.
    Never,
    /// Colour when stdout is a terminal that supports it.
    #[default]
    Auto,
    /// Always colour, using the terminal API on Windows.
    Always,
    /// Always colour with ANSI escapes.
    Ansi,
}

/// The part of the output a colour applies to (`--colors 'scope:attribute:value'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorScope {
    /// File paths.
    Path,
    /// Line numbers.
    Line,
    /// Column numbers.
    Column,
    /// Matched text.
    Match,
    /// The whole line around a match.
    Highlight,
}

/// A colour for one slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ColorValue {
    /// Leave the terminal default.
    #[default]
    None,
    /// An ANSI 256-colour index. Indexes 0 to 7 are the basic colours.
    Ansi(u8),
    /// A 24-bit colour.
    Rgb(u8, u8, u8),
}

/// The resolved style of one scope after every `--colors` argument for it has been applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorSpec {
    /// What the style applies to.
    pub scope: ColorScope,
    /// Foreground colour.
    pub foreground: ColorValue,
    /// Background colour.
    pub background: ColorValue,
    /// `style:bold`.
    pub bold: bool,
    /// `style:intense`.
    pub intense: bool,
    /// `style:underline`.
    pub underline: bool,
    /// `style:italic`.
    pub italic: bool,
}

impl ColorSpec {
    /// A spec for `scope` with no colour and no style.
    pub fn plain(scope: ColorScope) -> Self {
        Self {
            scope,
            foreground: ColorValue::None,
            background: ColorValue::None,
            bold: false,
            intense: false,
            underline: false,
            italic: false,
        }
    }
}

/// A variable in a `--hyperlink-format` string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HyperlinkVariable {
    /// `{path}`: absolute file path.
    Path,
    /// `{line}`.
    Line,
    /// `{column}`.
    Column,
    /// `{host}`.
    Host,
    /// `{wslprefix}`.
    WslPrefix,
}

/// One piece of a parsed hyperlink format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HyperlinkSegment {
    /// Bytes copied as is.
    Literal(Vec<u8>),
    /// A `{variable}`.
    Variable(HyperlinkVariable),
}

/// `--hyperlink-format`, parsed. An empty format disables hyperlinks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HyperlinkFormat {
    /// Segments in order.
    pub segments: Vec<HyperlinkSegment>,
}

impl HyperlinkFormat {
    /// True when the format produces a hyperlink.
    pub fn is_enabled(&self) -> bool {
        !self.segments.is_empty()
    }
}

/// `--line-buffered` and `--block-buffered`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BufferMode {
    /// Line-buffered on a terminal, block-buffered otherwise.
    #[default]
    Auto,
    /// `--line-buffered`.
    Line,
    /// `--block-buffered`.
    Block,
}

/// Everything the printers need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrinterConfig {
    /// Which printer runs.
    pub output_mode: OutputMode,
    /// The configured binary mode. Combine with `effective_binary_mode` per file.
    pub binary_mode: BinaryMode,
    /// `--crlf`.
    pub crlf: bool,
    /// `--null-data`.
    pub null_data: bool,
    /// `--heading`.
    pub heading: bool,
    /// `-n`, after TTY defaults.
    pub line_number: bool,
    /// `--column`.
    pub column: bool,
    /// `-b`.
    pub byte_offset: bool,
    /// `-o`.
    pub only_matching: bool,
    /// `-H`, after the "more than one path" default.
    pub with_filename: bool,
    /// `-0/--null`: end a path with NUL instead of `:` or a newline.
    pub null_path_separator: bool,
    /// `--path-separator`.
    pub path_separator: Option<u8>,
    /// `--field-match-separator`.
    pub field_match_separator: Vec<u8>,
    /// `--field-context-separator`.
    pub field_context_separator: Vec<u8>,
    /// `--context-separator`. `None` for `--no-context-separator`.
    pub context_separator: Option<Vec<u8>>,
    /// `-M/--max-columns`. `None` means no limit.
    pub max_columns: Option<u64>,
    /// `--max-columns-preview`.
    pub max_columns_preview: bool,
    /// `--include-zero`.
    pub include_zero: bool,
    /// `--stats`.
    pub stats: bool,
    /// `--trim`.
    pub trim_ascii: bool,
    /// `-r/--replace`.
    pub replacement: Option<ReplacementTemplate>,
    /// `--vimgrep`.
    pub vimgrep: bool,
    /// `--no-messages`.
    pub no_messages: bool,
    /// `--no-ignore-messages`.
    pub no_ignore_messages: bool,
    /// `--color`, after `NO_COLOR` and `TERM` are applied.
    pub color_choice: ColorChoice,
    /// Styles that differ from the defaults.
    pub color_specs: Vec<ColorSpec>,
    /// `--hyperlink-format`.
    pub hyperlink_format: HyperlinkFormat,
    /// Output of `--hostname-bin`, for the `{host}` variable.
    pub hyperlink_hostname: Vec<u8>,
    /// `--line-buffered`, `--block-buffered`.
    pub buffer_mode: BufferMode,
}

impl Default for PrinterConfig {
    fn default() -> Self {
        Self {
            output_mode: OutputMode::default(),
            binary_mode: BinaryMode::default(),
            crlf: false,
            null_data: false,
            heading: false,
            line_number: false,
            column: false,
            byte_offset: false,
            only_matching: false,
            with_filename: false,
            null_path_separator: false,
            path_separator: None,
            field_match_separator: b":".to_vec(),
            field_context_separator: b"-".to_vec(),
            context_separator: Some(b"--".to_vec()),
            max_columns: None,
            max_columns_preview: false,
            include_zero: false,
            stats: false,
            trim_ascii: false,
            replacement: None,
            vimgrep: false,
            no_messages: false,
            no_ignore_messages: false,
            color_choice: ColorChoice::default(),
            color_specs: Vec::new(),
            hyperlink_format: HyperlinkFormat::default(),
            hyperlink_hostname: Vec::new(),
            buffer_mode: BufferMode::default(),
        }
    }
}

/// One thing to search: a path the walker found or the user named, or stdin.
#[derive(Debug)]
pub struct SearchTarget<'a> {
    /// The path, or `None` for stdin.
    pub path: Option<&'a Path>,
    /// A descriptor the walker already opened. `None` means the searcher opens `path`.
    pub preopened_file: Option<File>,
    /// Named on the command line or in an `--in` list, not discovered by the walk.
    pub is_explicit: bool,
    /// Standard input.
    pub is_stdin: bool,
}

impl<'a> SearchTarget<'a> {
    /// Standard input.
    pub fn stdin() -> Self {
        Self {
            path: None,
            preopened_file: None,
            is_explicit: true,
            is_stdin: true,
        }
    }

    /// A path named by the user.
    pub fn explicit(path: &'a Path) -> Self {
        assert!(
            !path.as_os_str().is_empty(),
            "an explicit path is never empty"
        );
        Self {
            path: Some(path),
            preopened_file: None,
            is_explicit: true,
            is_stdin: false,
        }
    }

    /// A path found by the walk, optionally already open.
    pub fn walked(path: &'a Path, preopened_file: Option<File>) -> Self {
        assert!(!path.as_os_str().is_empty(), "a walked path is never empty");
        Self {
            path: Some(path),
            preopened_file,
            is_explicit: false,
            is_stdin: false,
        }
    }

    /// The binary mode that applies to this target.
    pub fn binary_mode(&self, configured: BinaryMode) -> BinaryMode {
        effective_binary_mode(configured, self.is_explicit, self.is_stdin)
    }
}

/// What a walker's visit callback tells it to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkControl {
    /// Keep walking.
    Continue,
    /// Stop every worker.
    Quit,
}

/// The binary mode that applies to one file. `neog_search` and `neog_printer` both call it so
/// they never disagree.
///
/// A configured `Quit` is the default, which is `Quit` for a discovered file and `Convert`
/// for an explicit path or stdin. `Convert` and `Text` come from `--binary` and `-a` and win.
pub fn effective_binary_mode(
    configured: BinaryMode,
    is_explicit: bool,
    is_stdin: bool,
) -> BinaryMode {
    let effective = match configured {
        BinaryMode::Quit if is_explicit || is_stdin => BinaryMode::Convert,
        other => other,
    };
    assert!(configured == BinaryMode::Quit || effective == configured);
    assert!(effective != BinaryMode::Quit || !(is_explicit || is_stdin));
    effective
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_mode_matrix() {
        use BinaryMode::{Convert, Quit, Text};
        let cases = [
            (Quit, false, false, Quit),
            (Quit, true, false, Convert),
            (Quit, false, true, Convert),
            (Quit, true, true, Convert),
            (Convert, false, false, Convert),
            (Convert, true, true, Convert),
            (Text, false, false, Text),
            (Text, true, false, Text),
            (Text, false, true, Text),
        ];
        for (configured, is_explicit, is_stdin, expected) in cases {
            let actual = effective_binary_mode(configured, is_explicit, is_stdin);
            assert_eq!(
                actual, expected,
                "{configured:?} explicit={is_explicit} stdin={is_stdin}"
            );
        }
    }

    #[test]
    fn targets_carry_their_origin() {
        let path = Path::new("a.txt");
        let walked = SearchTarget::walked(path, None);
        assert!(!walked.is_explicit && !walked.is_stdin);
        assert_eq!(walked.binary_mode(BinaryMode::Quit), BinaryMode::Quit);
        let explicit = SearchTarget::explicit(path);
        assert_eq!(explicit.binary_mode(BinaryMode::Quit), BinaryMode::Convert);
        let stdin = SearchTarget::stdin();
        assert!(stdin.path.is_none() && stdin.is_stdin && stdin.is_explicit);
        assert_eq!(stdin.binary_mode(BinaryMode::Text), BinaryMode::Text);
    }

    #[test]
    fn defaults_match_rg_defaults() {
        let walk = WalkConfig::default();
        assert!(walk.ignore_flags.vcs && walk.ignore_flags.require_git);
        assert!(!walk.ignore_flags.case_insensitive && !walk.hidden);
        assert!(walk.preopen_files);
        let search = SearchConfig::default();
        assert!(search.unicode);
        assert_eq!(search.binary_mode, BinaryMode::Quit);
        assert_eq!(search.encoding, EncodingMode::Auto);
        let printer = PrinterConfig::default();
        assert_eq!(printer.field_match_separator, b":");
        assert_eq!(printer.field_context_separator, b"-");
        assert_eq!(printer.context_separator.as_deref(), Some(&b"--"[..]));
        assert_eq!(printer.output_mode, OutputMode::Standard);
    }

    #[test]
    fn thread_count_is_clamped_and_sorted_runs_are_serial() {
        let mut walk = WalkConfig {
            threads: 0,
            ..WalkConfig::default()
        };
        assert_eq!(walk.effective_threads(), 1);
        walk.threads = 10_000;
        assert_eq!(walk.effective_threads(), MAX_WORKERS);
        walk.sort = SortConfig {
            field: SortField::Path,
            direction: SortDirection::Descending,
        };
        assert_eq!(walk.effective_threads(), 1);
        assert_eq!(walk.requested_threads, 1);
    }

    #[test]
    fn search_config_derives_arena_needs() {
        let mut search = SearchConfig::default();
        assert_eq!(search.io_arena_config(), IoArenaConfig::default());
        assert_eq!(search.line_terminator(), b'\n');
        search.context.after = 2;
        search.need_captures = true;
        search.null_data = true;
        let arena = search.io_arena_config();
        assert!(arena.needs_context && arena.needs_captures && !arena.needs_multiline);
        assert!(arena.needs_spans && !arena.is_summary);
        assert_eq!(search.line_terminator(), 0);
        search = SearchConfig {
            passthru: true,
            multiline: true,
            ..SearchConfig::default()
        };
        assert!(search.io_arena_config().needs_context);
        assert!(search.io_arena_config().needs_multiline);
        search = SearchConfig {
            summary_output: true,
            ..SearchConfig::default()
        };
        assert!(search.io_arena_config().is_summary);
    }

    #[test]
    fn color_spec_and_hyperlink_helpers() {
        let spec = ColorSpec::plain(ColorScope::Match);
        assert_eq!(spec.foreground, ColorValue::None);
        assert!(!spec.bold);
        let mut format = HyperlinkFormat::default();
        assert!(!format.is_enabled());
        format
            .segments
            .push(HyperlinkSegment::Variable(HyperlinkVariable::Path));
        assert!(format.is_enabled());
        assert!(ContextConfig::default().is_zero());
        assert!(
            !ContextConfig {
                before: 1,
                after: 0
            }
            .is_zero()
        );
    }
}
