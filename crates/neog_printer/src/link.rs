//! OSC 8 hyperlinks for `--hyperlink-format`.
//!
//! Hyperlinks only appear on a colour-enabled printer, and they need the filesystem to
//! canonicalize each path. They are slow paths on purpose: the work is cold, and it allocates
//! (`std::fs::canonicalize` returns a `PathBuf`).

use neog_common::{HyperlinkFormat, HyperlinkSegment, HyperlinkVariable};

/// Starts a link. The URI follows, then [`OSC8_END`].
pub const OSC8_START: &[u8] = b"\x1b]8;;";

/// Ends the URI of a link opening, and is also the whole of a link closing after `OSC8_START`.
pub const OSC8_END: &[u8] = b"\x1b\\";

/// A parsed `--hyperlink-format` plus the values of its environment variables.
#[derive(Debug, Clone)]
pub struct LinkConfig {
    segments: Vec<HyperlinkSegment>,
    host: Vec<u8>,
    wsl_prefix: Vec<u8>,
    line_dependent: bool,
}

impl LinkConfig {
    /// `None` when `format` is empty, which disables hyperlinks.
    pub fn new(format: &HyperlinkFormat, host: &[u8]) -> Option<Self> {
        assert!(host.len() < 1 << 16, "a host name is short");
        if !format.is_enabled() {
            return None;
        }
        let line_dependent = format
            .segments
            .iter()
            .any(|segment| matches!(segment, HyperlinkSegment::Variable(HyperlinkVariable::Line)));
        Some(Self {
            segments: format.segments.clone(),
            host: host.to_vec(),
            wsl_prefix: wsl_prefix(),
            line_dependent,
        })
    }

    /// True when the URI changes from line to line, so each line needs its own link.
    pub fn is_line_dependent(&self) -> bool {
        self.line_dependent
    }

    /// Appends the URI for an already percent-encoded `path`. A missing line or column is 1.
    pub fn render(&self, path: &[u8], line: Option<u64>, column: Option<u64>, out: &mut Vec<u8>) {
        assert!(
            line != Some(0) && column != Some(0),
            "lines and columns are one-based"
        );
        let before = out.len();
        let mut digits = itoa::Buffer::new();
        for segment in &self.segments {
            match segment {
                HyperlinkSegment::Literal(bytes) => out.extend_from_slice(bytes),
                HyperlinkSegment::Variable(HyperlinkVariable::Path) => out.extend_from_slice(path),
                HyperlinkSegment::Variable(HyperlinkVariable::Host) => {
                    out.extend_from_slice(&self.host);
                }
                HyperlinkSegment::Variable(HyperlinkVariable::WslPrefix) => {
                    out.extend_from_slice(&self.wsl_prefix);
                }
                HyperlinkSegment::Variable(HyperlinkVariable::Line) => {
                    out.extend_from_slice(digits.format(line.unwrap_or(1)).as_bytes());
                }
                HyperlinkSegment::Variable(HyperlinkVariable::Column) => {
                    out.extend_from_slice(digits.format(column.unwrap_or(1)).as_bytes());
                }
            }
        }
        assert!(!self.segments.is_empty());
        assert!(out.len() > before, "a link format writes something");
    }
}

/// The `{wslprefix}` value: `wsl$/<distro>` under WSL, empty elsewhere.
fn wsl_prefix() -> Vec<u8> {
    let prefix = wsl_prefix_from(std::env::var_os("WSL_DISTRO_NAME"));
    assert!(
        prefix.is_empty() || prefix.starts_with(b"wsl$/"),
        "a WSL prefix names the share"
    );
    prefix
}

fn wsl_prefix_from(name: Option<std::ffi::OsString>) -> Vec<u8> {
    assert!(
        name.as_ref().is_none_or(|name| name.len() < 4096),
        "a distro name is short"
    );
    match name {
        Some(distro) if !distro.is_empty() => {
            let mut prefix = b"wsl$/".to_vec();
            prefix.extend_from_slice(distro.as_encoded_bytes());
            prefix
        }
        _ => Vec::new(),
    }
}

/// Canonicalizes `raw` and appends its percent-encoded form to `out`. Returns false, and
/// appends nothing, when the path cannot be made absolute.
#[cold]
#[inline(never)]
pub fn encode_path(raw: &[u8], out: &mut Vec<u8>) -> bool {
    assert!(!raw.contains(&0), "a path has no NUL");
    let before = out.len();
    let Some(canonical) = canonicalize(raw) else {
        return false;
    };
    if !canonical.starts_with(b"/") {
        return false;
    }
    percent_encode(&canonical, out);
    assert!(
        out.len() > before,
        "an absolute path encodes to at least its slash"
    );
    true
}

#[cfg(unix)]
fn canonicalize(raw: &[u8]) -> Option<Vec<u8>> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    assert!(!raw.is_empty(), "an empty path cannot be canonicalized");

    let path = std::path::Path::new(OsStr::from_bytes(raw));
    std::fs::canonicalize(path)
        .ok()
        .map(|canonical| canonical.into_os_string().into_vec())
}

#[cfg(not(unix))]
fn canonicalize(raw: &[u8]) -> Option<Vec<u8>> {
    let path = std::path::Path::new(std::str::from_utf8(raw).ok()?);
    let canonical = std::fs::canonicalize(path).ok()?;
    Some(canonical.to_string_lossy().replace('\\', "/").into_bytes())
}

/// Appends `input` with every byte outside `[0-9A-Za-z/:._~-]` escaped as `%XX`. Valid UTF-8
/// above ASCII is kept, except C1 controls, which could end the link.
fn percent_encode(input: &[u8], out: &mut Vec<u8>) {
    let before = out.len();
    for chunk in input.utf8_chunks() {
        let valid = chunk.valid().as_bytes();
        for (index, &byte) in valid.iter().enumerate() {
            let c1 = match byte {
                0xC2 => valid.get(index + 1).is_some_and(|&next| next <= 0x9F),
                0x80..=0x9F => index > 0 && valid[index - 1] == 0xC2,
                _ => false,
            };
            let keep = matches!(byte,
                b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'/' | b':' | b'-' | b'.' | b'_' | b'~'
                | 128..);
            if keep && !c1 {
                out.push(byte);
            } else {
                push_percent(out, byte);
            }
        }
        for &byte in chunk.invalid() {
            push_percent(out, byte);
        }
    }
    assert!(
        out.len() >= before + input.len(),
        "encoding never shrinks the path"
    );
    assert!(!out[before..].contains(&b' '), "a space is always escaped");
}

fn push_percent(out: &mut Vec<u8>, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push(b'%');
    out.push(HEX[usize::from(byte >> 4)]);
    out.push(HEX[usize::from(byte & 0x0F)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zed() -> LinkConfig {
        let segments = vec![
            HyperlinkSegment::Literal(b"zed://file".to_vec()),
            HyperlinkSegment::Variable(HyperlinkVariable::Path),
            HyperlinkSegment::Literal(b":".to_vec()),
            HyperlinkSegment::Variable(HyperlinkVariable::Line),
            HyperlinkSegment::Literal(b":".to_vec()),
            HyperlinkSegment::Variable(HyperlinkVariable::Column),
        ];
        LinkConfig::new(&HyperlinkFormat { segments }, b"host").unwrap()
    }

    #[test]
    fn empty_format_disables_links() {
        assert!(LinkConfig::new(&HyperlinkFormat::default(), b"").is_none());
    }

    #[test]
    fn render_fills_variables_and_defaults_to_one() {
        let config = zed();
        assert!(config.is_line_dependent());
        let mut out = Vec::new();
        config.render(b"/a/b", Some(7), Some(3), &mut out);
        assert_eq!(out, b"zed://file/a/b:7:3");
        out.clear();
        config.render(b"/a/b", None, None, &mut out);
        assert_eq!(out, b"zed://file/a/b:1:1");
    }

    #[test]
    fn host_and_prefix_variables_render() {
        let segments = vec![
            HyperlinkSegment::Literal(b"file://".to_vec()),
            HyperlinkSegment::Variable(HyperlinkVariable::Host),
            HyperlinkSegment::Variable(HyperlinkVariable::Path),
        ];
        let config = LinkConfig::new(&HyperlinkFormat { segments }, b"box").unwrap();
        assert!(!config.is_line_dependent());
        let mut out = Vec::new();
        config.render(b"/p", Some(9), None, &mut out);
        assert_eq!(out, b"file://box/p");
    }

    #[test]
    fn percent_encoding_matches_rg() {
        let mut out = Vec::new();
        percent_encode(b"/a b/c%d#e~f.g_h-i:j", &mut out);
        assert_eq!(out, b"/a%20b/c%25d%23e~f.g_h-i:j");
        out.clear();
        percent_encode("/caf\u{e9}".as_bytes(), &mut out);
        assert_eq!(out, "/caf\u{e9}".as_bytes());
        out.clear();
        percent_encode(b"/x\xffy\xc2\x85z", &mut out);
        assert_eq!(out, b"/x%FFy%C2%85z");
    }

    #[test]
    fn missing_paths_do_not_encode() {
        let mut out = Vec::new();
        assert!(!encode_path(b"/definitely/not/here/xyz", &mut out));
        assert!(out.is_empty());
        assert!(encode_path(b"/", &mut out));
        assert_eq!(out, b"/");
    }
}
