//! The printer configuration, resolved once at construction into flat fields.

use std::sync::Arc;

use neog_common::{BinaryMode, ColorChoice, ContextConfig, PrinterConfig, ReplacementTemplate};

use crate::link::LinkConfig;
use crate::style::Palette;

/// The line terminator that `rg` writes after a line, a heading, or a separator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineTerm {
    /// The bytes written: `\n`, `\r\n` under `--crlf`, or NUL under `--null-data`.
    pub bytes: &'static [u8],
    /// The byte that ends a line in the input.
    pub byte: u8,
    /// True under `--crlf`, where a `\r` before the terminator is part of it.
    pub crlf: bool,
}

impl LineTerm {
    /// The terminator for `--crlf` and `--null-data`. `--null-data` wins when both are set.
    pub fn new(crlf: bool, null_data: bool) -> Self {
        let term = Self::choose(crlf, null_data);
        assert!(!term.bytes.is_empty(), "a terminator has bytes");
        assert_eq!(
            term.bytes.last(),
            Some(&term.byte),
            "the terminator ends with its byte"
        );
        term
    }

    fn choose(crlf: bool, null_data: bool) -> Self {
        if null_data {
            Self {
                bytes: b"\0",
                byte: 0,
                crlf: false,
            }
        } else if crlf {
            Self {
                bytes: b"\r\n",
                byte: b'\n',
                crlf: true,
            }
        } else {
            Self {
                bytes: b"\n",
                byte: b'\n',
                crlf: false,
            }
        }
    }

    /// True when `line` ends with the terminator byte.
    pub fn is_suffix(&self, line: &[u8]) -> bool {
        line.last() == Some(&self.byte)
    }

    /// The length of the line without its terminator. Under `--crlf` a `\r` before the
    /// terminator is removed too.
    pub fn content_len(&self, line: &[u8]) -> usize {
        assert!(!self.bytes.is_empty(), "a terminator has bytes");
        if !self.is_suffix(line) {
            return line.len();
        }
        let end = line.len() - 1;
        let content = if self.crlf && end > 0 && line[end - 1] == b'\r' {
            end - 1
        } else {
            end
        };
        assert!(content < line.len(), "a terminator was removed");
        assert!(
            content + 1 >= end,
            "at most the terminator and one carriage return go"
        );
        content
    }
}

/// Everything a printer reads per line, flattened from `PrinterConfig`.
#[derive(Debug, Clone)]
pub struct Settings {
    /// Emit ANSI escapes.
    pub color: bool,
    /// The five scope styles.
    pub palette: Palette,
    /// `--heading`.
    pub heading: bool,
    /// `-n`.
    pub line_number: bool,
    /// `--column`.
    pub column: bool,
    /// `-b`.
    pub byte_offset: bool,
    /// `-o`.
    pub only_matching: bool,
    /// Print the path of each file.
    pub with_filename: bool,
    /// The byte that ends a path with `-0`.
    pub path_terminator: Option<u8>,
    /// `--path-separator`.
    pub path_separator: Option<u8>,
    /// Separator after a field of a matching line.
    pub field_match: Vec<u8>,
    /// Separator after a field of a context line.
    pub field_context: Vec<u8>,
    /// `--context-separator`, or `None` for `--no-context-separator`.
    pub context_separator: Option<Vec<u8>>,
    /// What separates the output of two files.
    pub file_separator: Option<Vec<u8>>,
    /// `-M`.
    pub max_columns: Option<u64>,
    /// `--max-columns-preview`.
    pub preview: bool,
    /// `--trim`.
    pub trim: bool,
    /// `-r`.
    pub replacement: Option<Arc<ReplacementTemplate>>,
    /// `--vimgrep`: one output line per match.
    pub per_match: bool,
    /// The terminator written after each output line.
    pub term: LineTerm,
    /// True when the printer needs the position of each match.
    pub granular: bool,
    /// True when a matching line prints as itself, with at most a path and a line number in
    /// front: no colour, columns, offsets, trimming, truncation, or replacement.
    pub plain_body: bool,
    /// `--stats`.
    pub stats: bool,
    /// `--include-zero`.
    pub include_zero: bool,
    /// Every matching block prints line by line, as `rg` does under `-U` for a pattern that
    /// can span lines or holds an anchor. Set by `StandardPrinter::set_block_output`.
    pub block_output: bool,
    /// Hyperlinks, when enabled and colour is on.
    pub link: Option<LinkConfig>,
    /// The configured binary mode, before the per-file default applies.
    pub binary_mode: BinaryMode,
}

impl Settings {
    /// Resolves `config`. `context` says whether `-A`, `-B`, or `-C` is active, which turns on
    /// the separator between files.
    pub fn new(config: &PrinterConfig, context: &ContextConfig) -> Self {
        assert!(
            config.path_separator != Some(0),
            "a NUL cannot replace the path separator"
        );
        let color = matches!(config.color_choice, ColorChoice::Always | ColorChoice::Ansi);
        let palette = Palette::new(&config.color_specs);
        let granular = (color && !palette.matched.is_none())
            || config.column
            || config.replacement.is_some()
            || config.vimgrep
            || config.only_matching
            || config.stats;
        let link = if color {
            LinkConfig::new(&config.hyperlink_format, &config.hyperlink_hostname)
        } else {
            None
        };
        let file_separator = if config.heading {
            Some(Vec::new())
        } else if context.is_zero() {
            None
        } else {
            config.context_separator.clone()
        };
        let settings = Self {
            color,
            palette,
            heading: config.heading,
            line_number: config.line_number,
            column: config.column,
            byte_offset: config.byte_offset,
            only_matching: config.only_matching,
            with_filename: config.with_filename,
            path_terminator: config.null_path_separator.then_some(0),
            path_separator: config.path_separator,
            field_match: config.field_match_separator.clone(),
            field_context: config.field_context_separator.clone(),
            context_separator: config.context_separator.clone(),
            file_separator,
            max_columns: config.max_columns,
            preview: config.max_columns_preview,
            trim: config.trim_ascii,
            replacement: config.replacement.clone().map(Arc::new),
            per_match: config.vimgrep,
            term: LineTerm::new(config.crlf, config.null_data),
            granular,
            plain_body: !granular
                && !color
                && !config.byte_offset
                && config.max_columns.is_none()
                && !config.trim_ascii,
            stats: config.stats,
            include_zero: config.include_zero,
            block_output: false,
            link,
            binary_mode: config.binary_mode,
        };
        assert!(
            settings.link.is_none() || settings.color,
            "hyperlinks need colour"
        );
        assert!(
            settings.file_separator.is_none() || settings.heading || !context.is_zero(),
            "a file separator needs a heading or context"
        );
        assert!(
            !settings.per_match || settings.granular,
            "per-match output needs match spans"
        );
        settings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_terminators() {
        let plain = LineTerm::new(false, false);
        assert_eq!(plain.bytes, b"\n");
        assert_eq!(plain.content_len(b"ab\r\n"), 3);
        assert_eq!(plain.content_len(b"ab"), 2);
        let crlf = LineTerm::new(true, false);
        assert_eq!(crlf.bytes, b"\r\n");
        assert_eq!(crlf.content_len(b"ab\r\n"), 2);
        assert_eq!(crlf.content_len(b"ab\n"), 2);
        assert_eq!(crlf.content_len(b"\n"), 0);
        let null = LineTerm::new(true, true);
        assert_eq!(null.bytes, b"\0");
        assert_eq!(null.content_len(b"ab\0"), 2);
        assert!(!null.is_suffix(b"ab\n"));
    }

    #[test]
    fn file_separator_rules() {
        let mut config = PrinterConfig::default();
        let none = ContextConfig::default();
        let context = ContextConfig {
            before: 0,
            after: 1,
        };
        assert_eq!(Settings::new(&config, &none).file_separator, None);
        assert_eq!(
            Settings::new(&config, &context).file_separator,
            Some(b"--".to_vec())
        );
        config.context_separator = None;
        assert_eq!(Settings::new(&config, &context).file_separator, None);
        config.heading = true;
        assert_eq!(
            Settings::new(&config, &none).file_separator,
            Some(Vec::new())
        );
    }

    #[test]
    fn granularity_follows_colour_and_flags() {
        let mut config = PrinterConfig::default();
        let none = ContextConfig::default();
        assert!(!Settings::new(&config, &none).granular);
        config.column = true;
        assert!(Settings::new(&config, &none).granular);
        config.column = false;
        config.color_choice = ColorChoice::Always;
        assert!(Settings::new(&config, &none).granular);
    }
}
