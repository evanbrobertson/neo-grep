//! The required-literal prefilter must find exactly what the plain regex finds. Each case
//! runs the engine the selector picks and the `regex-automata` reference over many
//! haystacks and start offsets, with whole-match and line-only searches.

use neog_common::{CaseMode, SearchConfig};
use neog_regex::{
    CompiledEngine, EngineOps, ForcedEngine, SearchEngine, SearchScratch, compile_engine,
    compile_forced,
};

fn config(pattern: &str) -> SearchConfig {
    SearchConfig {
        patterns: vec![pattern.to_owned()],
        ..SearchConfig::default()
    }
}

fn reference(cfg: &SearchConfig) -> CompiledEngine {
    match compile_forced(cfg, ForcedEngine::RegexAutomata) {
        Ok(Some(engine)) => engine,
        other => panic!("no reference engine: {:?}", other.map(|e| e.is_some())),
    }
}

fn both<E: EngineOps>(
    engine: &E,
    hay: &[u8],
    at: usize,
    scratch: &mut SearchScratch,
) -> (Option<(usize, usize)>, Option<usize>) {
    engine.begin_window(hay, scratch);
    let found = engine.find_next_match(hay, at, scratch);
    let line = engine.find_line_hit(hay, at, scratch);
    (found.map(|m| (m.start, m.end)), line.map(|m| m.start))
}

fn run(engine: &CompiledEngine, hay: &[u8], at: usize) -> (Option<(usize, usize)>, Option<usize>) {
    let mut scratch = SearchScratch::new(engine);
    match engine.engine() {
        SearchEngine::RegexAutomata(e) => both(&**e, hay, at, &mut scratch),
        SearchEngine::SingleLiteral(e) => both(e, hay, at, &mut scratch),
        SearchEngine::AsciiCaseInsensitiveLiteral(e) => both(e, hay, at, &mut scratch),
        SearchEngine::MultiLiteral(e) => both(&**e, hay, at, &mut scratch),
        SearchEngine::ShortBitap(e) => both(&**e, hay, at, &mut scratch),
        SearchEngine::CustomFlatDfa(e) => both(&**e, hay, at, &mut scratch),
        SearchEngine::CustomBoundedNfa(e) => both(&**e, hay, at, &mut scratch),
    }
}

fn line_bounds(hay: &[u8], pos: usize) -> (usize, usize) {
    let start = hay[..pos]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |i| i + 1);
    let end = hay[pos..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(hay.len(), |i| pos + i);
    (start, end)
}

const HAYSTACKS: [&str; 17] = [
    "",
    "no hit here\nnor here\n",
    "xxERRORyy\n",
    "a fooBar b\nfooBaz\nfooBar fooBar\n",
    "foobar\nfoo bar\nfoo  bar\nxfoo barx\n",
    "ErrorError ParseError\nTypeError\n\nlowError\nAError",
    "start fn a_handler end\nfn _handler\nfn b_handler fn c_handler\n",
    "foo\n\n\nfoobarfoo",
    "data x\nxdata\n data \ndata_data\nmetadata data!\n",
    "line one\r\nfoo bar\r\nfoo bar \r\n",
    "ünïcode foo bar ünï\nfoo bar\u{2003}\n",
    "needle\nneedle needle\nhay needle hay\n\nneedleneedle",
    "h=29706cab x\n 1234567 \ndeadbeef\nfacade12 cafe\nabcdefabcdef0123\n",
    "KEY = \"ijDRwHSsak5fbpRtIw7RGPbcWYXN4wifggc8ZzJ05n7DOawe\"\nshort token\n",
    "0123456789abcdef0123456789abcdef0123456789abcdef\nx\n01234567\n89abcdef0123456789abcdef0123",
    "Error\n Error\nxError\nFooError\nfooError\nFError\nFoError (Error) _Error\n9Error\nxx\nError",
    "x1abcd\nxabcd\n1abcd\nabcd\nx9abcd x abcd\naError bcError cError\nbError\n_handler a_handler",
];

const PATTERNS: [&str; 24] = [
    "foo[a-z]+bar|foobar",
    "[A-Z][a-z]+Error",
    "fn [a-z_]+_handler",
    "foo\\s+bar",
    "foo\\s*bar",
    "(?:foo|bar)baz",
    "^foo bar",
    "bar$",
    "\\bdata\\b",
    "needle+",
    "(needle)+",
    "xx(ERROR)yy",
    "foo(bar)?[a-z]*",
    "unï|ünï",
    "\\b[a-f0-9]{8}\\b",
    "[a-f0-9]{8}",
    "[A-Za-z0-9]{40,}",
    "h=[a-f0-9]{8}",
    "x[0-9]{7}y|[0-9]{7}",
    "x[0-9]?abcd",
    "(?:a|bc)Error",
    "[a-z]+_handler",
    "(?:fn )?[a-z]*Error",
    "\\w+Error",
];

fn check(cfg: &SearchConfig) {
    let plain = reference(cfg);
    let fast = match compile_engine(cfg) {
        Ok(engine) => engine,
        Err(error) => panic!("compile failed: {error}"),
    };
    for pattern in &cfg.patterns {
        for hay in HAYSTACKS {
            let bytes = hay.as_bytes();
            for at in 0..=bytes.len() {
                if !hay.is_char_boundary(at) {
                    continue;
                }
                let want = run(&plain, bytes, at);
                let got = run(&fast, bytes, at);
                assert_eq!(got.0, want.0, "{pattern:?} on {hay:?} at {at}");
                assert_eq!(
                    got.1.is_some(),
                    want.0.is_some(),
                    "line hit {pattern:?} {hay:?} {at}"
                );
                if let (Some(hit), Some((start, _))) = (got.1, want.0) {
                    let (from, to) = line_bounds(bytes, start);
                    assert!(
                        from <= hit && hit <= to,
                        "{pattern:?} {hay:?} at {at}: {hit}"
                    );
                }
            }
        }
    }
}

#[test]
fn every_pattern_agrees_with_the_plain_regex() {
    for pattern in PATTERNS {
        check(&config(pattern));
    }
}

#[test]
fn word_and_line_wrappers_agree() {
    for pattern in ["data", "foo bar", "needle", "foo", "Error"] {
        let mut word = config(pattern);
        word.word_regexp = true;
        check(&word);
        let mut line = config(pattern);
        line.line_regexp = true;
        check(&line);
    }
}

#[test]
fn crlf_and_null_data_agree() {
    let mut crlf = config("foo bar");
    crlf.crlf = true;
    check(&crlf);
    let mut ci = config("foo[a-z]+bar");
    ci.case_mode = CaseMode::Insensitive;
    check(&ci);
}

#[test]
fn a_selective_pattern_gets_a_prefilter() {
    let engine = compile_engine(&config("[A-Z][a-z]+Error")).expect("compiles");
    match engine.engine() {
        SearchEngine::RegexAutomata(regex) => {
            assert_eq!(regex.prefilter_literal(), Some(b"Error".as_slice()));
        }
        other => panic!("unexpected engine {}", other.kind_name()),
    }
    let engine = match compile_engine(&config("\\b[a-f0-9]{8}\\b")) {
        Ok(engine) => engine,
        Err(error) => panic!("compile failed: {error}"),
    };
    match engine.engine() {
        SearchEngine::RegexAutomata(regex) => assert_eq!(regex.prefilter_run(), Some(8)),
        other => panic!("unexpected engine {}", other.kind_name()),
    }
    let engine = compile_engine(&config("[a-z]+[0-9]+")).expect("compiles");
    if let SearchEngine::RegexAutomata(regex) = engine.engine() {
        assert_eq!(regex.prefilter_literal(), None);
    }
}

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

/// Parts that can stand before a literal: they end with letters, digits, a multi-byte
/// character, nothing at all, or a boundary assertion.
const BEFORE_PARTS: [&str; 14] = [
    "[a-z]", "[a-z]+", "[A-Z]", "[0-9]?", "x", "(?:ab|c)", "(?:fn )?", "\\b", "\\w", "\\w*", "\\s",
    "[a-z_]*", "\\p{L}", "(?:q|)",
];

const LITERALS: [&str; 4] = ["Error", "abcd", "_handler", "x9z"];

#[test]
fn a_literal_after_generated_text_never_hides_a_match() {
    let mut rng = Rng(0x5EED_0FB3_F04E_0001);
    let alphabet: Vec<char> = "abcxzfn qAZ09_\n.\u{e9}".chars().collect();
    for _ in 0..200 {
        let parts = 1 + rng.below(3);
        let mut pattern: String = (0..parts)
            .map(|_| BEFORE_PARTS[rng.below(BEFORE_PARTS.len())])
            .collect();
        let literal = LITERALS[rng.below(LITERALS.len())];
        pattern.push_str(literal);
        let cfg = config(&pattern);
        let plain = reference(&cfg);
        let Ok(fast) = compile_engine(&cfg) else {
            panic!("{pattern:?} should compile");
        };
        for _ in 0..4 {
            let mut hay = String::new();
            for _ in 0..rng.below(24) {
                if rng.below(5) == 0 {
                    hay.push_str(literal);
                } else {
                    hay.push(alphabet[rng.below(alphabet.len())]);
                }
            }
            for at in (0..=hay.len()).filter(|&at| hay.is_char_boundary(at)) {
                assert_eq!(
                    run(&fast, hay.as_bytes(), at).0,
                    run(&plain, hay.as_bytes(), at).0,
                    "{pattern:?} on {hay:?} at {at}"
                );
            }
        }
    }
}
