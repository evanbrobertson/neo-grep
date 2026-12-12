//! Turns the parse state into the frozen configs: applies terminal defaults, the path
//! rules, thread selection, and the search fast path.

use neog_common::limits::MAX_WORKERS;
use neog_common::{
    BinaryMode, ColorChoice, ColorScope, GlobPattern, OutputMode, PrinterConfig,
    ReplacementTemplate, SearchConfig, SearchFastPath, SummaryKind, WalkConfig,
};

use crate::colors::default_specs;
use crate::env::CliEnv;
use crate::error::ParseError;
use crate::hyperlink::{resolve_hostname, uses_host};
use crate::inputs::{ResolvedPaths, StdinOwner, resolve_paths, resolve_patterns};
use crate::low::{LowArgs, Mode, SearchMode};
use crate::{ParsedArgs, RunMode};

/// `rg` caps the automatic thread count at this many.
const DEFAULT_THREADS_MAX: usize = 12;

/// The arguments of a run that stops before searching.
fn special_args(low: &LowArgs, mode: RunMode) -> ParsedArgs {
    assert!(mode != RunMode::Search, "a special mode does not search");
    assert!(!low.trace || low.debug);
    ParsedArgs {
        mode,
        walk: WalkConfig::default(),
        search: SearchConfig::default(),
        printer: PrinterConfig::default(),
        debug: low.debug,
        trace: low.trace,
        files_without_match: false,
        is_stdout_tty: false,
    }
}

/// `RIPGREP_THREADS`: a count, where 0 means "choose". Anything else is an error. `rg` reads
/// it only when `-j` gave no count, so a bad value goes unnoticed next to `-j 4`.
fn env_threads(env: &CliEnv) -> Result<Option<usize>, ParseError> {
    let Some(raw) = env.ripgrep_threads.as_deref() else {
        return Ok(None);
    };
    assert!(env.available_parallelism >= 1);
    assert!(
        !raw.is_empty() || raw.parse::<usize>().is_err(),
        "empty is a bad count"
    );
    match raw.parse::<usize>() {
        Ok(count) => Ok((count > 0).then_some(count)),
        Err(error) => Err(ParseError::new(format!(
            "invalid RIPGREP_THREADS value: \"{raw}\": {error}"
        ))),
    }
}

/// The walk's thread count and the count that was asked for. `-j`, then `RIPGREP_THREADS`,
/// then the machine's parallelism up to 12 give the asked-for count. Sorting and a single file
/// walk on one thread; `--sort` and a large single file may still use the asked-for count.
fn pick_threads(
    low: &LowArgs,
    from_env: Option<usize>,
    one_file: bool,
    env: &CliEnv,
) -> (usize, usize) {
    assert!(env.available_parallelism >= 1);
    let sorted = low.walk.sort.field != neog_common::SortField::None;
    let requested = low
        .threads
        .or(from_env)
        .unwrap_or_else(|| env.available_parallelism.min(DEFAULT_THREADS_MAX))
        .clamp(1, MAX_WORKERS);
    let walking = if sorted || one_file { 1 } else { requested };
    assert!((1..=MAX_WORKERS).contains(&requested));
    assert!(walking <= requested);
    (requested, walking)
}

/// `-c -o` counts matches, `--count-matches -v` counts lines, and `--null-data` implies `-a`.
fn adjust_mode(low: &mut LowArgs) {
    if low.search.null_data {
        low.search.binary_mode = BinaryMode::Text;
    }
    let invert = low.search.invert_match;
    let only_matching = low.printer.only_matching;
    if low.mode == Mode::Search(SearchMode::Count) && only_matching {
        low.mode = Mode::Search(SearchMode::CountMatches);
    }
    if low.mode == Mode::Search(SearchMode::CountMatches) && invert {
        low.mode = Mode::Search(SearchMode::Count);
    }
    let counting = matches!(
        low.mode,
        Mode::Search(SearchMode::Count | SearchMode::CountMatches)
    );
    assert!(!(counting && invert) || low.mode == Mode::Search(SearchMode::Count));
    assert!(!low.search.null_data || low.search.binary_mode == BinaryMode::Text);
}

fn output_mode(mode: SearchMode, quiet: bool) -> OutputMode {
    if quiet {
        return OutputMode::Summary(SummaryKind::Quiet);
    }
    assert!(!quiet);
    match mode {
        SearchMode::Standard => OutputMode::Standard,
        SearchMode::Count => OutputMode::Summary(SummaryKind::Count),
        SearchMode::CountMatches => OutputMode::Summary(SummaryKind::CountMatches),
        SearchMode::FilesWithMatches => OutputMode::Summary(SummaryKind::FilesWithMatches),
        SearchMode::FilesWithoutMatch => OutputMode::Summary(SummaryKind::FilesWithoutMatch),
        SearchMode::Json => OutputMode::Json,
    }
}

/// `--color=auto` becomes `always` or `never`, so the printers never look at the terminal.
fn resolve_color(choice: ColorChoice, env: &CliEnv) -> ColorChoice {
    let resolved = match choice {
        ColorChoice::Auto if env.auto_color_allowed() => ColorChoice::Always,
        ColorChoice::Auto => ColorChoice::Never,
        other => other,
    };
    assert!(
        resolved != ColorChoice::Auto,
        "auto never reaches the printers"
    );
    assert!(choice == ColorChoice::Auto || resolved == choice);
    resolved
}

/// `-n` unless said otherwise: on for a terminal that shows a file, for `--column` and
/// `--vimgrep`, and for JSON; off for summaries.
fn resolve_line_number(
    low: &LowArgs,
    printer: &PrinterConfig,
    mode: SearchMode,
    env: &CliEnv,
    only_stdin: bool,
) -> bool {
    assert!(
        !only_stdin || low.positional.is_empty(),
        "positionals are consumed by now"
    );
    if let Some(explicit) = low.line_number {
        return explicit;
    }
    if low.quiet || !matches!(low.mode, Mode::Search(_)) {
        return false;
    }
    match mode {
        SearchMode::Json => true,
        SearchMode::Standard => {
            (env.is_stdout_tty && !only_stdin) || printer.column || printer.vimgrep
        }
        _ => false,
    }
}

/// `-g` and `-G` globs come first and `--iglob` globs after them, as `rg` orders them.
fn build_globs(low: &LowArgs) -> Vec<GlobPattern> {
    let sensitive = low.globs.iter().map(|glob| GlobPattern {
        pattern: glob.clone(),
        case_insensitive: low.glob_case_insensitive,
    });
    let insensitive = low.iglobs.iter().map(|glob| GlobPattern {
        pattern: glob.clone(),
        case_insensitive: true,
    });
    let globs: Vec<GlobPattern> = sensitive.chain(insensitive).collect();
    assert_eq!(globs.len(), low.globs.len() + low.iglobs.len());
    assert!(
        globs
            .iter()
            .skip(low.globs.len())
            .all(|glob| glob.case_insensitive)
    );
    globs
}

/// True when a printed line carries nothing but the line, so `-v` can copy gaps whole.
fn prints_bare_lines(search: &SearchConfig, printer: &PrinterConfig) -> bool {
    let decorated = printer.with_filename
        || printer.heading
        || printer.line_number
        || printer.column
        || printer.byte_offset
        || printer.only_matching
        || printer.vimgrep
        || printer.trim_ascii;
    let highlighted = printer.color_choice != ColorChoice::Never
        && printer
            .color_specs
            .iter()
            .any(|spec| spec.scope == ColorScope::Highlight);
    assert!(!search.passthru || search.context.is_zero());
    !decorated && !highlighted && printer.max_columns.is_none() && !search.passthru
}

/// The dedicated search loop this command line may use. The regex checks are the
/// searcher's: it falls back to the general loop when the pattern rules a fast path out.
fn pick_fast_path(search: &SearchConfig, printer: &PrinterConfig) -> SearchFastPath {
    let plain = !search.multiline && !printer.stats && !search.stop_on_nonmatch;
    let invert = search.invert_match;
    let eligible = match printer.output_mode {
        OutputMode::Summary(
            SummaryKind::Quiet | SummaryKind::FilesWithMatches | SummaryKind::FilesWithoutMatch,
        ) => (plain && !invert && search.max_count != Some(0)).then_some(SearchFastPath::Exists),
        OutputMode::Summary(SummaryKind::CountMatches) => {
            (plain && !invert && search.max_count.is_none()).then_some(SearchFastPath::CountMatches)
        }
        OutputMode::Summary(SummaryKind::Count) => {
            (plain && !invert).then_some(SearchFastPath::CountLines)
        }
        OutputMode::Standard => (plain
            && invert
            && search.max_count.is_none()
            && search.context.is_zero()
            && prints_bare_lines(search, printer))
        .then_some(SearchFastPath::InvertBulk),
        OutputMode::Json => None,
    };
    let path = eligible.unwrap_or(SearchFastPath::General);
    assert!(path == SearchFastPath::General || !search.multiline);
    assert!(path != SearchFastPath::InvertBulk || (invert && search.context.is_zero()));
    path
}

/// Everything a search mode needs from the paths and patterns.
struct Inputs {
    patterns: Vec<String>,
    paths: ResolvedPaths,
}

fn resolve_inputs(low: &mut LowArgs, env: &CliEnv) -> Result<Inputs, ParseError> {
    assert!(matches!(low.mode, Mode::Search(_) | Mode::Files));
    let mut stdin = StdinOwner::default();
    let patterns = resolve_patterns(low, &mut stdin)?;
    let paths = resolve_paths(low, env, &mut stdin)?;
    assert!(
        low.positional.is_empty(),
        "every positional is a pattern or a path"
    );
    assert!(patterns.is_empty() || matches!(low.mode, Mode::Search(_)));
    Ok(Inputs { patterns, paths })
}

fn build_walk(low: &mut LowArgs, inputs: &Inputs, threads: (usize, usize)) -> WalkConfig {
    let mut walk = std::mem::take(&mut low.walk);
    walk.paths.clone_from(&inputs.paths.paths);
    walk.search_stdin = inputs.paths.search_stdin;
    walk.strip_cwd_prefix = inputs.paths.implicit_cwd;
    (walk.requested_threads, walk.threads) = threads;
    walk.files_only = low.mode == Mode::Files;
    walk.preopen_files = low.search.pre_command.is_none() && !walk.files_only;
    walk.globs = build_globs(low);
    if low.no_ignore_vcs {
        walk.ignore_flags.exclude = false;
        walk.ignore_flags.global = false;
    }
    assert!(walk.unrestricted_level <= 3);
    assert!(walk.threads >= 1 && walk.threads <= MAX_WORKERS);
    assert!(!walk.files_only || !walk.preopen_files);
    walk
}

fn build_printer(
    low: &mut LowArgs,
    inputs: &Inputs,
    mode: SearchMode,
    env: &CliEnv,
) -> PrinterConfig {
    let mut printer = std::mem::take(&mut low.printer);
    let vimgrep = printer.vimgrep;
    printer.output_mode = output_mode(mode, low.quiet);
    printer.binary_mode = low.search.binary_mode;
    printer.crlf = low.search.crlf;
    printer.null_data = low.search.null_data;
    printer.column = low.column.unwrap_or(vimgrep);
    printer.heading = low
        .heading
        .map_or(!vimgrep && env.is_stdout_tty, |on| on && !vimgrep);
    printer.line_number = resolve_line_number(low, &printer, mode, env, inputs.paths.is_only_stdin);
    printer.with_filename = low
        .with_filename
        .unwrap_or(vimgrep || !inputs.paths.is_one_file);
    printer.stats = matches!(low.mode, Mode::Search(_)) && (low.stats || mode == SearchMode::Json);
    printer.color_choice = resolve_color(low.color, env);
    let defaults = default_specs();
    printer.color_specs = low
        .colors
        .iter()
        .filter(|spec| !defaults.contains(spec))
        .copied()
        .collect();
    if uses_host(&printer.hyperlink_format) {
        printer.hyperlink_hostname = resolve_hostname(low.hostname_bin.as_deref());
    }
    assert!(
        !printer.vimgrep || !printer.heading,
        "--vimgrep never prints headings"
    );
    assert_ne!(printer.color_choice, ColorChoice::Auto);
    printer
}

/// True when the printer reads match spans, so the worker allocates the span slab.
fn printer_reads_spans(printer: &PrinterConfig) -> bool {
    match printer.output_mode {
        OutputMode::Json | OutputMode::Summary(SummaryKind::CountMatches) => true,
        OutputMode::Summary(_) => false,
        OutputMode::Standard => {
            matches!(
                printer.color_choice,
                ColorChoice::Always | ColorChoice::Ansi
            ) || printer.column
                || printer.vimgrep
                || printer.only_matching
                || printer.stats
                || printer.replacement.is_some()
        }
    }
}

fn build_search(low: &mut LowArgs, inputs: Inputs, printer: &PrinterConfig) -> SearchConfig {
    let mut search = std::mem::take(&mut low.search);
    search.patterns = inputs.patterns;
    search.context = low.context.resolved();
    search.passthru = low.context.passthru;
    search.need_line_numbers = match printer.output_mode {
        OutputMode::Standard => printer.line_number,
        OutputMode::Json => true,
        OutputMode::Summary(_) => false,
    };
    search.summary_output = matches!(printer.output_mode, OutputMode::Summary(_));
    search.need_spans = printer_reads_spans(printer);
    search.need_captures = !matches!(printer.output_mode, OutputMode::Summary(_))
        && printer
            .replacement
            .as_ref()
            .is_some_and(ReplacementTemplate::uses_captures);
    search.fast_path = pick_fast_path(&search, printer);
    assert!(!search.passthru || search.context.is_zero());
    assert!(!search.need_captures || printer.replacement.is_some());
    search
}

/// Resolves the parse state into the configs. An early special mode skips everything else.
pub(crate) fn resolve(mut low: LowArgs, env: &CliEnv) -> Result<ParsedArgs, ParseError> {
    if let Some(mode) = low.special {
        return Ok(special_args(&low, mode));
    }
    low.finish_type_edits().map_err(ParseError::new)?;
    let from_env = if low.threads.is_none() {
        env_threads(env)?
    } else {
        None
    };
    adjust_mode(&mut low);
    let Mode::Search(search_mode) = low.mode else {
        let mode = if low.mode == Mode::Files {
            RunMode::Files
        } else {
            RunMode::TypeList
        };
        return resolve_listing(low, env, mode, from_env);
    };
    let inputs = resolve_inputs(&mut low, env)?;
    let threads = pick_threads(&low, from_env, inputs.paths.is_one_file, env);
    let walk = build_walk(&mut low, &inputs, threads);
    let printer = build_printer(&mut low, &inputs, search_mode, env);
    let search = build_search(&mut low, inputs, &printer);
    assert_eq!(
        printer.output_mode == OutputMode::Summary(SummaryKind::Quiet),
        low.quiet
    );
    assert!(!walk.files_only, "a search is not a listing");
    Ok(ParsedArgs {
        mode: RunMode::Search,
        walk,
        search,
        printer,
        debug: low.debug,
        trace: low.trace,
        files_without_match: search_mode == SearchMode::FilesWithoutMatch,
        is_stdout_tty: env.is_stdout_tty,
    })
}

/// `--files` walks and prints paths, and `--type-list` prints the type table. Neither has a
/// pattern.
fn resolve_listing(
    mut low: LowArgs,
    env: &CliEnv,
    mode: RunMode,
    from_env: Option<usize>,
) -> Result<ParsedArgs, ParseError> {
    assert!(matches!(mode, RunMode::Files | RunMode::TypeList));
    if mode == RunMode::TypeList {
        let mut parsed = special_args(&low, mode);
        parsed.walk.types = std::mem::take(&mut low.walk.types);
        return Ok(parsed);
    }
    let inputs = resolve_inputs(&mut low, env)?;
    let threads = pick_threads(&low, from_env, inputs.paths.is_one_file, env);
    let walk = build_walk(&mut low, &inputs, threads);
    let printer = build_printer(&mut low, &inputs, SearchMode::Standard, env);
    let search = build_search(&mut low, inputs, &printer);
    assert!(walk.files_only && search.patterns.is_empty());
    Ok(ParsedArgs {
        mode,
        walk,
        search,
        printer,
        debug: low.debug,
        trace: low.trace,
        files_without_match: false,
        is_stdout_tty: env.is_stdout_tty,
    })
}
