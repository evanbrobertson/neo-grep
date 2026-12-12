//! Differential fuzzing of the custom engines against `regex-automata`.
//!
//! A deterministic generator makes patterns and haystacks. Every match span from
//! `ShortBitapEngine`, `FlatTableDfaEngine`, `BoundedThompsonNfaEngine` and the engine the
//! selector picks must equal the span `regex-automata` reports for the same lowered pattern.
//! The default run is a quick subset. `NEOG_DIFF_BYTES` and `NEOG_DIFF_SEED` scale and vary
//! it, and the ignored test runs 12 MB of scanned bytes per engine by default:
//!
//! `cargo test --release -p neog_regex --test differential_engines -- --ignored --nocapture`

use neog_common::{CaseMode, SearchConfig};
use neog_regex::{
    CompiledEngine, EngineOps, ForcedEngine, MatchRange, SearchEngine, SearchScratch,
    compile_engine, compile_forced,
};

/// A small deterministic generator (xorshift64*), so a failure replays from its seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: usize) -> usize {
        assert!(bound > 0);
        usize::try_from(self.next() % bound as u64).unwrap_or(0)
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

const ATOMS: [&str; 26] = [
    "a", "b", "c", "d", "x", "0", "1", "9", "_", " ", "-", "é", "K", "ſ", "\\.", "[a-c]", "[^a]",
    "[0-9]", "[A-Z]", "\\d", "\\w", "\\s", ".", "[a-cx-z]", "k", "S",
];

const QUANTIFIERS: [&str; 9] = ["", "", "", "*", "+", "?", "{2}", "{1,3}", "{2,}"];

fn gen_piece(rng: &mut Rng, depth: usize) -> String {
    let mut piece = if depth > 0 && rng.chance(20) {
        format!("(?:{})", gen_alternation(rng, depth - 1))
    } else if depth > 0 && rng.chance(4) {
        format!("({})", gen_alternation(rng, depth - 1))
    } else if rng.chance(6) {
        (*rng.pick(&["^", "$", "^", "$"])).to_owned()
    } else {
        (*rng.pick(&ATOMS)).to_owned()
    };
    if !piece.starts_with('^') && !piece.starts_with('$') {
        let quantifier = rng.pick(&QUANTIFIERS);
        piece.push_str(quantifier);
    }
    piece
}

fn gen_concat(rng: &mut Rng, depth: usize) -> String {
    let count = 1 + rng.below(4);
    (0..count).map(|_| gen_piece(rng, depth)).collect()
}

fn gen_alternation(rng: &mut Rng, depth: usize) -> String {
    let branches = if rng.chance(25) { 2 + rng.below(2) } else { 1 };
    let parts: Vec<String> = (0..branches).map(|_| gen_concat(rng, depth)).collect();
    parts.join("|")
}

/// A fixed-length run of classes, the shape `ShortBitapEngine` takes.
fn gen_fixed(rng: &mut Rng) -> String {
    const UNITS: [&str; 12] = [
        "ERR", "warn", "[0-9]", "[A-Z]", "-", "[a-f]", "\\d", "[ab]", "k", "s", "x", "[^0-9]",
    ];
    let count = 1 + rng.below(5);
    let mut pattern = String::new();
    for _ in 0..count {
        let unit = rng.pick(&UNITS);
        pattern.push_str(unit);
        if rng.chance(35) {
            let digit = char::from_digit(1 + u32::try_from(rng.below(4)).unwrap_or(0), 10);
            pattern.extend(['{', digit.unwrap_or('1'), '}']);
        }
    }
    pattern
}

fn gen_config(rng: &mut Rng) -> SearchConfig {
    let pattern = if rng.chance(35) {
        gen_fixed(rng)
    } else {
        gen_alternation(rng, 2)
    };
    let mut patterns = vec![pattern];
    if rng.chance(8) {
        patterns.push(gen_concat(rng, 1));
    }
    let case_mode = match rng.below(6) {
        0 | 1 => CaseMode::Insensitive,
        2 => CaseMode::Smart,
        _ => CaseMode::Sensitive,
    };
    SearchConfig {
        patterns,
        case_mode,
        word_regexp: rng.chance(8),
        line_regexp: rng.chance(6),
        unicode: !rng.chance(12),
        crlf: rng.chance(4),
        null_data: rng.chance(3),
        multiline: rng.chance(5),
        ..SearchConfig::default()
    }
}

const FILLER: [&str; 8] = ["z", " ", "q", "zz", "\n", "-", "_", "12"];
const WIDE: [&str; 8] = ["é", "K", "ſ", "日", "𝄞", "\u{212A}", "\r\n", "\0"];

/// The bytes of a pattern that can occur in a haystack, so matches are not vanishingly rare.
fn pattern_alphabet(config: &SearchConfig) -> Vec<char> {
    let text = config.patterns.join("");
    let mut chars: Vec<char> = text
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_' || *c == ' ')
        .collect();
    chars.extend(['a', 'b', 'x', '\n', '5']);
    chars
}

fn gen_haystack(rng: &mut Rng, alphabet: &[char]) -> Vec<u8> {
    let mode = rng.below(10);
    let len = if mode == 9 && rng.chance(10) {
        2_000 + rng.below(20_000)
    } else {
        rng.below(260)
    };
    let mut hay = Vec::with_capacity(len + 8);
    while hay.len() < len {
        match mode {
            0..=3 => hay.extend_from_slice(rng.pick(alphabet).to_string().as_bytes()),
            4 | 5 => hay.push(32 + u8::try_from(rng.below(95)).unwrap_or(0)),
            6 => hay.extend_from_slice(rng.pick(&WIDE).as_bytes()),
            7 => hay.push(u8::try_from(rng.below(256)).unwrap_or(0)),
            _ if rng.chance(3) => hay.extend_from_slice(rng.pick(alphabet).to_string().as_bytes()),
            _ => hay.extend_from_slice(rng.pick(&FILLER).as_bytes()),
        }
        if rng.chance(2) && mode < 7 {
            hay.extend_from_slice(rng.pick(&WIDE).as_bytes());
        }
    }
    hay
}

/// One engine and the scratch it searches with.
struct Runner {
    compiled: CompiledEngine,
    scratch: SearchScratch,
}

impl Runner {
    fn new(compiled: CompiledEngine) -> Self {
        let scratch = SearchScratch::new(&compiled);
        Self { compiled, scratch }
    }

    fn begin(&mut self, hay: &[u8]) {
        let scratch = &mut self.scratch;
        match self.compiled.engine() {
            SearchEngine::SingleLiteral(e) => e.begin_window(hay, scratch),
            SearchEngine::AsciiCaseInsensitiveLiteral(e) => e.begin_window(hay, scratch),
            SearchEngine::MultiLiteral(e) => e.begin_window(hay, scratch),
            SearchEngine::RegexAutomata(e) => e.begin_window(hay, scratch),
            SearchEngine::ShortBitap(e) => e.begin_window(hay, scratch),
            SearchEngine::CustomFlatDfa(e) => e.begin_window(hay, scratch),
            SearchEngine::CustomBoundedNfa(e) => e.begin_window(hay, scratch),
        }
    }

    /// A position on the first matching line, for an engine whose matches stay on one line.
    fn find_line(&mut self, hay: &[u8], at: usize) -> Option<MatchRange> {
        let scratch = &mut self.scratch;
        match self.compiled.engine() {
            SearchEngine::SingleLiteral(e) => e.find_line_hit(hay, at, scratch),
            SearchEngine::AsciiCaseInsensitiveLiteral(e) => e.find_line_hit(hay, at, scratch),
            SearchEngine::MultiLiteral(e) => e.find_line_hit(hay, at, scratch),
            SearchEngine::RegexAutomata(e) => e.find_line_hit(hay, at, scratch),
            SearchEngine::ShortBitap(e) => e.find_line_hit(hay, at, scratch),
            SearchEngine::CustomFlatDfa(e) => e.find_line_hit(hay, at, scratch),
            SearchEngine::CustomBoundedNfa(e) => e.find_line_hit(hay, at, scratch),
        }
    }

    fn find(&mut self, hay: &[u8], at: usize) -> Option<MatchRange> {
        let scratch = &mut self.scratch;
        match self.compiled.engine() {
            SearchEngine::SingleLiteral(e) => e.find_next_match(hay, at, scratch),
            SearchEngine::AsciiCaseInsensitiveLiteral(e) => e.find_next_match(hay, at, scratch),
            SearchEngine::MultiLiteral(e) => e.find_next_match(hay, at, scratch),
            SearchEngine::RegexAutomata(e) => e.find_next_match(hay, at, scratch),
            SearchEngine::ShortBitap(e) => e.find_next_match(hay, at, scratch),
            SearchEngine::CustomFlatDfa(e) => e.find_next_match(hay, at, scratch),
            SearchEngine::CustomBoundedNfa(e) => e.find_next_match(hay, at, scratch),
        }
    }
}

/// Counters a run reports.
#[derive(Debug, Default)]
struct Stats {
    patterns: usize,
    haystacks: usize,
    calls: u64,
    scanned_bytes: u64,
    matches: u64,
    mismatches: usize,
    bitap: usize,
    dfa: usize,
    nfa: usize,
    selected: [usize; 7],
    /// Configs whose selected engine answered `-w` literals itself.
    word_literal: usize,
}

fn selected_slot(engine: &SearchEngine) -> usize {
    match engine {
        SearchEngine::SingleLiteral(_) => 0,
        SearchEngine::AsciiCaseInsensitiveLiteral(_) => 1,
        SearchEngine::MultiLiteral(_) => 2,
        SearchEngine::RegexAutomata(_) => 3,
        SearchEngine::ShortBitap(_) => 4,
        SearchEngine::CustomFlatDfa(_) => 5,
        SearchEngine::CustomBoundedNfa(_) => 6,
    }
}

fn describe(config: &SearchConfig) -> String {
    format!(
        "patterns={:?} case={:?} w={} x={} unicode={} crlf={} nul={} multiline={}",
        config.patterns,
        config.case_mode,
        config.word_regexp,
        config.line_regexp,
        config.unicode,
        config.crlf,
        config.null_data,
        config.multiline
    )
}

/// Finds every match the way the searcher does: after an empty match, step one byte.
fn all_matches(runner: &mut Runner, hay: &[u8], stats: Option<&mut Stats>) -> Vec<MatchRange> {
    let mut scanned = 0_u64;
    let mut calls = 0_u64;
    let mut found = Vec::new();
    let mut at = 0;
    while at <= hay.len() && found.len() < 4_000 {
        let hit = runner.find(hay, at);
        calls += 1;
        scanned += (hit.map_or(hay.len(), |m| m.end) - at) as u64;
        let Some(range) = hit else { break };
        at = if range.is_empty() {
            range.end + 1
        } else {
            range.end
        };
        found.push(range);
    }
    if let Some(stats) = stats {
        stats.calls += calls;
        stats.matches += found.len() as u64;
        stats.scanned_bytes += scanned;
    }
    found
}

/// True when `hit` is on the line of the match `want`, or both are absent.
fn line_hit_is_right(
    hay: &[u8],
    hit: Option<MatchRange>,
    want: Option<&MatchRange>,
    term: u8,
) -> bool {
    let (Some(hit), Some(want)) = (hit, want) else {
        return hit.is_none() && want.is_none();
    };
    let at = want.start;
    let from = hay[..at]
        .iter()
        .rposition(|&b| b == term)
        .map_or(0, |i| i + 1);
    let to = hay[at..]
        .iter()
        .position(|&b| b == term)
        .map_or(hay.len(), |i| at + i);
    from <= hit.start && hit.start <= to
}

fn compare_one(
    runners: &mut [(&str, Runner)],
    case: (&[u8], u8),
    rng: &mut Rng,
    stats: &mut Stats,
) {
    let (hay, term) = case;
    let (head, tail) = runners.split_at_mut(1);
    let reference = &mut head[0].1;
    reference.begin(hay);
    let expected = all_matches(reference, hay, None);
    let offsets: Vec<usize> = (0..3).map(|_| rng.below(hay.len() + 1)).collect();
    let expected_from: Vec<Option<MatchRange>> =
        offsets.iter().map(|&at| reference.find(hay, at)).collect();
    for (name, runner) in tail.iter_mut() {
        runner.begin(hay);
        let actual = all_matches(runner, hay, Some(stats));
        let actual_from: Vec<Option<MatchRange>> =
            offsets.iter().map(|&at| runner.find(hay, at)).collect();
        let lines_differ = !runner.compiled.props().can_match_line_term
            && offsets.iter().zip(&expected_from).any(|(&at, want)| {
                let hit = runner.find_line(hay, at);
                !line_hit_is_right(hay, hit, want.as_ref(), term)
            });
        if actual != expected || actual_from != expected_from || lines_differ {
            stats.mismatches += 1;
            let shown = &hay[..hay.len().min(120)];
            eprintln!(
                "MISMATCH {name}: hay={:?} len={}\n  offsets={offsets:?}",
                String::from_utf8_lossy(shown),
                hay.len()
            );
            eprintln!(
                "  expected {:?}\n  actual   {:?}",
                &expected[..expected.len().min(6)],
                &actual[..actual.len().min(6)]
            );
            eprintln!("  expected_from {expected_from:?}\n  actual_from   {actual_from:?}");
        }
    }
}

/// Builds the reference plus every engine eligible for `config`.
fn runners_for(config: &SearchConfig, stats: &mut Stats) -> Option<Vec<(&'static str, Runner)>> {
    let reference = compile_forced(config, ForcedEngine::RegexAutomata).ok()??;
    let mut runners = vec![("regex-automata", Runner::new(reference))];
    let kinds = [
        ("bitap", ForcedEngine::ShortBitap),
        ("dfa", ForcedEngine::FlatDfa),
        ("nfa", ForcedEngine::BoundedNfa),
    ];
    for (name, kind) in kinds {
        if let Ok(Some(compiled)) = compile_forced(config, kind) {
            match kind {
                ForcedEngine::ShortBitap => stats.bitap += 1,
                ForcedEngine::FlatDfa => stats.dfa += 1,
                _ => stats.nfa += 1,
            }
            runners.push((name, Runner::new(compiled)));
        }
    }
    let auto = compile_engine(config).ok()?;
    stats.selected[selected_slot(auto.engine())] += 1;
    runners.push(("auto", Runner::new(auto)));
    Some(runners)
}

fn run_differential(seed: u64, target_bytes: u64) -> Stats {
    let mut rng = Rng(seed);
    let mut stats = Stats::default();
    while stats.scanned_bytes < target_bytes {
        let config = gen_config(&mut rng);
        let Some(mut runners) = runners_for(&config, &mut stats) else {
            continue;
        };
        stats.patterns += 1;
        let alphabet = pattern_alphabet(&config);
        for _ in 0..8 {
            let hay = gen_haystack(&mut rng, &alphabet);
            let before = stats.mismatches;
            compare_one(
                &mut runners,
                (&hay, config.line_terminator()),
                &mut rng,
                &mut stats,
            );
            stats.haystacks += 1;
            if stats.mismatches != before {
                eprintln!("  config: {}", describe(&config));
            }
        }
    }
    stats
}

fn seed(default: u64) -> u64 {
    std::env::var("NEOG_DIFF_SEED")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn target_bytes(default: u64) -> u64 {
    std::env::var("NEOG_DIFF_BYTES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

#[test]
fn custom_engines_match_regex_automata_on_a_quick_subset() {
    let stats = run_differential(0x5EED_0001, target_bytes(600_000));
    eprintln!("{stats:?}");
    assert_eq!(stats.mismatches, 0, "{stats:?}");
    assert!(
        stats.bitap > 10 && stats.dfa > 30 && stats.nfa > 30,
        "{stats:?}"
    );
}

/// The 10M+ run. Each haystack is scanned by the reference, three custom engines, and the
/// selected engine, so the transitions counted here are only the engines' own scans.
#[test]
#[ignore = "10M+ byte stress run, meant for --release"]
fn custom_engines_match_regex_automata_over_ten_million_bytes() {
    let wanted = target_bytes(12_000_000);
    let stats = run_differential(seed(0x5EED_0002), wanted);
    eprintln!("{stats:?}");
    assert_eq!(stats.mismatches, 0, "{stats:?}");
    assert!(stats.scanned_bytes >= wanted);
}

#[test]
fn state_explosion_falls_back_to_the_nfa_and_stays_exact() {
    let config = SearchConfig {
        patterns: vec!["(?:a|b)*a(?:a|b){15}c".to_owned()],
        ..SearchConfig::default()
    };
    let compiled = compile_forced(&config, ForcedEngine::FlatDfa)
        .ok()
        .flatten();
    let compiled = compiled.expect("the pattern fits the NFA cap");
    let reference = compile_forced(&config, ForcedEngine::RegexAutomata)
        .ok()
        .flatten();
    let mut dfa = Runner::new(compiled);
    let mut oracle = Runner::new(reference.expect("reference builds"));
    let mut rng = Rng(7);
    let mut hay = Vec::new();
    for _ in 0..60_000 {
        hay.push(*rng.pick(b"ab"));
    }
    hay.extend_from_slice(b"abababababababababc zz");
    dfa.begin(&hay);
    oracle.begin(&hay);
    assert_eq!(
        all_matches(&mut dfa, &hay, None),
        all_matches(&mut oracle, &hay, None)
    );
    assert!(
        dfa.scratch.dfa_fell_back(),
        "2^16 states cannot fit the cache"
    );
    dfa.scratch.begin_file();
    assert!(!dfa.scratch.dfa_fell_back(), "a new file starts on the DFA");
    dfa.begin(&hay);
    assert_eq!(
        all_matches(&mut dfa, &hay, None),
        all_matches(&mut oracle, &hay, None)
    );
}

/// The words a `-w` pattern is made of. They hold `k` and `s`, which Unicode folding ties to
/// the Kelvin sign and the long s, and word and non-word bytes that sit next to each other.
const WORDS: [&str; 16] = [
    "data", "error", "k", "s", "ks", "Sk", "a", "ab", "ba", "x_y", "x-y", "9", "_", "a b", "if",
    "ERR",
];

/// Bytes that go around a word in a haystack: word bytes, separators, the non-ASCII
/// characters whose Unicode class decides a boundary, and bytes that are not UTF-8.
const AROUND: [&[u8]; 20] = [
    b"",
    b"",
    b" ",
    b"-",
    b".",
    b"_",
    b"a",
    b"Z",
    b"7",
    b"\n",
    "é".as_bytes(),
    "日".as_bytes(),
    "\u{212A}".as_bytes(),
    "\u{17F}".as_bytes(),
    "\u{0301}".as_bytes(),
    "—".as_bytes(),
    b"\x80",
    b"\xC3",
    b"\xFF",
    b"\r\n",
];

fn gen_word_config(rng: &mut Rng) -> SearchConfig {
    let mut patterns = vec![(*rng.pick(&WORDS)).to_owned()];
    if rng.chance(6) {
        patterns.push((*rng.pick(&WORDS)).to_owned());
    }
    if rng.chance(5) {
        patterns[0].push_str("[a-z]");
    }
    SearchConfig {
        patterns,
        case_mode: match rng.below(5) {
            0 | 1 => CaseMode::Insensitive,
            2 => CaseMode::Smart,
            _ => CaseMode::Sensitive,
        },
        word_regexp: true,
        line_regexp: rng.chance(4),
        unicode: !rng.chance(15),
        crlf: rng.chance(4),
        null_data: rng.chance(3),
        multiline: rng.chance(4),
        fixed_strings: rng.chance(10),
        ..SearchConfig::default()
    }
}

/// A word in the other case, or with some letters in the other case.
fn mutate_case(rng: &mut Rng, word: &str) -> Vec<u8> {
    word.bytes()
        .map(|byte| match rng.below(4) {
            0 => byte.to_ascii_uppercase(),
            1 => byte.to_ascii_lowercase(),
            _ => byte,
        })
        .collect()
}

fn gen_word_haystack(rng: &mut Rng, config: &SearchConfig) -> Vec<u8> {
    let words: Vec<&str> = config.patterns.iter().map(String::as_str).collect();
    let mut hay = Vec::new();
    for _ in 0..=rng.below(14) {
        hay.extend_from_slice(rng.pick(&AROUND));
        if rng.chance(70) {
            let word = rng.pick(&words);
            let word = word.trim_end_matches("[a-z]");
            hay.extend_from_slice(&mutate_case(rng, word));
        }
        hay.extend_from_slice(rng.pick(&AROUND));
    }
    hay
}

fn run_word_differential(seed: u64, haystacks: usize) -> Stats {
    let mut rng = Rng(seed);
    let mut stats = Stats::default();
    while stats.haystacks < haystacks {
        let config = gen_word_config(&mut rng);
        let Ok(Some(reference)) = compile_forced(&config, ForcedEngine::RegexAutomata) else {
            continue;
        };
        let Ok(auto) = compile_engine(&config) else {
            continue;
        };
        stats.selected[selected_slot(auto.engine())] += 1;
        if let SearchEngine::RegexAutomata(engine) = auto.engine() {
            stats.word_literal += usize::from(engine.is_word_literal());
        }
        let mut runners = vec![
            ("regex-automata", Runner::new(reference)),
            ("auto", Runner::new(auto)),
        ];
        stats.patterns += 1;
        for _ in 0..8 {
            let hay = gen_word_haystack(&mut rng, &config);
            let before = stats.mismatches;
            let case = (&hay[..], config.line_terminator());
            compare_one(&mut runners, case, &mut rng, &mut stats);
            stats.haystacks += 1;
            if stats.mismatches != before {
                eprintln!("  config: {}", describe(&config));
            }
        }
    }
    stats
}

fn word_cases(default: usize) -> usize {
    std::env::var("NEOG_DIFF_WORD_CASES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

#[test]
fn word_literals_match_regex_automata_on_a_quick_subset() {
    let stats = run_word_differential(0x5EED_0301, word_cases(20_000));
    eprintln!("{stats:?}");
    assert_eq!(stats.mismatches, 0, "{stats:?}");
    assert!(stats.word_literal > 500, "{stats:?}");
}

/// The 1M-haystack run for the `-w` literal path.
#[test]
#[ignore = "1M haystacks, meant for --release"]
fn word_literals_match_regex_automata_over_a_million_haystacks() {
    let stats = run_word_differential(seed(0x5EED_0302), word_cases(1_000_000));
    eprintln!("{stats:?}");
    assert_eq!(stats.mismatches, 0, "{stats:?}");
    assert!(stats.word_literal > 20_000, "{stats:?}");
}
