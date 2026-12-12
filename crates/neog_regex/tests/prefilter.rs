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

fn run(engine: &CompiledEngine, hay: &[u8], at: usize) -> (Option<(usize, usize)>, Option<usize>) {
    let mut scratch = SearchScratch::new(engine);
    let (found, line) = match engine.engine() {
        SearchEngine::RegexAutomata(e) => (
            e.find_next_match(hay, at, &mut scratch),
            e.find_line_hit(hay, at, &mut scratch),
        ),
        SearchEngine::SingleLiteral(e) => (
            e.find_next_match(hay, at, &mut scratch),
            e.find_line_hit(hay, at, &mut scratch),
        ),
        other => panic!("unexpected engine {}", other.kind_name()),
    };
    (found.map(|m| (m.start, m.end)), line.map(|m| m.start))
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

const HAYSTACKS: [&str; 12] = [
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
];

const PATTERNS: [&str; 14] = [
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
    let engine = compile_engine(&config("[a-z]+[0-9]+")).expect("compiles");
    if let SearchEngine::RegexAutomata(regex) = engine.engine() {
        assert_eq!(regex.prefilter_literal(), None);
    }
}
