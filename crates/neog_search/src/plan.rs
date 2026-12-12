//! Per-run decisions derived once from the configuration and the compiled pattern.

use encoding_rs::Encoding;
use neog_common::{EncodingMode, SearchConfig, SearchFastPath};
use neog_regex::{CompiledEngine, PatternProps};

use crate::error::SearchError;

/// The loop that searches a file once the binary sniff has cleared it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The general line loop.
    General,
    /// Stop at the first match.
    Exists,
    /// Count every match.
    CountMatches,
    /// Count matching lines.
    CountLines,
    /// Copy every non-matching line.
    InvertBulk,
}

impl Mode {
    /// A short name for tests and logs.
    pub fn name(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Exists => "exists",
            Self::CountMatches => "count-matches",
            Self::CountLines => "count-lines",
            Self::InvertBulk => "invert-bulk",
        }
    }
}

/// How bytes become text.
#[derive(Debug, Clone, Copy)]
pub(crate) enum EncodingPlan {
    /// No BOM handling, no decoding.
    Raw,
    /// Strip a UTF-8 BOM and decode UTF-16 when a BOM says so.
    Auto,
    /// Decode with this encoding. UTF-8 passes through untouched.
    Named(&'static Encoding),
}

/// The yes/no decisions of a `Plan`, one bit each.
mod bit {
    pub const CRLF: u16 = 1 << 0;
    pub const INVERT: u16 = 1 << 1;
    pub const MULTILINE: u16 = 1 << 2;
    pub const SPANS_LINES: u16 = 1 << 3;
    pub const PASSTHRU: u16 = 1 << 4;
    pub const STOP_ON_NONMATCH: u16 = 1 << 5;
    pub const NEED_CAPTURES: u16 = 1 << 6;
    pub const NEED_LINE_NUMBERS: u16 = 1 << 7;
    pub const NULL_DATA: u16 = 1 << 8;
    pub const TEXT_ANCHORS: u16 = 1 << 9;
    pub const SEARCH_ZIP: u16 = 1 << 10;
    pub const EMIT_LINES: u16 = 1 << 11;
    pub const QUIT_ON_FIRST: u16 = 1 << 12;
    pub const AUTO_ENCODING: u16 = 1 << 13;
    pub const SPLIT_PROBE: u16 = 1 << 14;
    pub const PREFETCH: u16 = 1 << 15;
}

/// Stands for "no limit" in `max_count` and `max_bytes`.
const NO_LIMIT: u64 = u64::MAX;

/// Everything the loops read from the configuration, resolved once. The flags are packed
/// and read through methods, so the plan stays small enough to sit beside the hot state.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Plan {
    pub line_term: u8,
    pub mode: Mode,
    /// Threads that may split one large file, from `SearchRunner::set_file_threads`.
    pub file_threads: u16,
    flags: u16,
    before: u32,
    after: u32,
    max_count: u64,
    max_bytes: u64,
    /// The encoding `-E` names, if any.
    named: Option<&'static Encoding>,
}

const _: () = assert!(size_of::<Plan>() <= 40);

impl Plan {
    fn has(&self, bit: u16) -> bool {
        self.flags & bit != 0
    }

    pub fn crlf(&self) -> bool {
        self.has(bit::CRLF)
    }

    pub fn invert(&self) -> bool {
        self.has(bit::INVERT)
    }

    pub fn multiline(&self) -> bool {
        self.has(bit::MULTILINE)
    }

    /// `-U` with a pattern that can match a line terminator or has an anchor, which `rg`
    /// searches as blocks.
    pub fn spans_lines(&self) -> bool {
        self.has(bit::SPANS_LINES)
    }

    pub fn passthru(&self) -> bool {
        self.has(bit::PASSTHRU)
    }

    pub fn stop_on_nonmatch(&self) -> bool {
        self.has(bit::STOP_ON_NONMATCH)
    }

    pub fn need_captures(&self) -> bool {
        self.has(bit::NEED_CAPTURES)
    }

    pub fn need_line_numbers(&self) -> bool {
        self.has(bit::NEED_LINE_NUMBERS)
    }

    pub fn null_data(&self) -> bool {
        self.has(bit::NULL_DATA)
    }

    /// The pattern names `\A` or `\z`, which `rg` applies to a whole buffer, not to a line.
    pub fn text_anchors(&self) -> bool {
        self.has(bit::TEXT_ANCHORS)
    }

    /// `-z`: plain files go through `rg`'s decompression reader.
    pub fn search_zip(&self) -> bool {
        self.has(bit::SEARCH_ZIP)
    }

    /// `false` for the summary modes, which never print lines.
    pub fn emit_lines(&self) -> bool {
        self.has(bit::EMIT_LINES)
    }

    /// Stop after the first matching line (`-l`, `-q`, `--files-without-match`).
    pub fn quit_on_first(&self) -> bool {
        self.has(bit::QUIT_ON_FIRST)
    }

    /// Lines of context before a sunk line.
    pub fn before(&self) -> u64 {
        u64::from(self.before)
    }

    /// Lines of context after a sunk line.
    pub fn after(&self) -> u64 {
        u64::from(self.after)
    }

    /// `-m`, if set.
    pub fn max_count(&self) -> Option<u64> {
        (self.max_count != NO_LIMIT).then_some(self.max_count)
    }

    /// `--max-bytes`, if set.
    pub fn max_bytes(&self) -> Option<u64> {
        (self.max_bytes != NO_LIMIT).then_some(self.max_bytes)
    }

    pub fn encoding(&self) -> EncodingPlan {
        match self.named {
            Some(encoding) => EncodingPlan::Named(encoding),
            None if self.has(bit::AUTO_ENCODING) => EncodingPlan::Auto,
            None => EncodingPlan::Raw,
        }
    }

    /// True when lines go through `write_batch` instead of `write_match_line`.
    pub fn uses_batches(&self) -> bool {
        self.before > 0 || self.after > 0 || self.passthru() || self.multiline()
    }

    /// True when `-m` makes `rg` skip to the end of the buffer: a block search always does,
    /// and so does `-v`, whose fast loop looks for the next matching line. A pattern with
    /// `\A` or `\z` takes its slow loop instead, which goes on line by line.
    pub fn skips_buffer(&self) -> bool {
        self.spans_lines() || (self.invert() && !self.text_anchors())
    }

    /// True for `-v` with a pattern that has `\A` or `\z`: after `-m`, `rg` shows the
    /// lines that follow as context, whether they match or not.
    pub fn slow_invert(&self) -> bool {
        self.invert() && self.text_anchors()
    }

    /// True when the whole input is read into one buffer and searched by regions. `rg`
    /// does that for `-U` only when a match can cover a line terminator. Any other pattern
    /// gets its line loop, which under `-z` sees a plain file in the reads of the
    /// decompression reader, so lines before a late NUL are searched.
    pub fn searches_regions(&self) -> bool {
        self.multiline() && (self.spans_lines() || !self.search_zip())
    }

    /// True when a large file may be read ahead by helper threads: the scan buffer is then
    /// replaced at a refill, which the line ring of `-B` and `--passthru` cannot follow, and
    /// `--max-bytes` is counted by the reads of the feed. A run whose walk already keeps every
    /// core busy turns it off.
    pub fn can_prefetch(&self) -> bool {
        self.has(bit::PREFETCH)
            && !self.multiline()
            && self.before == 0
            && !self.passthru()
            && self.max_bytes().is_none()
    }

    pub fn set_prefetch(&mut self, on: bool) {
        if on {
            self.flags |= bit::PREFETCH;
        } else {
            self.flags &= !bit::PREFETCH;
        }
    }

    /// True when a file is split only if a look at its first bytes says the search costs
    /// more than the read does.
    pub fn split_probe(&self) -> bool {
        self.has(bit::SPLIT_PROBE)
    }

    pub fn set_split_probe(&mut self, on: bool) {
        if on {
            self.flags |= bit::SPLIT_PROBE;
        } else {
            self.flags &= !bit::SPLIT_PROBE;
        }
    }

    /// True when a large regular file may be cut into line-aligned chunks that threads
    /// search apart. Every setting whose result depends on the lines before a line (context,
    /// `-m`, `--stop-on-nonmatch`, `-U`, `--max-bytes`), and every input that is decoded or
    /// read through a decompressor, stays on the sequential loop.
    pub fn splits_files(&self) -> bool {
        self.file_threads > 1
            && !self.multiline()
            && !self.has_context()
            && !self.passthru()
            && !self.stop_on_nonmatch()
            && !self.search_zip()
            && self.max_count().is_none()
            && self.max_bytes().is_none()
            && self.named.is_none()
    }

    /// Lines of context after a sunk line, as the counter the state keeps.
    pub fn after_count(&self) -> u32 {
        self.after
    }

    /// True when separators and context lines can appear.
    pub fn has_context(&self) -> bool {
        self.before > 0 || self.after > 0
    }
}

/// True when `rg` searches `-U` blocks for this pattern: a match can contain the line
/// terminator, or the pattern has an anchor, which `rg` treats as able to match it.
fn spans_lines(props: PatternProps) -> bool {
    props.can_match_line_term || props.has_line_anchors || props.has_text_anchors
}

/// True when the properties allow a line-free scan: no match spans a line and none ends one.
fn line_free(props: PatternProps, cfg: &SearchConfig) -> bool {
    let spans_lines = cfg.multiline || props.can_match_line_term;
    let spans_crlf = cfg.crlf && props.can_match_cr;
    !(spans_lines || spans_crlf)
}

/// Picks the fast path whose eligibility predicate holds, or `General`.
fn pick_mode(cfg: &SearchConfig, props: PatternProps) -> Mode {
    let free = line_free(props, cfg);
    let no_text = !props.has_text_anchors;
    let unlimited = cfg.max_count.is_none();
    match cfg.fast_path {
        SearchFastPath::Exists
            if free && !cfg.invert_match && !props.has_line_anchors && no_text =>
        {
            Mode::Exists
        }
        SearchFastPath::CountMatches
            if free && !cfg.invert_match && unlimited && !props.can_match_empty && no_text =>
        {
            Mode::CountMatches
        }
        // After `-m` stops the count, `rg` still sinks the matching lines of the `-A` lines
        // that follow, so they count too. Only the general loop knows how to do that.
        SearchFastPath::CountLines
            if free && !cfg.invert_match && no_text && (unlimited || cfg.context.after == 0) =>
        {
            Mode::CountLines
        }
        SearchFastPath::InvertBulk
            if free
                && cfg.invert_match
                && unlimited
                && cfg.context.is_zero()
                && !cfg.passthru
                && no_text =>
        {
            Mode::InvertBulk
        }
        _ => Mode::General,
    }
}

/// True when a pattern writes `\A` or `\z`. The engine lowers them to line anchors, so only
/// the pattern text still tells them from `^` and `$`, which `rg` searches differently.
fn names_text_anchor(cfg: &SearchConfig) -> bool {
    if cfg.fixed_strings {
        return false;
    }
    cfg.patterns.iter().any(|pattern| {
        let mut bytes = pattern.bytes();
        while let Some(byte) = bytes.next() {
            if byte == b'\\' && matches!(bytes.next(), Some(b'A' | b'z')) {
                return true;
            }
        }
        false
    })
}

fn resolve_encoding(cfg: &SearchConfig) -> Result<EncodingPlan, SearchError> {
    match &cfg.encoding {
        EncodingMode::None => Ok(EncodingPlan::Raw),
        EncodingMode::Auto => Ok(EncodingPlan::Auto),
        EncodingMode::Named(label) => Encoding::for_label(label.as_bytes())
            .map(EncodingPlan::Named)
            .ok_or_else(|| SearchError::UnknownEncoding(label.clone())),
    }
}

impl Plan {
    /// Resolves `cfg` against `engine`.
    pub fn new(cfg: &SearchConfig, engine: &CompiledEngine) -> Result<Self, SearchError> {
        let props = *engine.props();
        let mode = pick_mode(cfg, props);
        let summary = matches!(
            cfg.fast_path,
            SearchFastPath::Exists | SearchFastPath::CountMatches | SearchFastPath::CountLines
        );
        let flags = [
            (cfg.crlf && !cfg.null_data, bit::CRLF),
            (cfg.invert_match, bit::INVERT),
            (cfg.multiline, bit::MULTILINE),
            (cfg.multiline && spans_lines(props), bit::SPANS_LINES),
            (cfg.passthru, bit::PASSTHRU),
            (cfg.stop_on_nonmatch, bit::STOP_ON_NONMATCH),
            (cfg.need_captures, bit::NEED_CAPTURES),
            (cfg.need_line_numbers, bit::NEED_LINE_NUMBERS),
            (cfg.null_data, bit::NULL_DATA),
            (names_text_anchor(cfg), bit::TEXT_ANCHORS),
            (cfg.search_zip, bit::SEARCH_ZIP),
            (!summary, bit::EMIT_LINES),
            (cfg.fast_path == SearchFastPath::Exists, bit::QUIT_ON_FIRST),
        ]
        .into_iter()
        .filter(|(set, _)| *set)
        .fold(0, |acc, (_, bit)| acc | bit);
        let (named, auto) = match resolve_encoding(cfg)? {
            EncodingPlan::Raw => (None, 0),
            EncodingPlan::Auto => (None, bit::AUTO_ENCODING),
            EncodingPlan::Named(encoding) => (Some(encoding), 0),
        };
        let plan = Self {
            line_term: cfg.line_terminator(),
            mode,
            file_threads: 1,
            flags: flags | auto | bit::SPLIT_PROBE | bit::PREFETCH,
            before: u32::try_from(cfg.context.before).unwrap_or(u32::MAX),
            after: u32::try_from(cfg.context.after).unwrap_or(u32::MAX),
            max_count: cfg.max_count.unwrap_or(NO_LIMIT),
            max_bytes: cfg.max_bytes.unwrap_or(NO_LIMIT),
            named,
        };
        assert!(plan.mode == Mode::General || !plan.multiline());
        assert!(plan.mode != Mode::InvertBulk || plan.invert());
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan_for(cfg: &SearchConfig) -> Plan {
        let engine = neog_regex::compile_engine(cfg).expect("pattern compiles");
        Plan::new(cfg, &engine).expect("plan")
    }

    fn config(patterns: &[&str]) -> SearchConfig {
        SearchConfig {
            patterns: patterns.iter().map(|&pattern| pattern.to_owned()).collect(),
            ..SearchConfig::default()
        }
    }

    #[test]
    fn a_plan_reads_ahead_until_told_not_to() {
        let mut plan = plan_for(&config(&["needle"]));
        assert!(plan.can_prefetch());
        plan.set_prefetch(false);
        assert!(!plan.can_prefetch());
        plan.set_prefetch(true);
        assert!(plan.can_prefetch());
    }

    #[test]
    fn settings_that_forbid_read_ahead_win_over_the_switch() {
        let mut cfg = config(&["needle"]);
        cfg.max_bytes = Some(1 << 20);
        let plan = plan_for(&cfg);
        assert!(!plan.can_prefetch());
    }

    #[test]
    fn the_switches_do_not_disturb_each_other() {
        let mut plan = plan_for(&config(&["needle"]));
        plan.set_prefetch(false);
        assert!(plan.split_probe());
        plan.set_split_probe(false);
        plan.set_prefetch(true);
        assert!(!plan.split_probe() && plan.can_prefetch());
    }
}
