//! `--colors 'scope:attribute:value'`.
//!
//! The styles start from `rg`'s defaults and every argument edits one of them, so the
//! result for a scope is the style after all of its arguments, as `rg` merges them.

use std::ffi::OsStr;

use neog_common::{ColorScope, ColorSpec, ColorValue};

use crate::values::to_text;

/// Scopes in the order of the style array.
pub(crate) const SCOPES: [ColorScope; 5] = [
    ColorScope::Path,
    ColorScope::Line,
    ColorScope::Column,
    ColorScope::Match,
    ColorScope::Highlight,
];

/// The names of the colours `termcolor` knows, with their ANSI indexes.
const NAMED_COLORS: [(&str, u8); 8] = [
    ("black", 0),
    ("red", 1),
    ("green", 2),
    ("yellow", 3),
    ("blue", 4),
    ("magenta", 5),
    ("cyan", 6),
    ("white", 7),
];

const FORMAT_HELP: &str =
    "Valid format is '(path|line|column|match|highlight):(fg|bg|style):(value)'.";

/// The style `rg` uses for a scope when no `--colors` argument touches it.
fn default_spec(scope: ColorScope) -> ColorSpec {
    let mut spec = ColorSpec::plain(scope);
    match scope {
        ColorScope::Path => spec.foreground = ColorValue::Ansi(5),
        ColorScope::Line | ColorScope::Column => spec.foreground = ColorValue::Ansi(2),
        ColorScope::Match => {
            spec.foreground = ColorValue::Ansi(1);
            spec.bold = true;
        }
        ColorScope::Highlight => {}
    }
    assert_eq!(spec.scope, scope);
    assert!(
        !spec.intense && !spec.underline && !spec.italic,
        "rg defaults only bold"
    );
    spec
}

/// The default style of every scope, in `SCOPES` order.
pub(crate) fn default_specs() -> [ColorSpec; 5] {
    let specs = SCOPES.map(default_spec);
    assert!(
        specs
            .iter()
            .zip(SCOPES)
            .all(|(spec, scope)| spec.scope == scope)
    );
    assert_eq!(specs[3].scope, ColorScope::Match);
    specs
}

/// Position of a scope in the style array.
fn scope_index(scope: ColorScope) -> usize {
    let index = SCOPES.iter().position(|candidate| *candidate == scope);
    assert!(index.is_some(), "every scope is in the table");
    let index = index.unwrap_or(0);
    assert_eq!(SCOPES[index], scope);
    index
}

fn parse_scope(text: &str) -> Result<ColorScope, String> {
    assert!(!text.contains(':'), "the caller split on colons");
    let scope = match text {
        "path" => ColorScope::Path,
        "line" => ColorScope::Line,
        "column" => ColorScope::Column,
        "match" => ColorScope::Match,
        "highlight" => ColorScope::Highlight,
        other => {
            return Err(format!(
                "unrecognized output type '{other}'. Choose from: path, line, column, match, \
                 highlight."
            ));
        }
    };
    assert!(SCOPES.contains(&scope));
    assert_eq!(SCOPES[scope_index(scope)], scope);
    Ok(scope)
}

/// A decimal or `0x` hexadecimal byte.
fn parse_byte(text: &str) -> Option<u8> {
    assert!(!text.contains(','), "the caller split on commas");
    let parsed = match text.strip_prefix("0x") {
        Some(hex) => u8::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    };
    assert!(parsed.is_none() || !text.is_empty());
    parsed
}

/// A colour name, a 256-colour index, or an `r,g,b` triple.
fn parse_color(text: &str) -> Result<ColorValue, String> {
    assert!(!text.contains(':'), "the caller split on colons");
    let lowered = text.to_ascii_lowercase();
    if let Some((_, index)) = NAMED_COLORS.iter().find(|(name, _)| *name == lowered) {
        return Ok(ColorValue::Ansi(*index));
    }
    let codes: Vec<&str> = text.split(',').collect();
    let bytes: Vec<Option<u8>> = codes.iter().map(|code| parse_byte(code)).collect();
    assert_eq!(codes.len(), bytes.len());
    assert!(
        !text.is_empty() || bytes.iter().all(Option::is_none),
        "empty is no colour"
    );
    match (codes.len(), bytes.as_slice()) {
        (1, [Some(index)]) => Ok(ColorValue::Ansi(*index)),
        (3, [Some(red), Some(green), Some(blue)]) => Ok(ColorValue::Rgb(*red, *green, *blue)),
        (1, _) if text.chars().all(|character| character.is_ascii_hexdigit()) => Err(format!(
            "unrecognized ansi256 color number, should be '[0-255]' (or a hex number), but is \
             '{text}'"
        )),
        (1, _) => Err(format!(
            "unrecognized color name '{text}'. Choose from: black, blue, green, red, cyan, \
             magenta, yellow, white"
        )),
        _ => Err(format!(
            "unrecognized rgb color triple, should be '[0-255],[0-255],[0-255]' (or a hex \
             triple), but is '{text}'"
        )),
    }
}

/// Applies one `style` word, such as `bold` or `nounderline`.
fn apply_style(spec: &mut ColorSpec, word: &str) -> Result<(), String> {
    let before = *spec;
    assert!(!word.contains(':'), "the caller split on colons");
    match word {
        "bold" => spec.bold = true,
        "nobold" => spec.bold = false,
        "intense" => spec.intense = true,
        "nointense" => spec.intense = false,
        "underline" => spec.underline = true,
        "nounderline" => spec.underline = false,
        "italic" => spec.italic = true,
        "noitalic" => spec.italic = false,
        other => {
            return Err(format!(
                "unrecognized style attribute '{other}'. Choose from: nobold, bold, \
                 nointense, intense, nounderline, underline, noitalic, italic."
            ));
        }
    }
    assert_eq!(
        (before.foreground, before.background),
        (spec.foreground, spec.background)
    );
    Ok(())
}

/// Applies one `--colors` argument to the style array.
pub(crate) fn apply_color_arg(specs: &mut [ColorSpec; 5], arg: &OsStr) -> Result<(), String> {
    let text = to_text(arg)?;
    let pieces: Vec<&str> = text.split(':').collect();
    let invalid = || format!("invalid color spec format: '{text}'. {FORMAT_HELP}");
    if pieces.len() <= 1 || pieces.len() > 3 {
        return Err(invalid());
    }
    let scope = parse_scope(pieces[0])?;
    let spec = &mut specs[scope_index(scope)];
    assert_eq!(spec.scope, scope, "the array is in scope order");
    match (pieces[1], pieces.get(2)) {
        ("none", _) => *spec = ColorSpec::plain(scope),
        ("fg", Some(value)) => spec.foreground = parse_color(value)?,
        ("bg", Some(value)) => spec.background = parse_color(value)?,
        ("style", Some(value)) => apply_style(spec, value)?,
        ("fg" | "bg" | "style", None) => return Err(invalid()),
        (other, _) => {
            return Err(format!(
                "unrecognized spec type '{other}'. Choose from: fg, bg, style, none."
            ));
        }
    }
    assert_eq!(spec.scope, scope, "an edit never changes the scope");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn apply(specs: &mut [ColorSpec; 5], text: &str) -> Result<(), String> {
        apply_color_arg(specs, &OsString::from(text))
    }

    #[test]
    fn named_numeric_and_rgb_colors() {
        let mut specs = default_specs();
        apply(&mut specs, "match:fg:blue").unwrap();
        apply(&mut specs, "line:bg:0x10").unwrap();
        apply(&mut specs, "path:fg:0,128,255").unwrap();
        apply(&mut specs, "column:fg:0x0,0x80,0xFF").unwrap();
        assert_eq!(specs[3].foreground, ColorValue::Ansi(4));
        assert!(specs[3].bold, "the default bold survives a colour change");
        assert_eq!(specs[1].background, ColorValue::Ansi(16));
        assert_eq!(specs[0].foreground, ColorValue::Rgb(0, 128, 255));
        assert_eq!(specs[2].foreground, ColorValue::Rgb(0, 128, 255));
    }

    #[test]
    fn none_clears_and_styles_toggle() {
        let mut specs = default_specs();
        apply(&mut specs, "match:none").unwrap();
        assert_eq!(specs[3], ColorSpec::plain(ColorScope::Match));
        apply(&mut specs, "highlight:style:underline").unwrap();
        apply(&mut specs, "highlight:style:italic").unwrap();
        apply(&mut specs, "highlight:style:noitalic").unwrap();
        assert!(specs[4].underline && !specs[4].italic);
    }

    #[test]
    fn bad_specs_name_the_problem() {
        let mut specs = default_specs();
        for (text, needle) in [
            ("foo", "invalid color spec format"),
            ("", "invalid color spec format"),
            ("match:fg", "invalid color spec format"),
            ("foo:fg:red", "unrecognized output type"),
            ("match:bar:red", "unrecognized spec type"),
            ("match:style:bar", "unrecognized style attribute"),
            ("match:fg:zzz", "unrecognized color name"),
            ("match:fg:256", "unrecognized ansi256"),
            ("match:fg:1,2", "unrecognized rgb"),
        ] {
            let error = apply(&mut specs, text).unwrap_err();
            assert!(error.contains(needle), "{text}: {error}");
        }
        assert_eq!(specs, default_specs(), "a bad argument changes nothing");
    }
}
