//! Phase 1 engine throughput: the match loop of each engine kind over a 1 MiB haystack.
//!
//! Each case asserts the engine kind it expects, so a change to the engine selection shows up
//! as a failure here and not as a silently different benchmark.

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use neog_bench::{MIB, SearchFixture};
use neog_regex::{CompiledEngine, EngineOps, SearchEngine, SearchScratch};

/// About 1 MiB of prose lines with a log line every 20th and a rarer one every 97th.
fn haystack() -> Vec<u8> {
    let mut data = Vec::with_capacity(MIB + 128);
    let mut line = 0_u64;
    while data.len() < MIB {
        let text = if line.is_multiple_of(97) {
            format!("WARN code={line} reset by peer, see support@example.com\n")
        } else if line.is_multiple_of(20) {
            format!("ERROR code={line} handler_{} failed\n", line % 7)
        } else {
            String::from("the quick brown fox jumps over the lazy dog and keeps running\n")
        };
        data.extend_from_slice(text.as_bytes());
        line += 1;
    }
    data
}

/// Counts every non-overlapping match, the way the search loop walks a window.
fn count_matches<E: EngineOps>(engine: &E, haystack: &[u8], scratch: &mut SearchScratch) -> usize {
    engine.begin_window(haystack, scratch);
    let (mut at, mut count) = (0, 0);
    while let Some(found) = engine.find_next_match(haystack, at, scratch) {
        count += 1;
        at = if found.is_empty() {
            found.end + 1
        } else {
            found.end
        };
        if at > haystack.len() {
            break;
        }
    }
    count
}

fn count_with(compiled: &CompiledEngine, haystack: &[u8], scratch: &mut SearchScratch) -> usize {
    match compiled.engine() {
        SearchEngine::SingleLiteral(engine) => count_matches(engine, haystack, scratch),
        SearchEngine::AsciiCaseInsensitiveLiteral(engine) => {
            count_matches(engine, haystack, scratch)
        }
        SearchEngine::MultiLiteral(engine) => count_matches(&**engine, haystack, scratch),
        SearchEngine::RegexAutomata(engine) => count_matches(&**engine, haystack, scratch),
        SearchEngine::ShortBitap(engine) => count_matches(&**engine, haystack, scratch),
        SearchEngine::CustomFlatDfa(engine) => count_matches(&**engine, haystack, scratch),
        SearchEngine::CustomBoundedNfa(engine) => count_matches(&**engine, haystack, scratch),
    }
}

fn engines(criterion: &mut Criterion) {
    let haystack = haystack();
    // The vector Teddy search is x86-64 only; elsewhere the regex engine takes the set.
    let folded = if cfg!(target_arch = "x86_64") {
        "multi-literal"
    } else {
        "regex-automata"
    };
    let cases: [(&str, &[&str], &str); 7] = [
        ("literal", &["ERROR", "x"], "single-literal"),
        (
            "ignore_case_literal",
            &["-i", "error", "x"],
            "ascii-case-insensitive-literal",
        ),
        (
            "multi_literal",
            &["-e", "ERROR", "-e", "WARN", "-e", "fox", "x"],
            "multi-literal",
        ),
        ("regex_class", &["code=[0-9]{3}", "x"], "short-bitap"),
        ("regex_email", &["\\w+@\\w+\\.com", "x"], "regex-automata"),
        (
            "regex_alternation",
            &["ERR[A-Z]+|reset by", "x"],
            "regex-automata",
        ),
        (
            "ignore_case_alternation",
            &["-i", "timeout|refused|reset", "x"],
            folded,
        ),
    ];
    let mut group = criterion.benchmark_group("engine_scan_1mib");
    group.throughput(Throughput::Bytes(haystack.len() as u64));
    for (name, args, kind) in cases {
        let fixture = SearchFixture::new(args);
        let compiled = fixture.engine();
        assert_eq!(compiled.engine().kind_name(), kind, "{name}");
        let mut scratch = SearchScratch::new(compiled);
        assert!(
            count_with(compiled, &haystack, &mut scratch) > 0,
            "{name} finds matches"
        );
        group.bench_function(name, |bencher| {
            bencher.iter(|| black_box(count_with(compiled, black_box(&haystack), &mut scratch)));
        });
    }
    group.finish();
}

criterion_group!(benches, engines);
criterion_main!(benches);
