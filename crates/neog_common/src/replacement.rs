//! Parsed `-r/--replace` templates with the `$name` syntax of the `regex` crate.

use crate::arena::CaptureSlots;
use crate::types::MatchSpan;

/// One piece of a parsed replacement template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplacementSegment {
    /// Bytes copied as is.
    Literal(Vec<u8>),
    /// Capture group by index. Group 0 is the whole match.
    GroupIndex(u16),
    /// Capture group by name, not yet resolved to an index.
    GroupName(String),
}

/// What `ReplacementTemplate::interpolate` needs to expand one match.
#[derive(Debug, Clone, Copy)]
pub struct InterpolateContext<'a> {
    /// The line that holds the match. Spans are relative to it.
    pub line: &'a [u8],
    /// The whole match, used for group 0.
    pub match_span: MatchSpan,
    /// Index of this match in `captures`.
    pub match_index: usize,
    /// Capture groups for the line or batch.
    pub captures: &'a CaptureSlots,
}

/// A replacement template split into literal and group segments.
///
/// Syntax, as in `regex::Regex::replace`: `$$` is a literal `$`, `$N` and `${N}` are group
/// `N`, and `$name` and `${name}` are a named group. A bare `$name` reads the longest run of
/// `[0-9A-Za-z_]`, so `$1a` is the group named `1a`, not group 1 followed by `a`. A `$` that
/// starts no valid reference is a literal `$`. A group that does not exist or did not
/// participate expands to nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplacementTemplate {
    segments: Vec<ReplacementSegment>,
}

fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Turns the name bytes after a `$` into a segment. A pure number that fits `u16` is an
/// index. Anything else, including a number that overflows, is a name.
fn segment_for_name(name: &[u8]) -> ReplacementSegment {
    assert!(!name.is_empty());
    assert!(name.iter().copied().all(is_name_byte));
    let text = String::from_utf8_lossy(name).into_owned();
    if name.iter().all(u8::is_ascii_digit) {
        if let Ok(index) = text.parse::<u16>() {
            return ReplacementSegment::GroupIndex(index);
        }
    }
    ReplacementSegment::GroupName(text)
}

/// Parses the reference that starts at `rest[0] == b'$'`. Returns the segment and the number
/// of bytes it consumed, or `None` when the `$` is a literal.
fn parse_reference(rest: &[u8]) -> Option<(ReplacementSegment, usize)> {
    assert_eq!(rest.first(), Some(&b'$'));
    if rest.get(1) == Some(&b'{') {
        let name_len = rest[2..]
            .iter()
            .take_while(|byte| is_name_byte(**byte))
            .count();
        if name_len > 0 && rest.get(2 + name_len) == Some(&b'}') {
            return Some((segment_for_name(&rest[2..2 + name_len]), name_len + 3));
        }
        return None;
    }
    let name_len = rest[1..]
        .iter()
        .take_while(|byte| is_name_byte(**byte))
        .count();
    if name_len == 0 {
        return None;
    }
    Some((segment_for_name(&rest[1..=name_len]), name_len + 1))
}

fn flush_literal(segments: &mut Vec<ReplacementSegment>, literal: &mut Vec<u8>) {
    if !literal.is_empty() {
        segments.push(ReplacementSegment::Literal(std::mem::take(literal)));
    }
}

/// Merges adjacent literals and drops empty ones.
fn merge_literals(segments: Vec<ReplacementSegment>) -> Vec<ReplacementSegment> {
    let mut merged: Vec<ReplacementSegment> = Vec::with_capacity(segments.len());
    for segment in segments {
        match (merged.last_mut(), segment) {
            (_, ReplacementSegment::Literal(bytes)) if bytes.is_empty() => {}
            (Some(ReplacementSegment::Literal(previous)), ReplacementSegment::Literal(bytes)) => {
                previous.extend_from_slice(&bytes);
            }
            (_, segment) => merged.push(segment),
        }
    }
    merged
}

impl ReplacementTemplate {
    /// Parses `raw`. Never fails: an invalid reference is kept as literal text.
    pub fn parse(raw: &[u8]) -> Self {
        let mut segments = Vec::new();
        let mut literal = Vec::new();
        let mut index = 0;
        while index < raw.len() {
            let rest = &raw[index..];
            if rest[0] != b'$' {
                literal.push(rest[0]);
                index += 1;
            } else if rest.get(1) == Some(&b'$') {
                literal.push(b'$');
                index += 2;
            } else if let Some((segment, consumed)) = parse_reference(rest) {
                flush_literal(&mut segments, &mut literal);
                segments.push(segment);
                index += consumed;
            } else {
                literal.push(b'$');
                index += 1;
            }
        }
        flush_literal(&mut segments, &mut literal);
        assert!(index == raw.len());
        Self { segments }
    }

    /// The parsed segments in order.
    pub fn segments(&self) -> &[ReplacementSegment] {
        &self.segments
    }

    /// True when the template has no segments and so replaces a match with nothing.
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// Turns every named group into an index with `lookup`. A name that `lookup` does not
    /// know can never match, so it is removed and expands to nothing.
    pub fn resolve_capture_names(&mut self, lookup: impl Fn(&str) -> Option<u16>) {
        let segments = std::mem::take(&mut self.segments);
        let resolved = segments
            .into_iter()
            .map(|segment| match segment {
                ReplacementSegment::GroupName(name) => match lookup(&name) {
                    Some(index) => ReplacementSegment::GroupIndex(index),
                    None => ReplacementSegment::Literal(Vec::new()),
                },
                other => other,
            })
            .collect();
        self.segments = merge_literals(resolved);
        assert!(!self.has_unresolved_names());
    }

    /// True when a name has not been through `resolve_capture_names`.
    pub fn has_unresolved_names(&self) -> bool {
        self.segments
            .iter()
            .any(|segment| matches!(segment, ReplacementSegment::GroupName(_)))
    }

    /// True when expanding needs capture-group spans: a group above 0, or an unresolved name.
    pub fn uses_captures(&self) -> bool {
        self.segments.iter().any(|segment| match segment {
            ReplacementSegment::Literal(_) => false,
            ReplacementSegment::GroupIndex(index) => *index != 0,
            ReplacementSegment::GroupName(_) => true,
        })
    }

    /// Highest group index the template reads, or 0 when it reads none above the whole match.
    pub fn max_group_index(&self) -> u16 {
        let indexes = self.segments.iter().filter_map(|segment| match segment {
            ReplacementSegment::GroupIndex(index) => Some(*index),
            _ => None,
        });
        indexes.max().unwrap_or(0)
    }

    /// Appends the expansion of one match to `out`. It allocates only when `out` lacks room.
    pub fn interpolate(&self, context: &InterpolateContext<'_>, out: &mut Vec<u8>) {
        for segment in &self.segments {
            match segment {
                ReplacementSegment::Literal(bytes) => out.extend_from_slice(bytes),
                ReplacementSegment::GroupIndex(0) => {
                    out.extend_from_slice(context.match_span.slice_of(context.line).unwrap_or(&[]));
                }
                ReplacementSegment::GroupIndex(index) => {
                    let span = context.captures.get(context.match_index, *index);
                    out.extend_from_slice(
                        span.and_then(|span| span.slice_of(context.line))
                            .unwrap_or(&[]),
                    );
                }
                ReplacementSegment::GroupName(_) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ByteOffset;

    fn span(start: u32, end: u32) -> MatchSpan {
        MatchSpan::new(ByteOffset(start), ByteOffset(end))
    }

    fn literal(text: &str) -> ReplacementSegment {
        ReplacementSegment::Literal(text.as_bytes().to_vec())
    }

    fn name(text: &str) -> ReplacementSegment {
        ReplacementSegment::GroupName(text.to_owned())
    }

    fn expand(
        template: &ReplacementTemplate,
        line: &[u8],
        whole: MatchSpan,
        groups: &[Option<MatchSpan>],
    ) -> Vec<u8> {
        let mut captures = CaptureSlots::new(u16::try_from(groups.len()).unwrap());
        if !groups.is_empty() {
            captures.push_match_slots(groups);
        }
        let context = InterpolateContext {
            line,
            match_span: whole,
            match_index: 0,
            captures: &captures,
        };
        let mut out = Vec::new();
        template.interpolate(&context, &mut out);
        out
    }

    #[test]
    fn parses_plain_text_and_dollar_escape() {
        assert_eq!(
            ReplacementTemplate::parse(b"abc").segments(),
            [literal("abc")]
        );
        assert_eq!(
            ReplacementTemplate::parse(b"a$$b").segments(),
            [literal("a$b")]
        );
        assert_eq!(
            ReplacementTemplate::parse(b"$$1").segments(),
            [literal("$1")]
        );
        assert!(ReplacementTemplate::parse(b"").is_empty());
    }

    #[test]
    fn parses_numbered_and_named_references() {
        let parsed = ReplacementTemplate::parse(b"<$0|$1|${2}|$word|${w_1}>");
        assert_eq!(
            parsed.segments(),
            [
                literal("<"),
                ReplacementSegment::GroupIndex(0),
                literal("|"),
                ReplacementSegment::GroupIndex(1),
                literal("|"),
                ReplacementSegment::GroupIndex(2),
                literal("|"),
                name("word"),
                literal("|"),
                name("w_1"),
                literal(">"),
            ]
        );
    }

    #[test]
    fn bare_name_takes_the_longest_run() {
        assert_eq!(ReplacementTemplate::parse(b"$1a").segments(), [name("1a")]);
        assert_eq!(
            ReplacementTemplate::parse(b"${1}a").segments()[0],
            ReplacementSegment::GroupIndex(1)
        );
        assert_eq!(
            ReplacementTemplate::parse(b"$a-b").segments(),
            [name("a"), literal("-b")]
        );
        assert_eq!(
            ReplacementTemplate::parse(b"$99999").segments(),
            [name("99999")]
        );
    }

    #[test]
    fn invalid_references_stay_literal() {
        assert_eq!(ReplacementTemplate::parse(b"$").segments(), [literal("$")]);
        assert_eq!(
            ReplacementTemplate::parse(b"a$ b").segments(),
            [literal("a$ b")]
        );
        assert_eq!(
            ReplacementTemplate::parse(b"${").segments(),
            [literal("${")]
        );
        assert_eq!(
            ReplacementTemplate::parse(b"${}").segments(),
            [literal("${}")]
        );
        assert_eq!(
            ReplacementTemplate::parse(b"${a b}").segments(),
            [literal("${a b}")]
        );
        assert_eq!(
            ReplacementTemplate::parse(b"${ab").segments(),
            [literal("${ab")]
        );
    }

    #[test]
    fn non_utf8_literals_survive() {
        let parsed = ReplacementTemplate::parse(b"\xFF$1\xFE");
        assert_eq!(
            parsed.segments(),
            [
                ReplacementSegment::Literal(vec![0xFF]),
                ReplacementSegment::GroupIndex(1),
                ReplacementSegment::Literal(vec![0xFE]),
            ]
        );
    }

    #[test]
    fn resolves_names_and_drops_unknown_ones() {
        let mut template = ReplacementTemplate::parse(b"[${first}][${nope}]$0");
        assert!(template.uses_captures());
        assert!(template.has_unresolved_names());
        template.resolve_capture_names(|name| (name == "first").then_some(2));
        assert!(!template.has_unresolved_names());
        assert_eq!(
            template.segments(),
            [
                literal("["),
                ReplacementSegment::GroupIndex(2),
                literal("][]"),
                ReplacementSegment::GroupIndex(0),
            ]
        );
    }

    #[test]
    fn uses_captures_ignores_group_zero() {
        assert!(!ReplacementTemplate::parse(b"x${0}y").uses_captures());
        assert!(!ReplacementTemplate::parse(b"plain").uses_captures());
        assert!(ReplacementTemplate::parse(b"$1").uses_captures());
        assert!(ReplacementTemplate::parse(b"$n").uses_captures());
        assert_eq!(ReplacementTemplate::parse(b"$3 $1").max_group_index(), 3);
    }

    #[test]
    fn interpolates_whole_match_and_groups() {
        let line = b"key=value\n";
        let template = ReplacementTemplate::parse(b"$2:$1 [$0] $$ $3");
        let groups = [Some(span(0, 9)), Some(span(0, 3)), Some(span(4, 9)), None];
        let out = expand(&template, line, span(0, 9), &groups);
        assert_eq!(out, b"value:key [key=value] $ ");
    }

    #[test]
    fn interpolation_never_reads_outside_the_line() {
        let template = ReplacementTemplate::parse(b"<$0|$1>");
        let groups = [Some(span(0, 3)), Some(span(0, 99))];
        assert_eq!(expand(&template, b"abc", span(0, 99), &groups), b"<|>");
        assert_eq!(expand(&template, b"abc", span(1, 2), &[]), b"<b|>");
    }

    #[test]
    fn interpolation_appends_to_existing_output() {
        let template = ReplacementTemplate::parse(b"X");
        let mut out = b"pre-".to_vec();
        let captures = CaptureSlots::new(0);
        let context = InterpolateContext {
            line: b"",
            match_span: span(0, 0),
            match_index: 0,
            captures: &captures,
        };
        template.interpolate(&context, &mut out);
        assert_eq!(out, b"pre-X");
    }
}
