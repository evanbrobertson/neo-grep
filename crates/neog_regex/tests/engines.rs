//! Black-box tests: a `SearchConfig` goes in, matches and properties come out.

use neog_common::{BinaryMode, CaseMode, SearchConfig};
use neog_regex::{
    CompileError, CompiledEngine, EngineOps, ForcedEngine, MatchRange, SearchEngine, SearchScratch,
    compile_engine, compile_forced,
};

fn config(patterns: &[&str]) -> SearchConfig {
    SearchConfig {
        patterns: patterns.iter().map(|p| (*p).to_owned()).collect(),
        ..SearchConfig::default()
    }
}

fn compile(cfg: &SearchConfig) -> CompiledEngine {
    match compile_engine(cfg) {
        Ok(compiled) => compiled,
        Err(error) => panic!("compile failed: {error}"),
    }
}

/// Runs `find_next_match` through whichever engine `compiled` holds.
fn find_at(compiled: &CompiledEngine, hay: &[u8], at: usize) -> Option<(usize, usize)> {
    let mut scratch = SearchScratch::new(compiled);
    let found = match compiled.engine() {
        SearchEngine::SingleLiteral(e) => {
            e.begin_window(hay, &mut scratch);
            e.find_next_match(hay, at, &mut scratch)
        }
        SearchEngine::AsciiCaseInsensitiveLiteral(e) => {
            e.begin_window(hay, &mut scratch);
            e.find_next_match(hay, at, &mut scratch)
        }
        SearchEngine::MultiLiteral(e) => {
            e.begin_window(hay, &mut scratch);
            e.find_next_match(hay, at, &mut scratch)
        }
        SearchEngine::RegexAutomata(e) => {
            e.begin_window(hay, &mut scratch);
            e.find_next_match(hay, at, &mut scratch)
        }
        SearchEngine::ShortBitap(e) => {
            e.begin_window(hay, &mut scratch);
            e.find_next_match(hay, at, &mut scratch)
        }
        SearchEngine::CustomFlatDfa(e) => e.find_next_match(hay, at, &mut scratch),
        SearchEngine::CustomBoundedNfa(e) => e.find_next_match(hay, at, &mut scratch),
    };
    found.map(|MatchRange { start, end }| (start, end))
}

fn find(cfg: &SearchConfig, hay: &str) -> Option<(usize, usize)> {
    find_at(&compile(cfg), hay.as_bytes(), 0)
}

fn kind(cfg: &SearchConfig) -> &'static str {
    compile(cfg).engine().kind_name()
}

#[test]
fn a_plain_literal_uses_the_single_literal_engine() {
    let cfg = config(&["needle"]);
    assert_eq!(kind(&cfg), "single-literal");
    assert_eq!(find(&cfg, "hay needle hay"), Some((4, 10)));
    assert_eq!(find(&cfg, "no match here"), None);
    let compiled = compile(&cfg);
    assert_eq!(find_at(&compiled, b"needle needle", 1), Some((7, 13)));
    assert_eq!(find_at(&compiled, b"needle", 7), None);
}

#[test]
fn fixed_strings_escape_metacharacters() {
    let mut cfg = config(&["a.b"]);
    cfg.fixed_strings = true;
    assert_eq!(kind(&cfg), "single-literal");
    assert_eq!(find(&cfg, "axb a.b"), Some((4, 7)));
    let mut sets = config(&["a+", "b*"]);
    sets.fixed_strings = true;
    assert_eq!(kind(&sets), "multi-literal");
    assert_eq!(find(&sets, "aaa b* a+"), Some((4, 6)));
}

#[test]
fn case_insensitive_ascii_literals_use_the_rare_byte_engine() {
    let mut cfg = config(&["Hello"]);
    cfg.case_mode = CaseMode::Insensitive;
    assert_eq!(kind(&cfg), "ascii-case-insensitive-literal");
    assert_eq!(find(&cfg, "say hELLo there"), Some((4, 9)));
    assert_eq!(find(&cfg, "say help there"), None);
    let compiled = compile(&cfg);
    assert_eq!(find_at(&compiled, b"hello hello", 1), Some((6, 11)));
    assert_eq!(find_at(&compiled, b"hell", 0), None);
}

#[test]
fn one_byte_case_insensitive_needle_scans_both_cases() {
    let mut cfg = config(&["a"]);
    cfg.case_mode = CaseMode::Insensitive;
    assert_eq!(kind(&cfg), "ascii-case-insensitive-literal");
    assert_eq!(find(&cfg, "xxAxx"), Some((2, 3)));
    assert_eq!(find(&cfg, "xxaxx"), Some((2, 3)));
    assert_eq!(find(&cfg, "xxxx"), None);
}

#[test]
fn k_and_s_needles_fall_back_on_non_ascii_windows() {
    let mut cfg = config(&["k"]);
    cfg.case_mode = CaseMode::Insensitive;
    let compiled = compile(&cfg);
    assert_eq!(
        compiled.engine().kind_name(),
        "ascii-case-insensitive-literal"
    );
    assert_eq!(find_at(&compiled, b"abK", 0), Some((2, 3)));
    let kelvin = "x\u{212A}".as_bytes();
    assert_eq!(find_at(&compiled, kelvin, 0), Some((1, 4)));
    let mut sharp = config(&["ss"]);
    sharp.case_mode = CaseMode::Insensitive;
    assert_eq!(find(&sharp, "a\u{17F}s"), Some((1, 4)));
    assert_eq!(find(&sharp, "aSS"), Some((1, 3)));
}

#[test]
fn non_ascii_needles_use_the_regex_engine() {
    let mut cfg = config(&["caf\u{e9}"]);
    cfg.case_mode = CaseMode::Insensitive;
    assert_eq!(kind(&cfg), "regex-automata");
    assert_eq!(find(&cfg, "CAF\u{c9}!"), Some((0, 5)));
}

#[test]
fn multi_literal_is_leftmost_first_like_a_regex() {
    let cfg = config(&["foo", "foobar"]);
    assert_eq!(kind(&cfg), "multi-literal");
    assert_eq!(find(&cfg, "xx foobar"), Some((3, 6)));
    let reversed = config(&["foobar", "foo"]);
    assert_eq!(find(&reversed, "xx foobar"), Some((3, 9)));
    assert_eq!(find(&reversed, "xx fo"), None);
}

#[test]
fn smart_case_follows_the_literals_of_the_pattern() {
    let mut lower = config(&["foo"]);
    lower.case_mode = CaseMode::Smart;
    assert_eq!(find(&lower, "FOO"), Some((0, 3)));
    let mut upper = config(&["Foo"]);
    upper.case_mode = CaseMode::Smart;
    assert_eq!(find(&upper, "foo"), None);
    assert_eq!(find(&upper, "Foo"), Some((0, 3)));
    let mut class_only = config(&[r"\w+"]);
    class_only.case_mode = CaseMode::Smart;
    assert_eq!(kind(&class_only), "regex-automata");
    let mut escaped = config(&[r"\p{Lowercase}"]);
    escaped.case_mode = CaseMode::Smart;
    assert_eq!(find(&escaped, "A"), None);
}

#[test]
fn smart_case_joins_all_patterns_before_deciding() {
    let mut cfg = config(&["foo", "Bar"]);
    cfg.case_mode = CaseMode::Smart;
    assert_eq!(find(&cfg, "FOO"), None);
    assert_eq!(find(&cfg, "foo"), Some((0, 3)));
    let mut fixed = config(&["foo"]);
    fixed.case_mode = CaseMode::Smart;
    fixed.fixed_strings = true;
    assert_eq!(find(&fixed, "FOO"), Some((0, 3)));
    let mut bracket = config(&["[A-Z]oo"]);
    bracket.case_mode = CaseMode::Smart;
    assert_eq!(find(&bracket, "xoo"), None);
}

#[test]
fn word_regexp_uses_half_boundaries() {
    let mut cfg = config(&["foo"]);
    cfg.word_regexp = true;
    assert_eq!(kind(&cfg), "regex-automata");
    assert_eq!(find(&cfg, "foobar foo"), Some((7, 10)));
    assert_eq!(find(&cfg, "foo_bar"), None);
    let mut plus = config(&["+"]);
    plus.fixed_strings = true;
    plus.word_regexp = true;
    assert_eq!(find(&plus, "a + b"), Some((2, 3)));
    assert_eq!(find(&plus, "a+b"), None);
}

fn is_word_literal(cfg: &SearchConfig) -> bool {
    match compile(cfg).engine() {
        SearchEngine::RegexAutomata(engine) => engine.is_word_literal(),
        _ => false,
    }
}

#[test]
fn a_word_wrapped_literal_is_found_without_the_regex() {
    let mut cfg = config(&["data"]);
    cfg.word_regexp = true;
    assert!(is_word_literal(&cfg));
    assert_eq!(find(&cfg, "metadata database data_x data."), Some((25, 29)));
    assert_eq!(find(&cfg, "data"), Some((0, 4)));
    assert_eq!(find(&cfg, "metadata"), None);
    let compiled = compile(&cfg);
    assert_eq!(find_at(&compiled, b"data data", 1), Some((5, 9)));
    // The byte before `at` is look-behind context: a word byte there rejects the match.
    assert_eq!(find_at(&compiled, b"xdata data", 1), Some((6, 10)));
    let mut folded = config(&["Error"]);
    folded.word_regexp = true;
    folded.case_mode = CaseMode::Insensitive;
    assert!(
        !is_word_literal(&folded),
        "a literal that ignores case stays with the regex"
    );
    assert_eq!(find(&folded, "errors ERROR"), Some((7, 12)));
}

#[test]
fn a_word_literal_asks_the_regex_about_non_ascii_neighbours() {
    let mut cfg = config(&["data"]);
    cfg.word_regexp = true;
    // Letters and digits beyond ASCII are word characters, other symbols are not.
    assert_eq!(find(&cfg, "édata data"), Some((7, 11)));
    assert_eq!(find(&cfg, "data\u{0661} —data"), Some((10, 14)));
    cfg.unicode = false;
    assert_eq!(find(&cfg, "édata"), Some((2, 6)));
}

#[test]
fn a_word_with_k_or_s_ignores_case_like_unicode_does() {
    let mut cfg = config(&["ask"]);
    cfg.word_regexp = true;
    cfg.case_mode = CaseMode::Insensitive;
    assert_eq!(find(&cfg, "task ASK"), Some((5, 8)));
    // The Kelvin sign folds to k and the long s folds to s, so these are matches.
    assert_eq!(find(&cfg, "x a\u{17F}k"), Some((2, 6)));
    assert_eq!(find(&cfg, "x as\u{212A}"), Some((2, 7)));
}

#[test]
fn only_a_lone_ascii_literal_is_a_word_literal() {
    for pattern in ["foo[0-9]+", "foo|bar", "é", "(foo)"] {
        let mut cfg = config(&[pattern]);
        cfg.word_regexp = true;
        assert!(!is_word_literal(&cfg), "{pattern}");
    }
    let mut lines = config(&["foo"]);
    lines.word_regexp = true;
    lines.line_regexp = true;
    assert!(!is_word_literal(&lines));
    let mut plain = config(&["foo"]);
    assert!(!is_word_literal(&plain));
    plain.word_regexp = true;
    assert!(is_word_literal(&plain));
}

#[test]
fn line_regexp_anchors_to_line_boundaries() {
    let mut cfg = config(&["foo|bar"]);
    cfg.line_regexp = true;
    assert_eq!(find(&cfg, "foobar\nbar\nx"), Some((7, 10)));
    assert_eq!(find(&cfg, "xfoo\nfoox"), None);
    let mut empty = config(&[""]);
    empty.line_regexp = true;
    assert_eq!(find(&empty, "a\n\nb"), Some((2, 2)));
}

#[test]
fn text_anchors_become_line_anchors_in_line_mode() {
    let cfg = config(&[r"\Afoo"]);
    assert_eq!(find(&cfg, "x\nfoo"), Some((2, 5)));
    assert!(!compile(&cfg).props().has_text_anchors);
    assert!(compile(&cfg).props().has_line_anchors);
    let end = config(&[r"foo\z"]);
    assert_eq!(find(&end, "foo\nbar"), Some((0, 3)));
    let mut multiline = config(&[r"\Afoo"]);
    multiline.multiline = true;
    assert_eq!(find(&multiline, "x\nfoo"), None);
    assert!(compile(&multiline).props().has_text_anchors);
}

#[test]
fn a_pattern_cannot_match_the_line_terminator() {
    assert_eq!(
        compile_engine(&config(&[r"a\nb"])).unwrap_err(),
        CompileError::LineTerminatorNotAllowed { byte: b'\n' }
    );
    assert!(compile_engine(&config(&["[\\n]"])).is_err());
    assert!(compile_engine(&config(&[r"\n{0}x"])).is_ok());
    let mut crlf = config(&[r"a\rb"]);
    crlf.crlf = true;
    assert_eq!(
        compile_engine(&crlf).unwrap_err(),
        CompileError::LineTerminatorNotAllowed { byte: b'\r' }
    );
    let mut nul = config(&[r"a\x00b"]);
    nul.null_data = true;
    assert_eq!(
        compile_engine(&nul).unwrap_err(),
        CompileError::LineTerminatorNotAllowed { byte: 0 }
    );
    let mut multiline = config(&[r"a\nb"]);
    multiline.multiline = true;
    assert_eq!(find(&multiline, "xa\nb"), Some((1, 4)));
}

#[test]
fn classes_lose_the_line_terminator() {
    let cfg = config(&["a[^b]c"]);
    assert_eq!(find(&cfg, "a\nc\nabc\nazc"), Some((8, 11)));
    let props = *compile(&cfg).props();
    assert!(!props.can_match_line_term);
    let mut dotall = config(&["a.c"]);
    dotall.multiline = true;
    dotall.multiline_dotall = true;
    assert!(compile(&dotall).props().can_match_line_term);
    assert_eq!(find(&dotall, "a\nc"), Some((0, 3)));
}

#[test]
fn nul_is_banned_unless_binary_detection_is_off() {
    let cfg = config(&[r"a\x00"]);
    assert_eq!(
        compile_engine(&cfg).unwrap_err(),
        CompileError::NulByteBanned
    );
    let mut convert = cfg.clone();
    convert.binary_mode = BinaryMode::Convert;
    assert_eq!(
        compile_engine(&convert).unwrap_err(),
        CompileError::NulByteBanned
    );
    let mut text = cfg;
    text.binary_mode = BinaryMode::Text;
    assert!(compile_engine(&text).is_ok());
    let mut dotted = config(&["."]);
    dotted.binary_mode = BinaryMode::Quit;
    assert_eq!(find(&dotted, "\0a"), Some((1, 2)));
}

#[test]
fn syntax_errors_render_like_regex_syntax() {
    let error = compile_engine(&config(&["*"])).unwrap_err();
    let text = error.to_string();
    assert!(text.starts_with("regex parse error:\n    (?:*)"), "{text}");
    assert!(
        text.ends_with("error: repetition operator missing expression"),
        "{text}"
    );
    let duplicate = compile_engine(&config(&["(?P<x>a)", "(?P<x>b)"])).unwrap_err();
    assert!(
        duplicate
            .to_string()
            .contains("duplicate capture group name")
    );
}

#[test]
fn null_data_anchors_follow_the_nul_terminator() {
    let mut cfg = config(&["^b"]);
    cfg.null_data = true;
    assert_eq!(find(&cfg, "a\nb"), None);
    assert_eq!(find(&cfg, "a\0b"), Some((2, 3)));
    let mut end = config(&["a$"]);
    end.null_data = true;
    assert_eq!(find(&end, "a\nb"), None);
    assert_eq!(find(&end, "ba\0"), Some((1, 2)));
}

#[test]
fn crlf_anchors_sit_before_the_carriage_return() {
    let mut cfg = config(&["c$"]);
    cfg.crlf = true;
    assert_eq!(find(&cfg, "abc\r\n"), Some((2, 3)));
    let plain = config(&["c$"]);
    assert_eq!(find(&plain, "abc\r\n"), None);
}

#[test]
fn empty_matches_and_empty_pattern_sets() {
    let cfg = config(&[""]);
    assert!(compile(&cfg).props().can_match_empty);
    assert_eq!(find(&cfg, "abc"), Some((0, 0)));
    let compiled = compile(&cfg);
    assert_eq!(find_at(&compiled, "\u{e9}".as_bytes(), 1), Some((1, 1)));
    let none = config(&[]);
    assert_eq!(find(&none, "anything"), None);
    let star = config(&["a*"]);
    assert_eq!(find(&star, "baa"), Some((0, 0)));
    assert_eq!(find_at(&compile(&star), b"baa", 1), Some((1, 3)));
}

#[test]
fn capture_groups_fill_scratch_and_names_resolve() {
    let mut cfg = config(&[r"(?P<word>[a-z]+)-(\d+)"]);
    cfg.need_captures = true;
    let compiled = compile(&cfg);
    assert_eq!(compiled.props().capture_group_count, 2);
    assert_eq!(compiled.props().slot_group_count(), 3);
    assert_eq!(compiled.capture_name_index("word"), Some(1));
    assert_eq!(compiled.capture_name_index("missing"), None);
    let SearchEngine::RegexAutomata(engine) = compiled.engine() else {
        panic!("captures need the regex engine");
    };
    let mut scratch = SearchScratch::new(&compiled);
    assert!(engine.find_captures(b"x abc-42", 0, &mut scratch));
    let groups = scratch.group_ranges();
    assert_eq!(groups[0], Some(MatchRange::new(2, 8)));
    assert_eq!(groups[1], Some(MatchRange::new(2, 5)));
    assert_eq!(groups[2], Some(MatchRange::new(6, 8)));
    assert!(!engine.find_captures(b"nothing", 0, &mut scratch));
    assert_eq!(scratch.group_ranges()[0], None);
}

#[test]
fn literal_engines_report_group_zero_only() {
    let compiled = compile(&config(&["abc"]));
    let SearchEngine::SingleLiteral(engine) = compiled.engine() else {
        panic!("expected a single literal");
    };
    let mut scratch = SearchScratch::new(&compiled);
    assert!(engine.find_captures(b"xabc", 0, &mut scratch));
    assert_eq!(scratch.group_ranges(), [Some(MatchRange::new(1, 4))]);
}

#[test]
fn pattern_props_describe_the_final_pattern() {
    let anchored = *compile(&config(&["^foo$"])).props();
    assert!(anchored.has_line_anchors && !anchored.can_match_empty);
    let optional = *compile(&config(&["a?"])).props();
    assert!(optional.can_match_empty && !optional.has_line_anchors);
    let cr = *compile(&{
        let mut cfg = config(&[r"a\r?"]);
        cfg.multiline = true;
        cfg
    })
    .props();
    assert!(cr.can_match_cr);
    assert!(!compile(&config(&["abc"])).props().can_match_cr);
}

#[test]
fn engine_options_reach_the_regex() {
    let mut cfg = config(&[r"(a+)+$"]);
    cfg.regex_size_limit = Some(10);
    assert!(matches!(
        compile_engine(&cfg).unwrap_err(),
        CompileError::Build(_)
    ));
    let mut ascii = config(&[r"\w+"]);
    ascii.unicode = false;
    assert_eq!(find(&ascii, "\u{e9}ab"), Some((2, 4)));
    assert_eq!(find(&config(&[r"\w+"]), "\u{e9}ab"), Some((0, 4)));
}

#[test]
fn pcre2_is_reported_as_unsupported() {
    let mut cfg = config(&["a"]);
    cfg.engine = neog_common::config::RegexEngineChoice::Pcre2;
    assert!(matches!(
        compile_engine(&cfg).unwrap_err(),
        CompileError::Unsupported(_)
    ));
}

fn forced(cfg: &SearchConfig, kind: ForcedEngine) -> CompiledEngine {
    match compile_forced(cfg, kind) {
        Ok(Some(compiled)) => compiled,
        other => panic!(
            "{kind:?} should build for {:?}: {:?}",
            cfg.patterns,
            other.is_ok()
        ),
    }
}

fn spans(compiled: &CompiledEngine, hay: &[u8]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some((start, end)) = find_at(compiled, hay, at) {
        found.push((start, end));
        at = if start == end { end + 1 } else { end };
        if at > hay.len() {
            break;
        }
    }
    found
}

#[test]
fn fixed_length_class_runs_use_the_bitap_engine() {
    for pattern in [
        "ERR[0-9]{3}",
        "[A-Z]{2}-[0-9]{4}",
        "0x[0-9a-f]{8}",
        "a[bc]d",
    ] {
        assert_eq!(kind(&config(&[pattern])), "short-bitap", "{pattern}");
    }
    let mut cfg = config(&["warn[0-9]{2}"]);
    cfg.case_mode = CaseMode::Insensitive;
    assert_eq!(kind(&cfg), "short-bitap");
    assert_eq!(find(&cfg, "xx WaRn42 yy"), Some((3, 9)));
    assert_eq!(
        find(&config(&["ERR[0-9]{3}"]), "ERR12 ERR123"),
        Some((6, 12))
    );
}

#[test]
fn bitap_matches_never_overlap() {
    let compiled = compile(&config(&["[ab]{2}"]));
    assert_eq!(compiled.engine().kind_name(), "short-bitap");
    assert_eq!(spans(&compiled, b"abababa"), vec![(0, 2), (2, 4), (4, 6)]);
    let run = compile(&config(&["aa[ab]"]));
    assert_eq!(spans(&run, b"aaaaaaa"), vec![(0, 3), (3, 6)]);
}

#[test]
fn literals_keep_priority_over_bitap() {
    assert_eq!(kind(&config(&["needle"])), "single-literal");
    let mut cfg = config(&["warn"]);
    cfg.case_mode = CaseMode::Insensitive;
    assert_eq!(kind(&cfg), "ascii-case-insensitive-literal");
}

#[test]
fn bitap_is_refused_beyond_fixed_ascii_classes() {
    assert_ne!(kind(&config(&["a[0-9]{1,3}"])), "short-bitap");
    assert_ne!(kind(&config(&["a[0-9]+"])), "short-bitap");
    assert_ne!(kind(&config(&["^a[0-9]"])), "short-bitap");
    assert_ne!(kind(&config(&["(a)[0-9]"])), "short-bitap");
    assert_ne!(kind(&config(&["a|bc"])), "short-bitap");
    assert_ne!(kind(&config(&["a.c"])), "short-bitap");
    let too_long = format!("a{}", "[0-9]".repeat(64));
    assert_ne!(kind(&config(&[too_long.as_str()])), "short-bitap");
    let longest = "[0-9]".repeat(64);
    assert_eq!(kind(&config(&[longest.as_str()])), "short-bitap");
}

#[test]
fn gated_bitap_follows_the_kelvin_sign_off_ascii_windows() {
    let mut cfg = config(&["k[0-9]{2}"]);
    cfg.case_mode = CaseMode::Insensitive;
    let compiled = compile(&cfg);
    assert_eq!(compiled.engine().kind_name(), "short-bitap");
    assert_eq!(find_at(&compiled, b"ab K12", 0), Some((3, 6)));
    assert_eq!(
        find_at(&compiled, "\u{e9} \u{212A}12".as_bytes(), 0),
        Some((3, 8))
    );
}

#[test]
fn rare_start_bytes_select_the_flat_dfa() {
    for pattern in ["TODO|FIXME|XXX", "\\);$", "Z(?:ab|cd)"] {
        assert_eq!(kind(&config(&[pattern])), "flat-table-dfa", "{pattern}");
    }
    assert_eq!(find(&config(&["TODO|FIXME"]), "a FIXME b"), Some((2, 7)));
    for pattern in ["[a-z]+@[a-z]+", "e(?:ab|cd)", "(Z)(?:ab|cd)", "\\bfoo\\b"] {
        assert_eq!(kind(&config(&[pattern])), "regex-automata", "{pattern}");
    }
}

#[test]
fn the_flat_dfa_is_exact_at_the_end_of_input_and_on_line_anchors() {
    let todo = forced(&config(&["TODO|FIXME"]), ForcedEngine::FlatDfa);
    let long_tail = format!("{}TODO", "x".repeat(5_000));
    assert_eq!(spans(&todo, long_tail.as_bytes()), vec![(5_000, 5_004)]);
    assert_eq!(spans(&todo, b"TODOFIXMETOD"), vec![(0, 4), (4, 9)]);
    let anchored = forced(&config(&["^ab$"]), ForcedEngine::FlatDfa);
    assert_eq!(spans(&anchored, b"ab\nxab\nab"), vec![(0, 2), (7, 9)]);
    let dollar = forced(&config(&["foo$"]), ForcedEngine::FlatDfa);
    assert_eq!(spans(&dollar, b"foo\nfoo foo"), vec![(0, 3), (8, 11)]);
    let word = forced(&config(&["a+b"]), ForcedEngine::FlatDfa);
    assert_eq!(spans(&word, b"caaab aab b"), vec![(1, 5), (6, 9)]);
}

#[test]
fn leftmost_first_is_kept_by_every_custom_engine() {
    for kind in [ForcedEngine::FlatDfa, ForcedEngine::BoundedNfa] {
        let alt = forced(&config(&["a|ab|abc"]), kind);
        assert_eq!(spans(&alt, b"abc"), vec![(0, 1)], "{kind:?}");
        let lazy = forced(&config(&["a+?b|a+"]), kind);
        assert_eq!(spans(&lazy, b"aaac"), vec![(0, 3)], "{kind:?}");
        let empty = forced(&config(&["x*"]), kind);
        assert_eq!(
            spans(&empty, b"axx"),
            vec![(0, 0), (1, 3), (3, 3)],
            "{kind:?}"
        );
    }
}

#[test]
fn the_nfa_engine_handles_word_boundaries_the_dfa_refuses() {
    let mut cfg = config(&["foo"]);
    cfg.word_regexp = true;
    assert!(
        compile_forced(&cfg, ForcedEngine::FlatDfa)
            .unwrap()
            .is_none()
    );
    let nfa = forced(&cfg, ForcedEngine::BoundedNfa);
    assert_eq!(spans(&nfa, b"foo foobar xfoo foo"), vec![(0, 3), (16, 19)]);
}

#[test]
fn captures_keep_a_pattern_on_the_general_engine() {
    let cfg = config(&["(ERR)[0-9]{3}"]);
    assert_eq!(kind(&cfg), "regex-automata");
    assert!(
        compile_forced(&cfg, ForcedEngine::ShortBitap)
            .unwrap()
            .is_none()
    );
    assert!(
        compile_forced(&cfg, ForcedEngine::FlatDfa)
            .unwrap()
            .is_none()
    );
}

#[test]
fn custom_scratch_stays_within_the_dfa_cache_budget() {
    let compiled = forced(&config(&["TODO|FIXME"]), ForcedEngine::FlatDfa);
    let scratch = SearchScratch::new(&compiled);
    let bytes = scratch.cache_memory_bytes();
    assert!(
        bytes > 0 && bytes <= neog_common::limits::MAX_DFA_CACHE_BYTES,
        "{bytes}"
    );
}

#[test]
fn an_explicit_size_limit_keeps_the_pattern_on_the_general_engine() {
    let mut cfg = config(&["ERR[0-9]{3}"]);
    assert_eq!(kind(&cfg), "short-bitap");
    cfg.regex_size_limit = Some(1);
    assert!(matches!(compile_engine(&cfg), Err(CompileError::Build(_))));
    cfg.regex_size_limit = None;
    cfg.dfa_size_limit = Some(1 << 20);
    assert_eq!(kind(&cfg), "regex-automata");
}
