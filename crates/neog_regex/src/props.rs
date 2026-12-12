//! Facts about a compiled pattern that the search loop uses to pick fast paths.
//!
//! They are computed on the final HIR, after line-terminator stripping and anchor lowering,
//! so they describe what the engine can really match.

use regex_syntax::hir::{Class, Hir, HirKind};

/// What a pattern can and cannot match. Every field is conservative: `true` means "might".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatternProps {
    /// A match can contain the line terminator byte (`\n`, or NUL under `--null-data`).
    pub can_match_line_term: bool,
    /// A match can contain `\r`.
    pub can_match_cr: bool,
    /// A match can be empty.
    pub can_match_empty: bool,
    /// The pattern has a `^` or `$` line anchor, `-x` included.
    pub has_line_anchors: bool,
    /// The pattern has a `\A` or `\z` text anchor that was not lowered to a line anchor.
    pub has_text_anchors: bool,
    /// Explicit capture groups, not counting group 0 (the whole match).
    pub capture_group_count: u16,
}

impl PatternProps {
    /// Capture groups per match including group 0, the size `CaptureSlots` wants.
    pub fn slot_group_count(&self) -> u16 {
        self.capture_group_count.saturating_add(1)
    }

    /// Computes the properties of `hir` for a search whose line terminator is `line_term`.
    pub fn analyze(hir: &Hir, line_term: u8) -> Self {
        let properties = hir.properties();
        let looks = properties.look_set();
        let groups = u16::try_from(properties.explicit_captures_len()).unwrap_or(u16::MAX);
        let props = Self {
            can_match_line_term: can_match_byte(hir, line_term),
            can_match_cr: can_match_byte(hir, b'\r'),
            can_match_empty: properties.minimum_len() == Some(0),
            has_line_anchors: looks.contains_anchor_line(),
            has_text_anchors: looks.contains_anchor_haystack(),
            capture_group_count: groups,
        };
        assert!(!props.can_match_empty || properties.minimum_len() == Some(0));
        assert!(props.slot_group_count() >= 1);
        props
    }
}

/// True when some match of `hir` can contain `byte`.
pub fn can_match_byte(hir: &Hir, byte: u8) -> bool {
    match hir.kind() {
        HirKind::Empty | HirKind::Look(_) => false,
        HirKind::Literal(literal) => literal.0.contains(&byte),
        HirKind::Class(Class::Unicode(class)) => {
            byte.is_ascii()
                && class.ranges().iter().any(|range| {
                    range.start() <= char::from(byte) && char::from(byte) <= range.end()
                })
        }
        HirKind::Class(Class::Bytes(class)) => class
            .ranges()
            .iter()
            .any(|range| range.start() <= byte && byte <= range.end()),
        HirKind::Repetition(repetition) => can_match_byte(&repetition.sub, byte),
        HirKind::Capture(capture) => can_match_byte(&capture.sub, byte),
        HirKind::Concat(subs) | HirKind::Alternation(subs) => {
            subs.iter().any(|sub| can_match_byte(sub, byte))
        }
    }
}

#[cfg(test)]
mod tests {
    use regex_syntax::ParserBuilder;

    use super::*;

    fn parse(pattern: &str) -> Hir {
        ParserBuilder::new()
            .utf8(false)
            .build()
            .parse(pattern)
            .unwrap()
    }

    #[test]
    fn detects_line_terminator_in_literals_and_classes() {
        assert!(can_match_byte(&parse(r"a\nb"), b'\n'));
        assert!(can_match_byte(&parse(r"[^a]"), b'\n'));
        assert!(!can_match_byte(&parse(r"[a-z]+"), b'\n'));
        assert!(can_match_byte(&parse(r"(?s:.)"), b'\n'));
        assert!(!can_match_byte(&parse(r"."), b'\n'));
        assert!(can_match_byte(&parse(r"x\r?"), b'\r'));
    }

    #[test]
    fn empty_and_anchor_flags() {
        let props = PatternProps::analyze(&parse(r"(?m)^a*$"), b'\n');
        assert!(props.can_match_empty);
        assert!(props.has_line_anchors);
        assert!(!props.has_text_anchors);
        let text = PatternProps::analyze(&parse(r"\Afoo\z"), b'\n');
        assert!(text.has_text_anchors);
        assert!(!text.has_line_anchors);
        assert!(!text.can_match_empty);
    }

    #[test]
    fn counts_explicit_groups_only() {
        let props = PatternProps::analyze(&parse(r"(a)(?:b)(?P<n>c)"), b'\n');
        assert_eq!(props.capture_group_count, 2);
        assert_eq!(props.slot_group_count(), 3);
    }
}
