//! ANSI styles for the five colour scopes, as the exact bytes `termcolor` writes.
//!
//! A styled span is `RESET + attributes + text + RESET`. The opening bytes are built once
//! when the printer is constructed, so a styled write is three `extend_from_slice` calls.

use neog_common::{ColorScope, ColorSpec, ColorValue};

/// The sequence that ends every styled span, and starts every opening sequence.
pub const RESET: &[u8] = b"\x1b[0m";

/// One scope's opening sequence.
#[derive(Debug, Clone)]
pub struct Style {
    open: Vec<u8>,
    none: bool,
}

impl Style {
    /// The bytes written before the text: a reset followed by the attributes.
    pub fn open(&self) -> &[u8] {
        &self.open
    }

    /// True when the spec sets no colour and no attribute.
    pub fn is_none(&self) -> bool {
        self.none
    }

    /// Appends `text` wrapped in this style.
    pub fn write(&self, out: &mut Vec<u8>, text: &[u8]) {
        out.extend_from_slice(&self.open);
        out.extend_from_slice(text);
        out.extend_from_slice(RESET);
    }

    /// Builds the style of `spec`.
    pub fn from_spec(spec: &ColorSpec) -> Self {
        let mut open = Vec::with_capacity(48);
        open.extend_from_slice(RESET);
        if spec.bold {
            open.extend_from_slice(b"\x1b[1m");
        }
        if spec.italic {
            open.extend_from_slice(b"\x1b[3m");
        }
        if spec.underline {
            open.extend_from_slice(b"\x1b[4m");
        }
        push_color(&mut open, true, spec.foreground, spec.intense);
        push_color(&mut open, false, spec.background, spec.intense);
        let none = spec.foreground == ColorValue::None
            && spec.background == ColorValue::None
            && !(spec.bold || spec.italic || spec.underline || spec.intense);
        assert!(
            open.starts_with(RESET),
            "an opening sequence starts with a reset"
        );
        assert!(
            !none || open == RESET,
            "a style with nothing set is only a reset"
        );
        Self { open, none }
    }
}

/// Appends the escape for one colour. Indexes 0 to 7 are the named colours.
fn push_color(out: &mut Vec<u8>, foreground: bool, value: ColorValue, intense: bool) {
    let mut digits = itoa::Buffer::new();
    let before = out.len();
    match value {
        ColorValue::None => {}
        ColorValue::Ansi(index) if index < 8 && !intense => {
            out.extend_from_slice(if foreground { b"\x1b[3" } else { b"\x1b[4" });
            out.extend_from_slice(digits.format(index).as_bytes());
            out.push(b'm');
        }
        ColorValue::Ansi(index) => {
            let bright = if index < 8 { index + 8 } else { index };
            out.extend_from_slice(if foreground {
                b"\x1b[38;5;"
            } else {
                b"\x1b[48;5;"
            });
            out.extend_from_slice(digits.format(bright).as_bytes());
            out.push(b'm');
        }
        ColorValue::Rgb(red, green, blue) => {
            out.extend_from_slice(if foreground {
                b"\x1b[38;2;"
            } else {
                b"\x1b[48;2;"
            });
            for (position, channel) in [red, green, blue].into_iter().enumerate() {
                if position > 0 {
                    out.push(b';');
                }
                out.extend_from_slice(digits.format(channel).as_bytes());
            }
            out.push(b'm');
        }
    }
    assert_eq!(
        out.len() > before,
        value != ColorValue::None,
        "a colour writes bytes"
    );
    assert!(
        out.len() == before || out.ends_with(b"m"),
        "a colour escape ends with m"
    );
}

/// The five scope styles of one printer.
#[derive(Debug, Clone)]
pub struct Palette {
    /// File paths.
    pub path: Style,
    /// Line numbers.
    pub line: Style,
    /// Column numbers and byte offsets.
    pub column: Style,
    /// Matched text.
    pub matched: Style,
    /// The whole matching line.
    pub highlight: Style,
}

impl Palette {
    /// The `rg` defaults with every spec in `specs` replacing its scope. A later spec for the
    /// same scope wins.
    pub fn new(specs: &[ColorSpec]) -> Self {
        let mut resolved = [
            default_spec(ColorScope::Path),
            default_spec(ColorScope::Line),
            default_spec(ColorScope::Column),
            default_spec(ColorScope::Match),
            default_spec(ColorScope::Highlight),
        ];
        for spec in specs {
            assert!(
                scope_index(spec.scope) < resolved.len(),
                "a scope has a slot"
            );
            resolved[scope_index(spec.scope)] = *spec;
        }
        let [path, line, column, matched, highlight] = resolved.map(|spec| Style::from_spec(&spec));
        assert!(!path.open().is_empty() && !line.open().is_empty());
        assert!(column.is_none() || !column.open().is_empty());
        Self {
            path,
            line,
            column,
            matched,
            highlight,
        }
    }
}

fn scope_index(scope: ColorScope) -> usize {
    let index = scope_slot(scope);
    assert!(index < 5, "there are five scopes");
    assert!(
        scope_slot(ColorScope::Highlight) == 4,
        "slots follow the declaration order"
    );
    index
}

fn scope_slot(scope: ColorScope) -> usize {
    match scope {
        ColorScope::Path => 0,
        ColorScope::Line => 1,
        ColorScope::Column => 2,
        ColorScope::Match => 3,
        ColorScope::Highlight => 4,
    }
}

/// `rg`'s default for one scope: magenta paths, green line numbers, bold red matches.
fn default_spec(scope: ColorScope) -> ColorSpec {
    let mut spec = ColorSpec::plain(scope);
    match scope {
        ColorScope::Path => spec.foreground = ColorValue::Ansi(5),
        ColorScope::Line => spec.foreground = ColorValue::Ansi(2),
        ColorScope::Match => {
            spec.foreground = ColorValue::Ansi(1);
            spec.bold = true;
        }
        ColorScope::Column | ColorScope::Highlight => {}
    }
    assert!(
        spec.scope == scope,
        "the default is for the scope asked for"
    );
    assert!(
        scope != ColorScope::Match || spec.bold,
        "matches default to bold"
    );
    spec
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec_with(scope: ColorScope, edit: impl FnOnce(&mut ColorSpec)) -> ColorSpec {
        let mut spec = ColorSpec::plain(scope);
        edit(&mut spec);
        spec
    }

    #[test]
    fn defaults_match_rg() {
        let palette = Palette::new(&[]);
        assert_eq!(palette.path.open(), b"\x1b[0m\x1b[35m");
        assert_eq!(palette.line.open(), b"\x1b[0m\x1b[32m");
        assert_eq!(palette.matched.open(), b"\x1b[0m\x1b[1m\x1b[31m");
        assert_eq!(palette.column.open(), b"\x1b[0m");
        assert!(palette.column.is_none() && palette.highlight.is_none());
        assert!(!palette.matched.is_none());
    }

    #[test]
    fn styled_text_is_reset_attrs_text_reset() {
        let mut out = Vec::new();
        Palette::new(&[]).line.write(&mut out, b"12");
        assert_eq!(out, b"\x1b[0m\x1b[32m12\x1b[0m");
    }

    #[test]
    fn attribute_order_follows_termcolor() {
        let spec = spec_with(ColorScope::Path, |spec| {
            spec.bold = true;
            spec.italic = true;
            spec.underline = true;
            spec.foreground = ColorValue::Ansi(4);
            spec.background = ColorValue::Ansi(3);
        });
        assert_eq!(
            Style::from_spec(&spec).open(),
            b"\x1b[0m\x1b[1m\x1b[3m\x1b[4m\x1b[34m\x1b[43m"
        );
    }

    #[test]
    fn intense_and_extended_colours() {
        let spec = spec_with(ColorScope::Match, |spec| {
            spec.intense = true;
            spec.foreground = ColorValue::Ansi(1);
            spec.background = ColorValue::Ansi(100);
        });
        assert_eq!(
            Style::from_spec(&spec).open(),
            b"\x1b[0m\x1b[38;5;9m\x1b[48;5;100m"
        );
        let rgb = spec_with(ColorScope::Match, |spec| {
            spec.foreground = ColorValue::Rgb(0, 255, 7);
            spec.background = ColorValue::Rgb(16, 32, 48);
        });
        assert_eq!(
            Style::from_spec(&rgb).open(),
            b"\x1b[0m\x1b[38;2;0;255;7m\x1b[48;2;16;32;48m"
        );
    }

    #[test]
    fn a_spec_replaces_its_scope_and_the_last_one_wins() {
        let cleared = ColorSpec::plain(ColorScope::Match);
        let blue = spec_with(ColorScope::Match, |spec| {
            spec.background = ColorValue::Ansi(4);
        });
        let palette = Palette::new(&[cleared, blue]);
        assert_eq!(palette.matched.open(), b"\x1b[0m\x1b[44m");
        assert!(Palette::new(&[cleared]).matched.is_none());
        assert_eq!(Palette::new(&[cleared]).path.open(), b"\x1b[0m\x1b[35m");
    }
}
