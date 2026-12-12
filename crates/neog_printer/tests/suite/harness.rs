//! A tiny literal-needle searcher that drives a printer the way `neog_search` will, and the
//! golden-file plumbing that compares the output with `rg 16.0.0`.
//!
//! Golden files are `rg` output. Set `NEOG_REGEN_GOLDEN=1` to rewrite them by running
//! `/usr/bin/rg` in `tests/fixtures`. A normal run only reads them.

use std::io::Write;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use neog_common::{
    BinaryMode, ByteOffset, CaptureSlots, FileOffset, FileStats, LINE_FLAG_FINAL, LineKind,
    LineMatchRecord, LineNumber, MatchBatchView, MatchLineView, MatchSpan, PrinterSink,
    SearchStats, SearchTarget,
};

/// Unwraps an `Option`, with a message when it is `None`.
pub fn must<T>(value: Option<T>, what: &str) -> T {
    match value {
        Some(value) => value,
        None => panic!("{what}"),
    }
}

/// Unwraps a `Result`, with the error in the message.
pub fn ok<T, E: std::fmt::Debug>(value: Result<T, E>, what: &str) -> T {
    match value {
        Ok(value) => value,
        Err(error) => panic!("{what}: {error:?}"),
    }
}

pub fn to_u32(value: usize) -> u32 {
    ok(u32::try_from(value), "fits u32")
}

pub fn to_u64(value: usize) -> u64 {
    ok(u64::try_from(value), "fits u64")
}

/// One input of a simulated run.
#[derive(Clone, Copy)]
pub struct Input {
    pub name: &'static str,
    pub bytes: &'static [u8],
    pub explicit: bool,
    pub stdin: bool,
}

impl Input {
    /// A file named on the command line.
    pub const fn file(name: &'static str, bytes: &'static [u8]) -> Self {
        Self {
            name,
            bytes,
            explicit: true,
            stdin: false,
        }
    }

    /// A file found by a directory walk.
    pub const fn walked(name: &'static str, bytes: &'static [u8]) -> Self {
        Self {
            name,
            bytes,
            explicit: false,
            stdin: false,
        }
    }

    /// Standard input.
    pub const fn stdin(bytes: &'static [u8]) -> Self {
        Self {
            name: "<stdin>",
            bytes,
            explicit: true,
            stdin: true,
        }
    }
}

/// What the simulated search does.
#[derive(Clone, Copy)]
pub struct Search {
    pub needle: &'static str,
    pub invert: bool,
    pub before: usize,
    pub after: usize,
    pub passthru: bool,
    pub null_data: bool,
    pub binary: BinaryMode,
    pub line_numbers: bool,
    /// Count at least one match per matched line, as `rg`'s summary printer does.
    pub at_least_one: bool,
}

impl Default for Search {
    fn default() -> Self {
        Self {
            needle: "foo",
            invert: false,
            before: 0,
            after: 0,
            passthru: false,
            null_data: false,
            binary: BinaryMode::Quit,
            line_numbers: true,
            at_least_one: false,
        }
    }
}

impl Search {
    fn terminator(&self) -> u8 {
        if self.null_data { 0 } else { b'\n' }
    }

    fn has_context(&self) -> bool {
        self.before > 0 || self.after > 0 || self.passthru
    }
}

fn span(start: usize, end: usize) -> MatchSpan {
    must(MatchSpan::from_range(start, end), "a valid span")
}

type Found = (Vec<MatchSpan>, Vec<Option<MatchSpan>>);

/// The spans of `needle` in `line`, leftmost and non-overlapping. A `(` and `)` in the needle
/// mark capture group 1 and do not take part in the match.
fn find_spans(line: &[u8], needle: &str) -> Found {
    let (literal, group) = split_group(needle);
    let mut spans = Vec::new();
    let mut groups = Vec::new();
    let mut at = 0;
    while !literal.is_empty() && at + literal.len() <= line.len() {
        if &line[at..at + literal.len()] == literal.as_bytes() {
            spans.push(span(at, at + literal.len()));
            groups.push(group.map(|(from, to)| span(at + from, at + to)));
            at += literal.len();
        } else {
            at += 1;
        }
    }
    (spans, groups)
}

fn split_group(needle: &str) -> (String, Option<(usize, usize)>) {
    match (needle.find('('), needle.find(')')) {
        (Some(open), Some(close)) => {
            let literal = format!(
                "{}{}{}",
                &needle[..open],
                &needle[open + 1..close],
                &needle[close + 1..]
            );
            (literal, Some((open, close - 1)))
        }
        _ => (needle.to_owned(), None),
    }
}

struct Line<'a> {
    bytes: &'a [u8],
    start: usize,
    number: u64,
}

fn split_lines(bytes: &[u8], term: u8) -> Vec<Line<'_>> {
    let mut lines = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        let end = bytes[start..]
            .iter()
            .position(|&byte| byte == term)
            .map_or(bytes.len(), |index| start + index + 1);
        let number = to_u64(lines.len()) + 1;
        lines.push(Line {
            bytes: &bytes[start..end],
            start,
            number,
        });
        start = end;
    }
    lines
}

fn content(line: &[u8], term: u8) -> &[u8] {
    if line.last() == Some(&term) {
        &line[..line.len() - 1]
    } else {
        line
    }
}

/// Which lines print and how: matches, context, and group breaks.
enum Entry {
    Match(usize),
    Context(usize),
    Break,
}

fn plan(search: &Search, hits: &[bool]) -> Vec<Entry> {
    if search.passthru {
        let entry = |(index, &hit): (usize, &bool)| {
            if hit {
                Entry::Match(index)
            } else {
                Entry::Context(index)
            }
        };
        return hits.iter().enumerate().map(entry).collect();
    }
    let before = if search.passthru {
        usize::MAX
    } else {
        search.before
    };
    let after = if search.passthru {
        usize::MAX
    } else {
        search.after
    };
    let mut plan = Vec::new();
    let mut printed_to: Option<usize> = None;
    let mut after_left = 0_usize;
    for (index, &hit) in hits.iter().enumerate() {
        if hit {
            let first = index.saturating_sub(before.min(index));
            let first = printed_to.map_or(first, |done| first.max(done + 1));
            if search.has_context() && !search.passthru {
                if let Some(done) = printed_to {
                    if first > done + 1 {
                        plan.push(Entry::Break);
                    }
                }
            }
            plan.extend((first..index).map(Entry::Context));
            plan.push(Entry::Match(index));
            printed_to = Some(index);
            after_left = after;
        } else if after_left > 0 {
            plan.push(Entry::Context(index));
            printed_to = Some(index);
            after_left -= 1;
        }
    }
    plan
}

/// Runs the search over `inputs`, drives `printer`, and returns everything it wrote.
pub fn run<P: PrinterSink>(printer: &mut P, inputs: &[Input], search: &Search) -> Vec<u8> {
    let mut out = Vec::new();
    let mut total = SearchStats::default();
    for input in inputs {
        let stats = run_file(printer, input, search, &mut out);
        total.add_file(&stats);
    }
    printer.finish(&total, &mut out);
    out
}

fn run_file<P: PrinterSink>(
    printer: &mut P,
    input: &Input,
    search: &Search,
    out: &mut Vec<u8>,
) -> FileStats {
    let path = Path::new(input.name);
    let target = if input.stdin {
        SearchTarget::stdin()
    } else if input.explicit {
        SearchTarget::explicit(path)
    } else {
        SearchTarget::walked(path, None)
    };
    printer.begin_file(&target, out);
    let mode = target.binary_mode(search.binary);
    let nul = if search.null_data || mode == BinaryMode::Text {
        None
    } else {
        input.bytes.iter().position(|&byte| byte == 0)
    };
    let mut stats = FileStats::started();
    stats.bytes_searched = to_u64(input.bytes.len());
    let nul_offset = nul.map(|offset| FileOffset(to_u64(offset)));
    if let Some(offset) = nul {
        stats.bytes_searched = to_u64(offset);
    }
    if let Some(offset) = nul_offset {
        if mode == BinaryMode::Quit {
            stats.bytes_searched = 0;
            printer.end_file(nul_offset, &stats, out);
            return stats;
        }
        printer.on_binary_detected(offset);
    }
    emit_matches(printer, input, search, &mut stats, out);
    printer.end_file(nul_offset, &stats, out);
    stats
}

/// The records of one file, in output order, with their spans and capture groups.
struct Planned {
    records: Vec<LineMatchRecord>,
    spans: Vec<MatchSpan>,
    captures: CaptureSlots,
}

fn build_records(input: &Input, search: &Search, stats: &mut FileStats) -> Planned {
    let term = search.terminator();
    let lines = split_lines(input.bytes, term);
    let found: Vec<Found> = lines
        .iter()
        .map(|line| find_spans(content(line.bytes, term), search.needle))
        .collect();
    let hits: Vec<bool> = found
        .iter()
        .map(|(spans, _)| spans.is_empty() == search.invert)
        .collect();
    let mut planned = Planned {
        records: Vec::new(),
        spans: Vec::new(),
        captures: CaptureSlots::new(2),
    };
    for entry in plan(search, &hits) {
        let (kind, index) = match entry {
            Entry::Match(index) => (LineKind::Match, index),
            Entry::Context(index) => (LineKind::Context, index),
            Entry::Break => {
                planned.records.push(separator());
                continue;
            }
        };
        let line = &lines[index];
        let (spans, groups) = &found[index];
        let with_spans = (kind == LineKind::Context) == search.invert;
        let start = planned.spans.len();
        if with_spans {
            for (found_span, group) in spans.iter().zip(groups) {
                planned.spans.push(*found_span);
                planned
                    .captures
                    .push_match_slots(&[Some(*found_span), *group]);
            }
        }
        if kind == LineKind::Match {
            let counted = if search.invert {
                0
            } else {
                to_u64(spans.len())
            };
            let matches = if search.at_least_one {
                counted.max(1)
            } else {
                counted
            };
            stats.record_matched_line(matches);
        }
        planned.records.push(LineMatchRecord {
            line_start_bytes: ByteOffset(to_u32(line.start)),
            line_end_bytes: ByteOffset(to_u32(line.start + line.bytes.len())),
            submatch_start_index: to_u32(start),
            submatch_count: ok(u16::try_from(planned.spans.len() - start), "fits u16"),
            kind,
            flags: LINE_FLAG_FINAL,
            line_number: LineNumber(if search.line_numbers { line.number } else { 0 }),
            absolute_offset_bytes: FileOffset(to_u64(line.start)),
        });
    }
    planned
}

fn emit_matches<P: PrinterSink>(
    printer: &mut P,
    input: &Input,
    search: &Search,
    stats: &mut FileStats,
    out: &mut Vec<u8>,
) {
    let planned = build_records(input, search, stats);
    if planned.records.is_empty() {
        return;
    }
    if search.has_context() {
        let batch = MatchBatchView {
            chunk: input.bytes,
            records: &planned.records,
            spans: &planned.spans,
            captures: &planned.captures,
        };
        printer.write_batch(&batch, out);
        return;
    }
    for record in &planned.records {
        let line = must(record.line_of(input.bytes), "line in chunk");
        let spans = must(record.spans_of(&planned.spans), "spans in slab");
        let view = MatchLineView {
            line,
            line_number: NonZeroU64::new(record.line_number.0),
            absolute_offset_bytes: record.absolute_offset_bytes,
            first_span: spans.first().copied(),
            extra_spans: spans.get(1..).unwrap_or(&[]),
            flags: LINE_FLAG_FINAL,
        };
        let mut line_captures = CaptureSlots::new(2);
        let base = ok(usize::try_from(record.submatch_start_index), "fits usize");
        for index in 0..spans.len() {
            let slots = [
                planned.captures.get(base + index, 0),
                planned.captures.get(base + index, 1),
            ];
            line_captures.push_match_slots(&slots);
        }
        printer.write_match_line(&view, &line_captures, out);
    }
}

fn separator() -> LineMatchRecord {
    LineMatchRecord {
        line_start_bytes: ByteOffset(0),
        line_end_bytes: ByteOffset(0),
        submatch_start_index: 0,
        submatch_count: 0,
        kind: LineKind::Separator,
        flags: LINE_FLAG_FINAL,
        line_number: LineNumber(0),
        absolute_offset_bytes: FileOffset(0),
    }
}

/// The package directory, canonicalized the way `rg` resolves a hyperlink path.
pub fn crate_root() -> PathBuf {
    ok(
        std::fs::canonicalize(env!("CARGO_MANIFEST_DIR")),
        "canonical crate root",
    )
}

pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

pub fn golden_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
        .join(format!("{name}.out"))
}

/// Runs `/usr/bin/rg` in the fixtures directory and returns its stdout.
fn run_rg(args: &[&str], stdin: Option<&[u8]>) -> Vec<u8> {
    let from_root = args.iter().any(|arg| arg.contains("tests/fixtures/"));
    let dir = if from_root {
        crate_root()
    } else {
        fixtures_dir()
    };
    let spawned = Command::new("/usr/bin/rg")
        .args(["--no-config", "-j1", "--sort", "path"])
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn();
    let mut child = ok(spawned, "spawn rg");
    let mut pipe = must(child.stdin.take(), "rg stdin");
    ok(pipe.write_all(stdin.unwrap_or(b"")), "write rg stdin");
    drop(pipe);
    ok(child.wait_with_output(), "wait for rg").stdout
}

/// The `rg` output for `args`: read from `tests/golden/<name>.out`, or produced by running
/// `/usr/bin/rg` when `NEOG_REGEN_GOLDEN` is set.
pub fn golden(name: &str, args: &[&str], stdin: Option<&[u8]>) -> Vec<u8> {
    let path = golden_path(name);
    if std::env::var_os("NEOG_REGEN_GOLDEN").is_some() {
        let stdout = run_rg(args, stdin);
        let portable = replace_bytes(&stdout, root_bytes().as_slice(), b"@ROOT@");
        ok(std::fs::write(&path, portable), "write golden");
        return stdout;
    }
    let stored = ok(std::fs::read(&path), "read golden");
    replace_bytes(&stored, b"@ROOT@", root_bytes().as_slice())
}

fn root_bytes() -> Vec<u8> {
    crate_root().into_os_string().into_encoded_bytes()
}

fn replace_bytes(haystack: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(haystack.len());
    let mut at = 0;
    while at < haystack.len() {
        if haystack[at..].starts_with(from) {
            result.extend_from_slice(to);
            at += from.len();
        } else {
            result.push(haystack[at]);
            at += 1;
        }
    }
    result
}

/// Replaces every timing in `output` with a fixed token, so two runs can compare equal.
pub fn normalize_times(output: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(output).into_owned();
    let mut result = String::new();
    for line in text.split_inclusive('\n') {
        result.push_str(&normalize_line(line));
    }
    result.into_bytes()
}

fn normalize_line(line: &str) -> String {
    if line.ends_with(" seconds spent searching\n") || line.ends_with(" seconds total\n") {
        let tail = line.split_once(' ').map_or("", |(_, rest)| rest);
        return format!("T {tail}");
    }
    let mut line = line.to_owned();
    for key in ["\"human\":\"", "\"nanos\":", "\"secs\":"] {
        while let Some(at) = find_unnormalized(&line, key) {
            let value_start = at + key.len();
            let value_end = line[value_start..]
                .find(['"', ',', '}'])
                .map_or(line.len(), |end| value_start + end);
            line.replace_range(value_start..value_end, "T");
        }
    }
    line
}

fn find_unnormalized(line: &str, key: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(found) = line[from..].find(key) {
        let at = from + found;
        if !line[at + key.len()..].starts_with('T') {
            return Some(at);
        }
        from = at + key.len();
    }
    None
}

/// Shows two byte strings side by side in a failure.
pub fn assert_bytes_eq(actual: &[u8], expected: &[u8], what: &str) {
    assert!(
        actual == expected,
        "{what}\n--- actual ({} bytes)\n{:?}\n--- expected ({} bytes)\n{:?}\n",
        actual.len(),
        String::from_utf8_lossy(actual),
        expected.len(),
        String::from_utf8_lossy(expected),
    );
}
