//! The Teddy literal-set engine against `regex-automata`: the same matches for the
//! alternations of the `regex-stress` set and for generated ones, over haystacks that hold
//! every case permutation of each literal at the vector and window boundaries, and the same
//! with the raw prefilter: it must report a candidate at or before every match.

use neog_common::{CaseMode, SearchConfig};
use neog_regex::{
    CompiledEngine, EngineOps, ForcedEngine, MatchRange, SearchEngine, SearchScratch,
    compile_engine, compile_forced,
};
use neog_sys::teddy::Teddy;
use regex_automata::meta::Regex;
use regex_automata::util::syntax;

/// A small deterministic generator (xorshift64*), so a failure replays.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % bound as u64).unwrap_or(0)
    }
}

fn config(patterns: &[&str], ignore_case: bool) -> SearchConfig {
    SearchConfig {
        patterns: patterns.iter().map(|p| (*p).to_owned()).collect(),
        case_mode: if ignore_case {
            CaseMode::Insensitive
        } else {
            CaseMode::Sensitive
        },
        ..SearchConfig::default()
    }
}

/// Every match of the engine in `hay`, walking windows the way the search loop does.
fn all_matches(compiled: &CompiledEngine, hay: &[u8]) -> Vec<(usize, usize)> {
    fn walk<E: EngineOps>(engine: &E, hay: &[u8], scratch: &mut SearchScratch) -> Vec<MatchRange> {
        engine.begin_window(hay, scratch);
        let (mut at, mut found) = (0, Vec::new());
        while let Some(range) = engine.find_next_match(hay, at, scratch) {
            at = if range.is_empty() {
                range.end + 1
            } else {
                range.end
            };
            found.push(range);
            if at > hay.len() {
                break;
            }
        }
        found
    }
    let mut scratch = SearchScratch::new(compiled);
    let ranges = match compiled.engine() {
        SearchEngine::SingleLiteral(engine) => walk(engine, hay, &mut scratch),
        SearchEngine::AsciiCaseInsensitiveLiteral(engine) => walk(engine, hay, &mut scratch),
        SearchEngine::MultiLiteral(engine) => walk(&**engine, hay, &mut scratch),
        SearchEngine::RegexAutomata(engine) => walk(&**engine, hay, &mut scratch),
        SearchEngine::ShortBitap(engine) => walk(&**engine, hay, &mut scratch),
        SearchEngine::CustomFlatDfa(engine) => walk(&**engine, hay, &mut scratch),
        SearchEngine::CustomBoundedNfa(engine) => walk(&**engine, hay, &mut scratch),
    };
    ranges
        .iter()
        .map(|range| (range.start, range.end))
        .collect()
}

fn compile(cfg: &SearchConfig) -> CompiledEngine {
    match compile_engine(cfg) {
        Ok(engine) => engine,
        Err(error) => panic!("compile failed: {error}"),
    }
}

fn reference(cfg: &SearchConfig) -> CompiledEngine {
    match compile_forced(cfg, ForcedEngine::RegexAutomata) {
        Ok(Some(engine)) => engine,
        other => panic!("no reference engine: {:?}", other.map(|e| e.is_some())),
    }
}

/// The literals of an alternation of plain words, as bytes.
fn words(pattern: &str) -> Vec<Vec<u8>> {
    pattern
        .split('|')
        .map(|word| word.as_bytes().to_vec())
        .collect()
}

/// A case permutation of `word` picked by the bits of `mask`.
fn permute(word: &[u8], mask: u64) -> Vec<u8> {
    word.iter()
        .enumerate()
        .map(|(index, &byte)| {
            if mask >> (index % 64) & 1 == 1 {
                byte.to_ascii_uppercase()
            } else {
                byte
            }
        })
        .collect()
}

/// A haystack of filler with permutations of the words laid at `places`.
fn haystack(rng: &mut Rng, literals: &[Vec<u8>], len: usize, places: &[usize]) -> Vec<u8> {
    const FILLER: &[u8] = b"abc de_\n-.:t";
    let mut hay: Vec<u8> = (0..len).map(|_| FILLER[rng.below(FILLER.len())]).collect();
    for &place in places {
        let word = &literals[rng.below(literals.len())];
        let text = permute(word, rng.next());
        if place + text.len() <= hay.len() {
            hay[place..place + text.len()].copy_from_slice(&text);
        }
    }
    hay
}

/// Places that straddle the 16 and 32 byte blocks and the ends of a haystack of `len`.
fn boundary_places(len: usize) -> Vec<usize> {
    let mut places = Vec::new();
    for block in [16, 32, 64, 128] {
        for around in [block - 1, block, block + 1] {
            places.push(around);
            places.push(len.saturating_sub(around + 6));
        }
    }
    places.extend([0, 1, len.saturating_sub(7), len.saturating_sub(5)]);
    places
}

#[cfg(target_arch = "x86_64")]
fn has_vector_unit() -> bool {
    is_x86_feature_detected!("ssse3")
}

#[cfg(not(target_arch = "x86_64"))]
fn has_vector_unit() -> bool {
    false
}

/// Asserts that the engine searches with Teddy, on a machine that has the instructions. Only
/// a set that ignores case does.
fn assert_teddy(compiled: &CompiledEngine, patterns: &[&str], ignore_case: bool) {
    if !ignore_case || !has_vector_unit() {
        return;
    }
    match compiled.engine() {
        SearchEngine::MultiLiteral(engine) => assert!(engine.uses_teddy(), "{patterns:?}"),
        other => panic!("{patterns:?}: unexpected engine {}", other.kind_name()),
    }
}

/// Checks the engine for `patterns` against the regex over generated haystacks that hold
/// permutations of `literals`.
fn check_engine(patterns: &[&str], literals: &[Vec<u8>], ignore_case: bool, rng: &mut Rng) {
    let cfg = config(patterns, ignore_case);
    let compiled = compile(&cfg);
    let plain = reference(&cfg);
    for len in [
        0, 5, 15, 16, 17, 31, 32, 33, 63, 64, 65, 100, 255, 256, 257, 1000, 4099,
    ] {
        for _ in 0..4 {
            let places = boundary_places(len);
            let hay = haystack(rng, literals, len, &places);
            assert_eq!(
                all_matches(&compiled, &hay),
                all_matches(&plain, &hay),
                "{patterns:?} ignore_case {ignore_case} len {len}"
            );
        }
    }
}

const STRESS_SETS: [(&str, bool); 8] = [
    ("timeout|refused|reset", true),
    ("error|warn|fatal", false),
    ("error|warn|fatal", true),
    ("TODO|FIXME|XXX", false),
    ("connection (lost|closed)", true),
    ("connection (lost|closed)", false),
    ("tim|ref|res", true),
    ("(GET|POST|PUT) /api", false),
];

#[test]
fn the_stress_alternations_pick_teddy_and_agree_with_the_regex() {
    let mut rng = Rng(0x00C0_FFEE_1234_5678);
    for (pattern, ignore_case) in STRESS_SETS {
        let compiled = compile(&config(&[pattern], ignore_case));
        assert_teddy(&compiled, &[pattern], ignore_case);
        // A group is a product of its parts, so the words come from the flat form.
        let flat = match pattern {
            "connection (lost|closed)" => "connection lost|connection closed",
            "(GET|POST|PUT) /api" => "GET /api|POST /api|PUT /api",
            other => other,
        };
        check_engine(&[pattern], &words(flat), ignore_case, &mut rng);
    }
}

#[test]
fn every_case_permutation_of_each_literal_is_found() {
    let literals = ["timeout", "refused", "reset"];
    let cfg = config(&["timeout|refused|reset"], true);
    let compiled = compile(&cfg);
    let plain = reference(&cfg);
    for literal in literals {
        for mask in 0..(1_u64 << literal.len()) {
            let text = permute(literal.as_bytes(), mask);
            for lead in [0, 1, 15, 16, 17, 31, 32, 33, 47] {
                let mut hay = vec![b'.'; lead];
                hay.extend_from_slice(&text);
                hay.extend_from_slice(b" tail");
                let got = all_matches(&compiled, &hay);
                assert_eq!(got, all_matches(&plain, &hay), "{literal} mask {mask}");
                assert_eq!(got, vec![(lead, lead + text.len())]);
            }
        }
    }
}

#[test]
fn a_set_that_prefers_the_first_alternative_does_the_same_as_the_regex() {
    let mut rng = Rng(0x1357_9BDF_2468_ACE0);
    for patterns in [
        &["abc|abcd|bcd"][..],
        &["abcd|abc"],
        &["foo(?:bar|b)|fob"],
        &["xyz|xyzw|yz_"],
        &["foo", "foobar", "bar"],
    ] {
        let literals: Vec<Vec<u8>> = patterns.iter().flat_map(|p| words(p)).collect();
        for ignore_case in [false, true] {
            check_engine(patterns, &literals, ignore_case, &mut rng);
        }
    }
}

/// A random word of lowercase letters and a few other bytes.
fn random_word(rng: &mut Rng, min: usize, max: usize) -> String {
    const ALPHABET: &[u8] = b"abcdetsk-_ 01";
    let len = min + rng.below(max - min + 1);
    (0..len)
        .map(|_| char::from(ALPHABET[rng.below(ALPHABET.len())]))
        .collect()
}

#[test]
fn generated_alternations_agree_with_the_regex() {
    let mut rng = Rng(0xDEAD_BEEF_CAFE_F00D);
    for round in 0..120 {
        let count = 2 + rng.below(7);
        let words: Vec<String> = (0..count).map(|_| random_word(&mut rng, 3, 9)).collect();
        let pattern = words
            .iter()
            .map(|word| regex_syntax::escape(word))
            .collect::<Vec<_>>()
            .join("|");
        let literals: Vec<Vec<u8>> = words.iter().map(|word| word.as_bytes().to_vec()).collect();
        check_engine(&[pattern.as_str()], &literals, round % 2 == 0, &mut rng);
    }
}

#[test]
fn non_ascii_text_goes_through_the_gate_for_k_and_s() {
    let cfg = config(&["kernel|wasn't|sleep"], true);
    let compiled = compile(&cfg);
    let plain = reference(&cfg);
    for text in [
        "KERNEL and \u{212A}ernel and kernel",
        "\u{17F}leep and Sleep",
        "caf\u{e9} sleep \u{e9}",
        "wa\u{17F}n't WASN'T",
        "\u{212A}\u{17F} nothing here",
        "plain ascii kernel and SLEEP",
    ] {
        for pad in [0, 3, 30, 31, 32, 33] {
            let hay = format!("{}{text}\n{text}", ".".repeat(pad));
            assert_eq!(
                all_matches(&compiled, hay.as_bytes()),
                all_matches(&plain, hay.as_bytes()),
                "{text:?} pad {pad}"
            );
        }
    }
}

#[test]
fn the_prefilter_reports_a_candidate_at_or_before_every_regex_match() {
    let mut rng = Rng(0x0BAD_C0DE_5EED_0001);
    for (pattern, ignore_case) in [
        ("timeout|refused|reset", true),
        ("error|warn|fatal", false),
        ("connection lost|connection closed", true),
        ("tim|ref|res", true),
        ("FooBar|BAZ|qux", false),
    ] {
        let literals = words(pattern);
        let Some(teddy) = Teddy::new(&literals, ignore_case) else {
            return; // a machine without SSSE3 has no Teddy search to test
        };
        let regex = Regex::builder()
            .syntax(
                syntax::Config::new()
                    .case_insensitive(ignore_case)
                    .unicode(false),
            )
            .build(pattern)
            .unwrap_or_else(|error| panic!("{pattern}: {error}"));
        for len in [0, 7, 16, 31, 32, 33, 64, 65, 300, 2049] {
            for _ in 0..6 {
                let places = boundary_places(len);
                let hay = haystack(&mut rng, &literals, len, &places);
                let mut from = 0;
                for found in regex.find_iter(&hay[..]) {
                    let candidate = teddy.next_candidate(&hay, from);
                    assert!(
                        candidate.is_some_and(|c| c <= found.start()),
                        "{pattern} len {len}: candidate {candidate:?} for match {found:?}"
                    );
                    let Some(hit) = teddy.find(&hay, from) else {
                        panic!("{pattern} len {len}: no match from {from}");
                    };
                    assert_eq!((hit.start, hit.end), (found.start(), found.end()));
                    from = found.end();
                }
                assert_eq!(teddy.find(&hay, from), None, "{pattern} len {len}");
            }
        }
    }
}
