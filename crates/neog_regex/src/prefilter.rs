//! The required-text prefilter: something every match of a pattern contains, found with a
//! fast scan so the regex only runs on the lines that hold it. That is a literal, found
//! with `memmem`, or a run of bytes from one small class, such as the eight hex digits of
//! `[a-f0-9]{8}`, found by probing one byte in every run length.
//!
//! It is exact only for a pattern whose matches never contain the line terminator, so each
//! match lies inside one line and the line of the hit is the line of the match.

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
    Literal(Box<memmem::Finder<'static>>),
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
    /// Literals, with whether every match starts with the literal.
    literals: Vec<(&'h [u8], bool)>,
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

/// Collects what every match of `hir` must contain. `leading` is true while nothing that
/// consumes input comes before `hir` in the match.
fn collect_required<'h>(hir: &'h Hir, leading: bool, out: &mut Required<'h>) {
    if let Some(run) = run_of(hir) {
        out.runs.push(run);
    }
    match hir.kind() {
        HirKind::Literal(literal) => out.literals.push((&literal.0, leading)),
        HirKind::Capture(capture) => collect_required(&capture.sub, leading, out),
        HirKind::Repetition(repetition) if repetition.min >= 1 => {
            collect_required(&repetition.sub, leading, out);
        }
        HirKind::Concat(subs) => {
            let mut leading = leading;
            for sub in subs {
                collect_required(sub, leading, out);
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
        collect_required(hir, true, &mut required);
        // `regex-automata` already skips ahead to a literal that starts every match.
        let literal = required
            .literals
            .iter()
            .filter(|(_, leading)| !leading)
            .map(|(literal, _)| *literal)
            .max_by_key(|literal| literal.len());
        let run = required
            .runs
            .into_iter()
            .filter(|run| !run.member[usize::from(term)])
            .max_by_key(|run| run.len);
        match (literal, run) {
            (Some(literal), _) if literal.len() >= GOOD_LITERAL_BYTES => {
                Some(Self::with_needle(literal, term))
            }
            (_, Some(run)) => Some(Self {
                scan: Scan::Run(Box::new(run)),
                term,
            }),
            (Some(literal), None) if literal.len() >= MIN_LITERAL_BYTES => {
                Some(Self::with_needle(literal, term))
            }
            _ => None,
        }
    }

    fn with_needle(needle: &[u8], term: u8) -> Self {
        assert!(!needle.is_empty() && !needle.contains(&term));
        Self {
            scan: Scan::Literal(Box::new(memmem::Finder::new(needle).into_owned())),
            term,
        }
    }

    /// The literal the prefilter looks for, when it looks for one.
    pub fn needle(&self) -> Option<&[u8]> {
        match &self.scan {
            Scan::Literal(finder) => Some(finder.needle()),
            Scan::Run(_) => None,
        }
    }

    /// The length of the run of one class the prefilter looks for, when it looks for one.
    pub fn run_len(&self) -> Option<usize> {
        match &self.scan {
            Scan::Literal(_) => None,
            Scan::Run(run) => Some(run.len),
        }
    }

    /// The next line at or after `from` that holds the text, as the span `[start, end)` to
    /// search. The span starts at `at` on the line of `at` and at the line start after it,
    /// and it ends at the line terminator or the end of `haystack`.
    pub fn next_line(&self, haystack: &[u8], at: usize, from: usize) -> Option<(usize, usize)> {
        assert!(at <= from && from <= haystack.len());
        let hit = from
            + match &self.scan {
                Scan::Literal(finder) => finder.find(&haystack[from..])?,
                Scan::Run(run) => run.find(haystack, from)? - from,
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
        let filter = LinePrefilter::with_needle(b"foo", b'\n');
        assert_eq!(filter.next_line(hay, 0, 0), Some((3, 11)));
        assert_eq!(filter.next_line(hay, 5, 5), Some((5, 11)));
        assert_eq!(filter.next_line(hay, 0, 12), Some((12, 18)));
        assert_eq!(filter.next_line(hay, 0, 19), None);
    }
}
