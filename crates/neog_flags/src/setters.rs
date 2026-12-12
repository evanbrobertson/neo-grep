//! Flag actions too long for a table row.

use std::ffi::OsStr;

use neog_common::{ColorChoice, ReplacementTemplate, SortDirection};

use crate::RunMode;
use crate::low::{LowArgs, Mode, SearchMode};
use crate::values::{check_generate_kind, os_bytes, parse_sort, parse_usize};

/// A search-mode flag (`-c`, `-l`, ...). The last one wins.
pub(crate) fn set_mode(low: &mut LowArgs, mode: SearchMode) {
    low.mode = Mode::Search(mode);
    assert_eq!(low.mode, Mode::Search(mode));
}

/// `-j`: 0 means "choose for me".
pub(crate) fn set_threads(low: &mut LowArgs, value: &OsStr) -> Result<(), String> {
    let count = parse_usize(value)?;
    low.threads = (count > 0).then_some(count);
    assert_eq!(low.threads.is_none(), count == 0);
    Ok(())
}

/// `--pre`: an empty command turns the preprocessor off. A command also turns `-z` off, as it
/// does in `rg`, where the later of `-z` and `--pre` wins.
pub(crate) fn set_pre(low: &mut LowArgs, value: &OsStr) {
    low.search.pre_command = (!value.is_empty()).then(|| value.into());
    low.search.search_zip &= value.is_empty();
    assert_eq!(low.search.pre_command.is_none(), value.is_empty());
}

/// `-r`: the text is a template over capture groups.
pub(crate) fn set_replace(low: &mut LowArgs, value: &OsStr) {
    let raw = os_bytes(value);
    let template = ReplacementTemplate::parse(&raw);
    assert!(raw.is_empty() || !template.is_empty());
    low.printer.replacement = Some(template);
}

/// `--sort` and `--sortr`.
pub(crate) fn set_sort(
    low: &mut LowArgs,
    value: &OsStr,
    direction: SortDirection,
) -> Result<(), String> {
    low.walk.sort = parse_sort(value, direction)?;
    assert_eq!(low.walk.sort.direction, direction);
    Ok(())
}

/// `-p`: colour, headings, and line numbers, each of which a later flag may undo.
pub(crate) fn set_pretty(low: &mut LowArgs) {
    low.color = ColorChoice::Always;
    low.heading = Some(true);
    low.line_number = Some(true);
    assert_eq!(low.heading, low.line_number);
}

/// `--json` and `--no-json`. Turning JSON off only undoes JSON.
pub(crate) fn set_json(low: &mut LowArgs, on: bool) {
    if on {
        set_mode(low, SearchMode::Json);
    } else if low.mode == Mode::Search(SearchMode::Json) {
        set_mode(low, SearchMode::Standard);
    }
    assert!(!on || low.mode == Mode::Search(SearchMode::Json));
}

/// `--generate`: the kind is checked, but nothing is generated yet.
pub(crate) fn set_generate(_low: &mut LowArgs, value: &OsStr) -> Result<(), String> {
    check_generate_kind(value)?;
    Err("generating man pages and completions is not supported yet".to_owned())
}

/// `-h`, `--help`, `-V`, `--version`, `--pcre2-version`: the latest wins.
pub(crate) fn set_special(low: &mut LowArgs, mode: RunMode) {
    low.special = Some(mode);
}
