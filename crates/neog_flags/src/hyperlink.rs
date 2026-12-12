//! `--hyperlink-format` and `--hostname-bin`.

use std::ffi::OsStr;
use std::process::Command;

use neog_common::{HyperlinkFormat, HyperlinkSegment, HyperlinkVariable};

use crate::values::to_text;

/// Named formats for editors and terminals, as `rg 16.0.0` lists them.
const ALIASES: [(&str, &str); 12] = [
    ("default", "file://{host}{path}"),
    ("none", ""),
    ("cursor", "cursor://file{path}:{line}:{column}"),
    ("file", "file://{host}{path}"),
    ("grep+", "grep+://{path}:{line}"),
    ("kitty", "file://{host}{path}#{line}"),
    (
        "macvim",
        "mvim://open?url=file://{path}&line={line}&column={column}",
    ),
    (
        "textmate",
        "txmt://open?url=file://{path}&line={line}&column={column}",
    ),
    ("vscode", "vscode://file{path}:{line}:{column}"),
    (
        "vscode-insiders",
        "vscode-insiders://file{path}:{line}:{column}",
    ),
    ("vscodium", "vscodium://file{path}:{line}:{column}"),
    ("zed", "zed://file{path}:{line}:{column}"),
];

const ALIAS_LIST: &str = "default, none, cursor, file, grep+, kitty, macvim, textmate, vscode, \
                          vscode-insiders, vscodium, zed";

fn invalid(detail: &str) -> String {
    assert!(!detail.is_empty(), "an error says what is wrong");
    assert!(!detail.ends_with('\n'));
    format!("invalid hyperlink format: {detail}")
}

fn parse_variable(name: &str) -> Result<HyperlinkVariable, String> {
    assert!(!name.contains('}'), "the caller cut at the closing brace");
    match name {
        "path" => Ok(HyperlinkVariable::Path),
        "line" => Ok(HyperlinkVariable::Line),
        "column" => Ok(HyperlinkVariable::Column),
        "host" => Ok(HyperlinkVariable::Host),
        "wslprefix" => Ok(HyperlinkVariable::WslPrefix),
        other => Err(invalid(&format!(
            "invalid hyperlink format variable: '{other}', choose from: path, line, column, \
             host, wslprefix"
        ))),
    }
}

/// Splits a format into literal text and `{variable}` references. `{{` and `}}` are literal
/// braces.
fn parse_segments(format: &str) -> Result<Vec<HyperlinkSegment>, String> {
    let mut segments = Vec::new();
    let mut literal: Vec<u8> = Vec::new();
    let mut rest = format;
    while let Some(character) = rest.chars().next() {
        let tail = &rest[character.len_utf8()..];
        match character {
            '{' if tail.starts_with('{') => {
                literal.push(b'{');
                rest = &tail[1..];
            }
            '{' => {
                let Some(close) = tail.find('}') else {
                    return Err(invalid(
                        "unclosed variable: found '{' without a corresponding '}' following it",
                    ));
                };
                if !literal.is_empty() {
                    segments.push(HyperlinkSegment::Literal(std::mem::take(&mut literal)));
                }
                segments.push(HyperlinkSegment::Variable(parse_variable(&tail[..close])?));
                rest = &tail[close + 1..];
            }
            '}' if tail.starts_with('}') => {
                literal.push(b'}');
                rest = &tail[1..];
            }
            '}' => {
                return Err(invalid(
                    "unopened variable: found '}' without a corresponding '{' preceding it",
                ));
            }
            other => {
                let mut buffer = [0_u8; 4];
                literal.extend_from_slice(other.encode_utf8(&mut buffer).as_bytes());
                rest = tail;
            }
        }
    }
    if !literal.is_empty() {
        segments.push(HyperlinkSegment::Literal(literal));
    }
    assert_eq!(format.is_empty(), segments.is_empty());
    assert!(segments.windows(2).all(|pair| {
        !matches!(
            pair,
            [HyperlinkSegment::Literal(_), HyperlinkSegment::Literal(_)]
        )
    }));
    Ok(segments)
}

fn has_variable(segments: &[HyperlinkSegment], wanted: HyperlinkVariable) -> bool {
    segments
        .iter()
        .any(|segment| matches!(segment, HyperlinkSegment::Variable(found) if *found == wanted))
}

/// A format must name a `{path}`, may use `{column}` only with `{line}`, and must begin with
/// a URL scheme such as `file:`.
fn validate(segments: &[HyperlinkSegment]) -> Result<(), String> {
    assert!(!segments.is_empty(), "an empty format was handled before");
    if !has_variable(segments, HyperlinkVariable::Path) {
        return Err(invalid(&format!(
            "at least a {{path}} variable is required in a hyperlink format, or otherwise use \
             a valid alias: {ALIAS_LIST}"
        )));
    }
    let column = has_variable(segments, HyperlinkVariable::Column);
    if column && !has_variable(segments, HyperlinkVariable::Line) {
        return Err(invalid(
            "the hyperlink format contains a {column} variable, but no {line} variable is \
             present",
        ));
    }
    let has_scheme = match segments.first() {
        Some(HyperlinkSegment::Literal(text)) => {
            let scheme_bytes = text
                .iter()
                .take_while(|byte| byte.is_ascii_alphanumeric() || (b'+'..=b'.').contains(byte))
                .count();
            scheme_bytes > 0 && text.get(scheme_bytes) == Some(&b':')
        }
        _ => false,
    };
    assert!(!has_scheme || matches!(segments.first(), Some(HyperlinkSegment::Literal(_))));
    if has_scheme {
        Ok(())
    } else {
        Err(invalid(
            "the hyperlink format must start with a valid URL scheme, i.e., [0-9A-Za-z+-.]+:",
        ))
    }
}

/// Parses `--hyperlink-format`: an alias, an empty string (no hyperlinks), or a format.
pub(crate) fn parse_hyperlink_format(value: &OsStr) -> Result<HyperlinkFormat, String> {
    let text = to_text(value)?;
    assert!(ALIASES.iter().all(|(name, _)| !name.is_empty()));
    let expanded = ALIASES
        .iter()
        .find(|(name, _)| *name == text)
        .map_or(text, |(_, format)| *format);
    if expanded.is_empty() {
        return Ok(HyperlinkFormat::default());
    }
    let segments = parse_segments(expanded)?;
    validate(&segments)?;
    assert!(
        HyperlinkFormat {
            segments: segments.clone()
        }
        .is_enabled()
    );
    Ok(HyperlinkFormat { segments })
}

/// True when the format has a `{host}` variable, so the hostname is worth looking up.
pub(crate) fn uses_host(format: &HyperlinkFormat) -> bool {
    has_variable(&format.segments, HyperlinkVariable::Host)
}

/// The hostname for `{host}`: the trimmed output of `--hostname-bin` when it runs and prints
/// something, else the machine's own name, else nothing.
pub(crate) fn resolve_hostname(hostname_bin: Option<&OsStr>) -> Vec<u8> {
    assert!(hostname_bin.is_none_or(|program| !program.as_encoded_bytes().contains(&0)));
    if let Some(program) = hostname_bin.filter(|program| !program.is_empty()) {
        let output = Command::new(program).output();
        if let Ok(output) = output.as_ref().map(|output| output.stdout.trim_ascii()) {
            if !output.is_empty() {
                return output.to_vec();
            }
        }
    }
    platform_hostname()
}

fn platform_hostname() -> Vec<u8> {
    for path in ["/proc/sys/kernel/hostname", "/etc/hostname"] {
        if let Ok(contents) = std::fs::read(path) {
            let name = contents.trim_ascii();
            if !name.is_empty() {
                return name.to_vec();
            }
        }
    }
    let from_env = std::env::var_os("HOSTNAME").or_else(|| std::env::var_os("COMPUTERNAME"));
    from_env
        .map(|name| name.to_string_lossy().into_owned().into_bytes())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::fmt::Write;

    fn parse(text: &str) -> Result<HyperlinkFormat, String> {
        parse_hyperlink_format(&OsString::from(text))
    }

    fn render(format: &HyperlinkFormat) -> String {
        let mut text = String::new();
        for segment in &format.segments {
            match segment {
                HyperlinkSegment::Literal(bytes) => text.push_str(&String::from_utf8_lossy(bytes)),
                HyperlinkSegment::Variable(variable) => {
                    write!(text, "<{variable:?}>").unwrap();
                }
            }
        }
        text
    }

    #[test]
    fn every_alias_parses_and_zed_is_present() {
        for (name, _) in ALIASES {
            assert!(parse(name).is_ok(), "{name}");
        }
        assert_eq!(
            render(&parse("zed").unwrap()),
            "zed://file<Path>:<Line>:<Column>"
        );
        assert!(!parse("none").unwrap().is_enabled());
        assert!(!parse("").unwrap().is_enabled());
        assert_eq!(render(&parse("default").unwrap()), "file://<Host><Path>");
    }

    #[test]
    fn braces_double_to_literals() {
        assert_eq!(
            render(&parse("file://{path}{{x}}").unwrap()),
            "file://<Path>{x}"
        );
    }

    #[test]
    fn bad_formats_are_rejected_in_rg_order() {
        let cases = [
            ("foo", "at least a {path}"),
            ("{path}{x}", "invalid hyperlink format variable"),
            ("{column}{path}", "{column} variable"),
            ("{path", "unclosed variable"),
            ("{path}}", "unopened variable"),
            ("{path}", "valid URL scheme"),
            ("{host}:{path}", "valid URL scheme"),
        ];
        for (text, needle) in cases {
            let error = parse(text).unwrap_err();
            assert!(error.contains(needle), "{text}: {error}");
        }
        assert!(parse("x:{path}:{line}:{column}{host}{wslprefix}").is_ok());
        assert!(uses_host(&parse("file").unwrap()));
        assert!(!uses_host(&parse("zed").unwrap()));
    }
}
