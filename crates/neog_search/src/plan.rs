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

/// Everything the loops read from the configuration, resolved once.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Plan {
    pub line_term: u8,
    pub crlf: bool,
    pub invert: bool,
    pub multiline: bool,
    /// `-U` with a pattern that can match a line terminator or has an anchor, which `rg`
    /// searches as blocks.
    pub spans_lines: bool,
    pub passthru: bool,
    pub stop_on_nonmatch: bool,
    pub need_captures: bool,
    pub need_line_numbers: bool,
    pub null_data: bool,
    /// The pattern names `\A` or `\z`, which `rg` applies to a whole buffer, not to a line.
    pub text_anchors: bool,
    /// `-z`: plain files go through `rg`'s decompression reader.
    pub search_zip: bool,
    pub before: u64,
    pub after: u64,
    pub max_count: Option<u64>,
    pub max_bytes: Option<u64>,
    pub mode: Mode,
    pub encoding: EncodingPlan,
    /// `false` for the summary modes, which never print lines.
    pub emit_lines: bool,
    /// Stop after the first matching line (`-l`, `-q`, `--files-without-match`).
    pub quit_on_first: bool,
}

impl Plan {
    /// True when lines go through `write_batch` instead of `write_match_line`.
    pub fn uses_batches(&self) -> bool {
        self.before > 0 || self.after > 0 || self.passthru || self.multiline
    }

    /// True when `-m` makes `rg` skip to the end of the buffer: a block search always does,
    /// and so does `-v`, whose fast loop looks for the next matching line. A pattern with
    /// `\A` or `\z` takes its slow loop instead, which goes on line by line.
    pub fn skips_buffer(&self) -> bool {
        self.spans_lines || (self.invert && !self.text_anchors)
    }

    /// True for `-v` with a pattern that has `\A` or `\z`: after `-m`, `rg` shows the
    /// lines that follow as context, whether they match or not.
    pub fn slow_invert(&self) -> bool {
        self.invert && self.text_anchors
    }

    /// True when the whole input is read into one buffer and searched by regions. `rg`
    /// does that for `-U` only when a match can cover a line terminator. Any other pattern
    /// gets its line loop, which under `-z` sees a plain file in the reads of the
    /// decompression reader, so lines before a late NUL are searched.
    pub fn searches_regions(&self) -> bool {
        self.multiline && (self.spans_lines || !self.search_zip)
    }

    /// True when a large file may be read ahead by helper threads: the scan buffer is then
    /// replaced at a refill, which the line ring of `-B` and `--passthru` cannot follow, and
    /// `--max-bytes` is counted by the reads of the feed.
    pub fn can_prefetch(&self) -> bool {
        !self.multiline && self.before == 0 && !self.passthru && self.max_bytes.is_none()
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
        let plan = Self {
            line_term: cfg.line_terminator(),
            crlf: cfg.crlf && !cfg.null_data,
            invert: cfg.invert_match,
            multiline: cfg.multiline,
            spans_lines: cfg.multiline && spans_lines(props),
            passthru: cfg.passthru,
            stop_on_nonmatch: cfg.stop_on_nonmatch,
            need_captures: cfg.need_captures,
            need_line_numbers: cfg.need_line_numbers,
            null_data: cfg.null_data,
            text_anchors: names_text_anchor(cfg),
            search_zip: cfg.search_zip,
            before: cfg.context.before,
            after: cfg.context.after,
            max_count: cfg.max_count,
            max_bytes: cfg.max_bytes,
            mode,
            encoding: resolve_encoding(cfg)?,
            emit_lines: !summary,
            quit_on_first: cfg.fast_path == SearchFastPath::Exists,
        };
        assert!(plan.mode == Mode::General || !plan.multiline);
        assert!(plan.mode != Mode::InvertBulk || plan.invert);
        Ok(plan)
    }
}
