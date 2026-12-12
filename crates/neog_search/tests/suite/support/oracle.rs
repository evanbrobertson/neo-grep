//! Runs the pinned `rg 16.0.0` with `--json` and normalizes its events, so a search result
//! can be compared with the oracle byte for byte.

use std::path::Path;
use std::process::Command;

/// A parsed JSON value. Numbers are unsigned integers, which is all `rg` writes here.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Number(u64),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Json::Number(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_array(&self) -> &[Json] {
        match self {
            Json::Array(items) => items,
            _ => &[],
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn skip_space(&mut self) {
        while self.at < self.bytes.len() && self.bytes[self.at].is_ascii_whitespace() {
            self.at += 1;
        }
    }

    fn expect(&mut self, byte: u8) {
        self.skip_space();
        assert_eq!(self.bytes[self.at], byte, "unexpected byte at {}", self.at);
        self.at += 1;
    }

    fn value(&mut self) -> Json {
        self.skip_space();
        match self.bytes[self.at] {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => Json::String(self.string()),
            b'n' => self.literal("null", Json::Null),
            b't' => self.literal("true", Json::Bool(true)),
            b'f' => self.literal("false", Json::Bool(false)),
            _ => self.number(),
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Json {
        assert!(self.bytes[self.at..].starts_with(word.as_bytes()));
        self.at += word.len();
        value
    }

    fn number(&mut self) -> Json {
        let start = self.at;
        while self.at < self.bytes.len() && self.bytes[self.at].is_ascii_digit() {
            self.at += 1;
        }
        let text = std::str::from_utf8(&self.bytes[start..self.at]).expect("digits");
        Json::Number(text.parse().expect("an unsigned integer"))
    }

    fn object(&mut self) -> Json {
        self.expect(b'{');
        let mut fields = Vec::new();
        loop {
            self.skip_space();
            if self.bytes[self.at] == b'}' {
                self.at += 1;
                return Json::Object(fields);
            }
            if self.bytes[self.at] == b',' {
                self.at += 1;
                continue;
            }
            let key = self.string_after_space();
            self.expect(b':');
            fields.push((key, self.value()));
        }
    }

    fn array(&mut self) -> Json {
        self.expect(b'[');
        let mut items = Vec::new();
        loop {
            self.skip_space();
            if self.bytes[self.at] == b']' {
                self.at += 1;
                return Json::Array(items);
            }
            if self.bytes[self.at] == b',' {
                self.at += 1;
                continue;
            }
            items.push(self.value());
        }
    }

    fn string_after_space(&mut self) -> String {
        self.skip_space();
        self.string()
    }

    fn string(&mut self) -> String {
        assert_eq!(self.bytes[self.at], b'"');
        self.at += 1;
        let mut out = Vec::new();
        loop {
            let byte = self.bytes[self.at];
            self.at += 1;
            match byte {
                b'"' => return String::from_utf8(out).expect("utf-8 json"),
                b'\\' => self.escape(&mut out),
                other => out.push(other),
            }
        }
    }

    fn hex4(&mut self) -> u32 {
        let text = std::str::from_utf8(&self.bytes[self.at..self.at + 4]).expect("hex");
        self.at += 4;
        u32::from_str_radix(text, 16).expect("hex digits")
    }

    fn escape(&mut self, out: &mut Vec<u8>) {
        let code = self.bytes[self.at];
        self.at += 1;
        let decoded = match code {
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'u' => {
                let mut unit = self.hex4();
                if (0xD800..0xDC00).contains(&unit) {
                    self.at += 2;
                    let low = self.hex4();
                    unit = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                }
                char::from_u32(unit).expect("scalar value")
            }
            other => char::from(other),
        };
        let mut buffer = [0_u8; 4];
        out.extend_from_slice(decoded.encode_utf8(&mut buffer).as_bytes());
    }
}

pub fn parse_json(line: &str) -> Json {
    let mut parser = Parser {
        bytes: line.as_bytes(),
        at: 0,
    };
    parser.value()
}

fn base64(text: &str) -> Vec<u8> {
    let value = |byte: u8| -> u32 {
        match byte {
            b'A'..=b'Z' => u32::from(byte - b'A'),
            b'a'..=b'z' => u32::from(byte - b'a') + 26,
            b'0'..=b'9' => u32::from(byte - b'0') + 52,
            b'+' => 62,
            _ => 63,
        }
    };
    let mut out = Vec::new();
    let mut accumulator = 0_u32;
    let mut bits = 0;
    for byte in text.bytes().filter(|b| *b != b'=') {
        accumulator = (accumulator << 6) | value(byte);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((accumulator >> bits) & 0xFF) as u8);
        }
    }
    out
}

/// `{"text": ...}` or `{"bytes": base64}` as bytes.
fn data_bytes(data: &Json) -> Vec<u8> {
    if let Some(text) = data.get("text").and_then(Json::as_str) {
        return text.as_bytes().to_vec();
    }
    base64(data.get("bytes").and_then(Json::as_str).unwrap_or(""))
}

/// One printed line, normalized for comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub context: bool,
    pub number: Option<u64>,
    pub abs: u64,
    pub text: Vec<u8>,
    pub spans: Vec<(u64, u64)>,
}

/// What `rg --json` reported for one file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub lines: Vec<Line>,
    pub binary_offset: Option<u64>,
    pub matched_lines: u64,
    pub matches: u64,
    pub bytes_searched: u64,
    pub searches_with_match: u64,
    /// False when `rg` printed no `end` event, which it does for a file with no match.
    pub has_end: bool,
}

pub fn parse_report(stdout: &str) -> Report {
    let mut report = Report::default();
    for text in stdout.lines() {
        let event = parse_json(text);
        let kind = event.get("type").and_then(Json::as_str).unwrap_or("");
        let Some(data) = event.get("data") else {
            continue;
        };
        match kind {
            "match" | "context" => report.lines.push(Line {
                context: kind == "context",
                number: data.get("line_number").and_then(Json::as_u64),
                abs: data
                    .get("absolute_offset")
                    .and_then(Json::as_u64)
                    .unwrap_or(0),
                text: data_bytes(data.get("lines").unwrap_or(&Json::Null)),
                spans: data
                    .get("submatches")
                    .map_or(&[][..], Json::as_array)
                    .iter()
                    .map(|m| {
                        let start = m.get("start").and_then(Json::as_u64).unwrap_or(0);
                        (start, m.get("end").and_then(Json::as_u64).unwrap_or(0))
                    })
                    .collect(),
            }),
            "end" => {
                report.has_end = true;
                report.binary_offset = data.get("binary_offset").and_then(Json::as_u64);
                let stats = data.get("stats").unwrap_or(&Json::Null);
                let field = |name: &str| stats.get(name).and_then(Json::as_u64).unwrap_or(0);
                report.matched_lines = field("matched_lines");
                report.matches = field("matches");
                report.bytes_searched = field("bytes_searched");
                report.searches_with_match = field("searches_with_match");
            }
            _ => {}
        }
    }
    report
}

/// True when the `rg` on `PATH` is the pinned release.
pub fn available() -> bool {
    Command::new("rg")
        .arg("--version")
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).starts_with("ripgrep 16.0.0"))
}

/// Runs `rg --json` with `args` over `target` and parses the report.
pub fn run_rg(args: &[&str], target: &Path) -> Report {
    let output = Command::new("rg")
        .args(["--no-config", "--json", "--no-mmap", "-j", "1"])
        .args(args)
        .arg("--")
        .arg(target)
        .output()
        .expect("rg runs");
    parse_report(&String::from_utf8_lossy(&output.stdout))
}

/// Runs `rg` with `args` over `target` and returns its stdout.
pub fn run_rg_plain(args: &[&str], target: &Path) -> Vec<u8> {
    let output = Command::new("rg")
        .args(["--no-config", "--no-mmap", "-j", "1"])
        .args(args)
        .arg("--")
        .arg(target)
        .output()
        .expect("rg runs");
    output.stdout
}
