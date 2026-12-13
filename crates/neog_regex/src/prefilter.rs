//! The required-text prefilter: something every match of a pattern contains, found with a
//! fast scan so the regex only runs on the lines that hold it. That is a literal, found
//! with `memmem`, or a run of bytes from one small class, such as the eight hex digits of
//! `[a-f0-9]{8}`, found by probing one byte in every run length.
//!
//! It is exact only for a pattern whose matches never contain the line terminator, so each
//! match lies inside one line and the line of the hit is the line of the match.
//!
//! A literal that follows other text in the pattern also carries the set of bytes that can
//! stand just before it in a match. A hit with any other byte before it is skipped without
//! running the regex on its line: in `[A-Z][a-z]+Error`, a `Error` that does not follow a
//! lowercase letter.

use memchr::{memchr, memmem, memrchr};
use regex_syntax::hir::{Class, Hir, HirKind};

/// Literals shorter than this are too common to beat a plain regex scan.
const MIN_LITERAL_BYTES: usize = 3;

/// A literal at least this long is the better prefilter, even when a run is also there.
const GOOD_LITERAL_BYTES: usize = 4;

/// Runs shorter than this hit in too much of ordinary text.
const MIN_RUN_BYTES: usize = 6;

/// A run class with more bytes than this hits in too much of ordinary text.
const MAX_RUN_CLASS_BYTES: usize = 64;

/// A set of byte values.
type ByteSet = [bool; 256];

/// A set with this many members or more rules out too few hits to be worth a lookup.
const MAX_USEFUL_BEFORE_BYTES: usize = 128;

/// A byte class and the length of the run of its bytes that every match contains.
#[derive(Debug, Clone)]
struct RunScan {
    member: [bool; 256],
    len: usize,
}

impl RunScan {
    /// The first start `i >= from` where `haystack[i..i + len]` all belong to the class. A
    /// run of `len` bytes holds the byte at `i + len - 1` for every window start it covers,
    /// so one probe there either rules out all `len` starts or leads to the run.
    fn find(&self, haystack: &[u8], from: usize) -> Option<usize> {
        assert!(self.len >= 1 && from <= haystack.len());
        let mut start = from;
        while start + self.len <= haystack.len() {
            let probe = start + self.len - 1;
            if !self.member[usize::from(haystack[probe])] {
                start = probe + 1;
                continue;
            }
            let mut first = probe;
            while first > start && self.member[usize::from(haystack[first - 1])] {
                first -= 1;
            }
            if first == start {
                return Some(start);
            }
            start = first;
        }
        None
    }
}

#[derive(Debug, Clone)]
enum Scan {
    Literal {
        finder: Box<memmem::Finder<'static>>,
        /// The bytes that can stand before the literal in a match, when that is known.
        before: Option<Box<ByteSet>>,
    },
    Run(Box<RunScan>),
}

/// Text every match contains, and the line terminator that bounds a match.
#[derive(Debug, Clone)]
pub struct LinePrefilter {
    scan: Scan,
    term: u8,
}

/// What `collect_required` finds in a pattern.
#[derive(Default)]
struct Required<'h> {
    /// Literals, with whether every match starts with the literal and the bytes that can
    /// stand before it.
    literals: Vec<(&'h [u8], bool, Option<ByteSet>)>,
    runs: Vec<RunScan>,
}

/// The byte set of a class whose every member is one byte long, or `None`.
fn single_byte_class(class: &Class) -> Option<[bool; 256]> {
    let mut member = [false; 256];
    match class {
        Class::Unicode(unicode) => {
            for range in unicode.ranges() {
                let (start, end) = (
                    u8::try_from(range.start()).ok()?,
                    u8::try_from(range.end()).ok()?,
                );
                if !start.is_ascii() || !end.is_ascii() {
                    return None;
                }
                member[usize::from(start)..=usize::from(end)].fill(true);
            }
        }
        Class::Bytes(bytes) => {
            for range in bytes.ranges() {
                member[usize::from(range.start())..=usize::from(range.end())].fill(true);
            }
        }
    }
    Some(member)
}

/// A run of at least `MIN_RUN_BYTES` bytes of a small class, from a bounded repetition.
fn run_of(hir: &Hir) -> Option<RunScan> {
    let HirKind::Repetition(repetition) = hir.kind() else {
        return None;
    };
    let len = usize::try_from(repetition.min).ok()?;
    let mut sub = &*repetition.sub;
    while let HirKind::Capture(capture) = sub.kind() {
        sub = &capture.sub;
    }
    let HirKind::Class(class) = sub.kind() else {
        return None;
    };
    let member = single_byte_class(class)?;
    let size = member.iter().filter(|&&yes| yes).count();
    (len >= MIN_RUN_BYTES && (1..=MAX_RUN_CLASS_BYTES).contains(&size))
        .then_some(RunScan { member, len })
}

/// Adds every byte of `from` to `into`.
fn union(into: &mut ByteSet, from: &ByteSet) {
    for (slot, &member) in into.iter_mut().zip(from.iter()) {
        *slot |= member;
    }
}

/// The bytes a non-empty match of `hir` can end with, or `None` when that is not known. A
/// character of more than one byte ends with one of the continuation bytes.
fn last_bytes(hir: &Hir) -> Option<ByteSet> {
    let mut set = [false; 256];
    match hir.kind() {
        HirKind::Empty | HirKind::Look(_) => {}
        HirKind::Literal(literal) => {
            if let Some(&last) = literal.0.last() {
                set[usize::from(last)] = true;
            }
        }
        HirKind::Class(class) => {
            if let Some(member) = single_byte_class(class) {
                set = member;
            } else {
                // A character of several bytes ends with a continuation byte.
                set[0x80..0xC0].fill(true);
                if let Class::Unicode(unicode) = class {
                    for range in unicode.ranges() {
                        let (start, end) = (u32::from(range.start()), u32::from(range.end()));
                        for ascii in start..=end.min(0x7F) {
                            set[usize::try_from(ascii).ok()?] = true;
                        }
                    }
                }
            }
        }
        HirKind::Capture(capture) => return last_bytes(&capture.sub),
        HirKind::Repetition(repetition) => {
            if repetition.max != Some(0) {
                return last_bytes(&repetition.sub);
            }
        }
        HirKind::Alternation(subs) => {
            for sub in subs {
                union(&mut set, &last_bytes(sub)?);
            }
        }
        HirKind::Concat(subs) => {
            for sub in subs.iter().rev() {
                union(&mut set, &last_bytes(sub)?);
                if sub.properties().minimum_len().is_some_and(|len| len >= 1) {
                    break;
                }
            }
        }
    }
    Some(set)
}

/// The bytes that can stand just before text that follows `prefix` in a match, or `None` when
/// the text may begin the match or the answer is not known. `inherited` is the same answer
/// for the whole of `prefix`'s concatenation, which applies when every part of `prefix` can
/// be empty.
fn bytes_before(prefix: &[Hir], inherited: Option<&ByteSet>) -> Option<ByteSet> {
    let mut set = [false; 256];
    for sub in prefix.iter().rev() {
        union(&mut set, &last_bytes(sub)?);
        if sub.properties().minimum_len().is_some_and(|len| len >= 1) {
            return Some(set);
        }
    }
    union(&mut set, inherited?);
    Some(set)
}

/// Collects what every match of `hir` must contain. `leading` is true while nothing that
/// consumes input comes before `hir` in the match. `before` is the bytes that can stand just
/// before `hir`, when they are known.
fn collect_required<'h>(
    hir: &'h Hir,
    leading: bool,
    before: Option<&ByteSet>,
    out: &mut Required<'h>,
) {
    if let Some(run) = run_of(hir) {
        out.runs.push(run);
    }
    match hir.kind() {
        HirKind::Literal(literal) => out.literals.push((&literal.0, leading, before.copied())),
        HirKind::Capture(capture) => collect_required(&capture.sub, leading, before, out),
        // Every repeat after the first follows the text itself.
        HirKind::Repetition(repetition) if repetition.min >= 1 => {
            collect_required(&repetition.sub, leading, None, out);
        }
        HirKind::Concat(subs) => {
            let mut leading = leading;
            for (index, sub) in subs.iter().enumerate() {
                let known = if index == 0 {
                    before.copied()
                } else {
                    bytes_before(&subs[..index], before)
                };
                collect_required(sub, leading, known.as_ref(), out);
                leading &= matches!(sub.kind(), HirKind::Look(_) | HirKind::Empty);
            }
        }
        HirKind::Empty
        | HirKind::Class(_)
        | HirKind::Look(_)
        | HirKind::Repetition(_)
        | HirKind::Alternation(_) => {}
    }
}

impl LinePrefilter {
    /// The prefilter for the best text that every match of `hir` contains, or `None` when
    /// nothing is selective enough. The caller must know that no match contains `term`.
    pub fn new(hir: &Hir, term: u8) -> Option<Self> {
        let mut required = Required::default();
        collect_required(hir, true, None, &mut required);
        // `regex-automata` already skips ahead to a literal that starts every match.
        let literal = required
            .literals
            .iter()
            .filter(|(_, leading, _)| !leading)
            .max_by_key(|(literal, _, _)| literal.len());
        let run = required
            .runs
            .into_iter()
            .filter(|run| !run.member[usize::from(term)])
            .max_by_key(|run| run.len);
        match (literal, run) {
            (Some((literal, _, before)), _) if literal.len() >= GOOD_LITERAL_BYTES => {
                Some(Self::with_needle(literal, before.as_ref(), term))
            }
            (_, Some(run)) => Some(Self {
                scan: Scan::Run(Box::new(run)),
                term,
            }),
            (Some((literal, _, before)), None) if literal.len() >= MIN_LITERAL_BYTES => {
                Some(Self::with_needle(literal, before.as_ref(), term))
            }
            _ => None,
        }
    }

    fn with_needle(needle: &[u8], before: Option<&ByteSet>, term: u8) -> Self {
        assert!(!needle.is_empty() && !needle.contains(&term));
        let before = before
            .filter(|set| set.iter().filter(|&&member| member).count() < MAX_USEFUL_BEFORE_BYTES)
            .map(|set| Box::new(*set));
        Self {
            scan: Scan::Literal {
                finder: Box::new(memmem::Finder::new(needle).into_owned()),
                before,
            },
            term,
        }
    }

    /// The literal the prefilter looks for, when it looks for one.
    pub fn needle(&self) -> Option<&[u8]> {
        match &self.scan {
            Scan::Literal { finder, .. } => Some(finder.needle()),
            Scan::Run(_) => None,
        }
    }

    /// The length of the run of one class the prefilter looks for, when it looks for one.
    pub fn run_len(&self) -> Option<usize> {
        match &self.scan {
            Scan::Literal { .. } => None,
            Scan::Run(run) => Some(run.len),
        }
    }

    /// The first occurrence of the literal at or after `from` that follows a byte of `before`,
    /// when there is a set.
    fn find_literal(
        finder: &memmem::Finder<'_>,
        before: Option<&ByteSet>,
        haystack: &[u8],
        from: usize,
    ) -> Option<usize> {
        let mut at = from;
        loop {
            let hit = at + finder.find(&haystack[at..])?;
            let follows = |set: &ByteSet| hit > 0 && set[usize::from(haystack[hit - 1])];
            if before.is_none_or(follows) {
                return Some(hit);
            }
            at = hit + 1;
        }
    }

    /// The next line at or after `from` that holds the text, as the span `[start, end)` to
    /// search. The span starts at `at` on the line of `at` and at the line start after it,
    /// and it ends at the line terminator or the end of `haystack`.
    pub fn next_line(&self, haystack: &[u8], at: usize, from: usize) -> Option<(usize, usize)> {
        assert!(at <= from && from <= haystack.len());
        let hit = match &self.scan {
            Scan::Literal { finder, before } => {
                Self::find_literal(finder, before.as_deref(), haystack, from)?
            }
            Scan::Run(run) => run.find(haystack, from)?,
        };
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
        LinePrefilter::new(&hir, b'\n').and_then(|filter| filter.needle().map(<[u8]>::to_vec))
    }

    fn run_len(pattern: &str) -> Option<usize> {
        let hir = ParserBuilder::new()
            .utf8(false)
            .build()
            .parse(pattern)
            .unwrap();
        LinePrefilter::new(&hir, b'\n').and_then(|filter| filter.run_len())
    }

    /// The sorted bytes that can stand before the literal of `pattern`.
    fn before(pattern: &str) -> Option<Vec<u8>> {
        let hir = ParserBuilder::new()
            .utf8(false)
            .build()
            .parse(pattern)
            .unwrap();
        let filter = LinePrefilter::new(&hir, b'\n')?;
        let Scan::Literal { before, .. } = &filter.scan else {
            return None;
        };
        let set = before.as_deref()?;
        Some((0..=255_u8).filter(|&b| set[usize::from(b)]).collect())
    }

    #[test]
    fn a_literal_after_other_text_knows_the_bytes_before_it() {
        assert_eq!(before("[A-Z][a-z]+Error"), Some((b'a'..=b'z').collect()));
        assert_eq!(before("x[0-9]?abcd"), Some(b"0123456789x".to_vec()));
        assert_eq!(before("(?:a|bc)Error"), Some(b"ac".to_vec()));
        assert_eq!(before("(ab)+cdef"), Some(b"b".to_vec()));
        assert_eq!(before("a(?:b|)cdef"), Some(b"ab".to_vec()));
        assert_eq!(before("\\bfoo\\bbarr"), Some(b"o".to_vec()));
        // The literal can begin a match, or follow too many kinds of byte to filter.
        assert_eq!(before("[a-z]*Error"), None);
        assert_eq!(before("[a-z]+Error|x"), None);
        assert_eq!(before("[A-Z].*Error"), None);
        let word = before("\\w+@\\w+\\.com").unwrap();
        assert!(word.contains(&b'm') && word.contains(&0x80) && !word.contains(&b'.'));
    }

    #[test]
    fn a_hit_after_the_wrong_byte_is_skipped() {
        let hir = ParserBuilder::new()
            .utf8(false)
            .build()
            .parse("[A-Z][a-z]+Error")
            .unwrap();
        let filter = LinePrefilter::new(&hir, b'\n').unwrap();
        let hay = b"Error\n Error\nxError\nxxError aError\nError";
        // `xError` follows a letter, but a hit is not a match: the regex decides after this.
        assert_eq!(filter.next_line(hay, 0, 0), Some((13, 19)));
        assert_eq!(filter.next_line(hay, 0, 20), Some((20, 34)));
        assert_eq!(filter.next_line(hay, 0, 35), None);
    }

    #[test]
    fn long_runs_of_a_small_class_get_a_run_scan() {
        assert_eq!(run_len("\\b[a-f0-9]{8}\\b"), Some(8));
        assert_eq!(run_len("[A-Za-z0-9]{40,}"), Some(40));
        assert_eq!(run_len("([0-9]{12})x"), Some(12));
        assert_eq!(run_len("[a-f0-9]{5}"), None);
        assert_eq!(run_len("\\w{20}"), None);
        assert_eq!(run_len("[^a]{20}"), None);
        assert_eq!(run_len("[a-z]{9}needle"), None);
        assert_eq!(needle("[a-z]{9}needle"), Some(b"needle".to_vec()));
    }

    #[test]
    fn the_run_probe_agrees_with_a_plain_scan() {
        let mut member = [false; 256];
        member[usize::from(b'a')..=usize::from(b'f')].fill(true);
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        for len in 1..12 {
            let scan = RunScan { member, len };
            for _ in 0..400 {
                let hay: Vec<u8> = (0..60)
                    .map(|_| {
                        state ^= state << 13;
                        state ^= state >> 7;
                        state ^= state << 17;
                        if state.is_multiple_of(5) {
                            b'z'
                        } else {
                            b'a' + u8::try_from(state >> 8 & 3).unwrap()
                        }
                    })
                    .collect();
                for from in 0..=hay.len() {
                    let plain = (from..hay.len()).find(|&i| {
                        hay.get(i..i + len)
                            .is_some_and(|w| w.iter().all(|&b| member[usize::from(b)]))
                    });
                    assert_eq!(
                        scan.find(&hay, from),
                        plain,
                        "len {len} from {from} {hay:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn picks_the_longest_required_literal() {
        assert_eq!(needle("[A-Z][a-z]+Error"), Some(b"Error".to_vec()));
        assert_eq!(needle("fn [a-z_]+_handler"), Some(b"_handler".to_vec()));
        assert_eq!(needle("(GET|POST) /api/v[0-9]"), Some(b" /api/v".to_vec()));
        assert_eq!(needle("x(?:abcd)+"), Some(b"abcd".to_vec()));
    }

    #[test]
    fn skips_optional_alternative_short_and_leading_literals() {
        assert_eq!(needle("[0-9](?:abcd)?xyz"), Some(b"xyz".to_vec()));
        assert_eq!(needle("xyz[0-9]"), None);
        assert_eq!(needle("\\bxyz[0-9]"), None);
        assert_eq!(needle("abcd|efgh"), None);
        assert_eq!(needle("[0-9]+\\.[0-9]+"), None);
        assert_eq!(needle("(?i)error"), None);
    }

    #[test]
    fn widens_a_hit_to_its_line_but_not_before_at() {
        let hay = b"aa\nxxfoo yy\nbb foo\nzz";
        let filter = LinePrefilter::with_needle(b"foo", None, b'\n');
        assert_eq!(filter.next_line(hay, 0, 0), Some((3, 11)));
        assert_eq!(filter.next_line(hay, 5, 5), Some((5, 11)));
        assert_eq!(filter.next_line(hay, 0, 12), Some((12, 18)));
        assert_eq!(filter.next_line(hay, 0, 19), None);
    }
}
