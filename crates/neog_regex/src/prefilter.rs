//! The required-literal prefilter: a literal that every match of a pattern contains, found
//! with `memmem` so the regex only runs on the lines that hold it.
//!
//! It is exact only for a pattern whose matches never contain the line terminator, so each
//! match lies inside one line and the line of the literal is the line of the match.

use memchr::{memchr, memmem, memrchr};
use regex_syntax::hir::{Hir, HirKind};

/// Literals shorter than this are too common to beat a plain regex scan.
const MIN_LITERAL_BYTES: usize = 3;

/// A literal every match contains, and the line terminator that bounds a match.
#[derive(Debug, Clone)]
pub struct LinePrefilter {
    finder: memmem::Finder<'static>,
    term: u8,
}

/// Collects the literals that every match of `hir` must contain.
fn collect_required<'h>(hir: &'h Hir, out: &mut Vec<&'h [u8]>) {
    match hir.kind() {
        HirKind::Literal(literal) => out.push(&literal.0),
        HirKind::Capture(capture) => collect_required(&capture.sub, out),
        HirKind::Repetition(repetition) if repetition.min >= 1 => {
            collect_required(&repetition.sub, out);
        }
        HirKind::Concat(subs) => subs.iter().for_each(|sub| collect_required(sub, out)),
        HirKind::Empty
        | HirKind::Class(_)
        | HirKind::Look(_)
        | HirKind::Repetition(_)
        | HirKind::Alternation(_) => {}
    }
}

impl LinePrefilter {
    /// The prefilter for the longest literal that every match of `hir` contains, or `None`
    /// when no such literal is long enough. The caller must know that no match contains
    /// `term`.
    pub fn new(hir: &Hir, term: u8) -> Option<Self> {
        let mut required = Vec::new();
        collect_required(hir, &mut required);
        let best = required.into_iter().max_by_key(|literal| literal.len())?;
        assert!(!best.contains(&term), "a match never holds the terminator");
        (best.len() >= MIN_LITERAL_BYTES).then(|| Self {
            finder: memmem::Finder::new(best).into_owned(),
            term,
        })
    }

    /// The literal the prefilter looks for.
    pub fn needle(&self) -> &[u8] {
        self.finder.needle()
    }

    /// The next line at or after `from` that holds the literal, as the span `[start, end)` to
    /// search. The span starts at `at` on the line of `at` and at the line start after it,
    /// and it ends at the line terminator or the end of `haystack`.
    pub fn next_line(&self, haystack: &[u8], at: usize, from: usize) -> Option<(usize, usize)> {
        assert!(at <= from && from <= haystack.len());
        let hit = from + self.finder.find(&haystack[from..])?;
        let start = match memrchr(self.term, &haystack[at..hit]) {
            Some(index) => at + index + 1,
            None => at,
        };
        let end = match memchr(self.term, &haystack[hit..]) {
            Some(index) => hit + index,
            None => haystack.len(),
        };
        assert!(start <= hit && hit <= end && end <= haystack.len());
        Some((start, end))
    }
}

#[cfg(test)]
mod tests {
    use regex_syntax::ParserBuilder;

    use super::*;

    fn needle(pattern: &str) -> Option<Vec<u8>> {
        let hir = ParserBuilder::new()
            .utf8(false)
            .build()
            .parse(pattern)
            .unwrap();
        LinePrefilter::new(&hir, b'\n').map(|filter| filter.needle().to_vec())
    }

    #[test]
    fn picks_the_longest_required_literal() {
        assert_eq!(needle("[A-Z][a-z]+Error"), Some(b"Error".to_vec()));
        assert_eq!(needle("fn [a-z_]+_handler"), Some(b"_handler".to_vec()));
        assert_eq!(needle("(GET|POST) /api/v[0-9]"), Some(b" /api/v".to_vec()));
        assert_eq!(needle("(?:abcd)+x"), Some(b"abcd".to_vec()));
    }

    #[test]
    fn skips_optional_alternative_and_short_literals() {
        assert_eq!(needle("(?:abcd)?xyz"), Some(b"xyz".to_vec()));
        assert_eq!(needle("abcd|efgh"), None);
        assert_eq!(needle("[0-9]+\\.[0-9]+"), None);
        assert_eq!(needle("(?i)error"), None);
    }

    #[test]
    fn widens_a_hit_to_its_line_but_not_before_at() {
        let hay = b"aa\nxxfoo yy\nbb foo\nzz";
        let filter =
            LinePrefilter::new(&ParserBuilder::new().build().parse("foo").unwrap(), b'\n').unwrap();
        assert_eq!(filter.next_line(hay, 0, 0), Some((3, 11)));
        assert_eq!(filter.next_line(hay, 5, 5), Some((5, 11)));
        assert_eq!(filter.next_line(hay, 0, 12), Some((12, 18)));
        assert_eq!(filter.next_line(hay, 0, 19), None);
    }
}
