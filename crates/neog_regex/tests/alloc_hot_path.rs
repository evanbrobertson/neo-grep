//! The custom engines allocate nothing while they search, not even while the DFA discovers
//! its states for the first time. Every list and table is reserved when the scratch is built.
//!
//! This is a standalone binary (`harness = false`) so its counting allocator sees only this
//! process. It prints one line per check and exits 1 when any check allocates.

use std::alloc::System;
use std::process::ExitCode;

use neog_common::{CaseMode, SearchConfig};
use neog_regex::{
    CompiledEngine, EngineOps, ForcedEngine, SearchEngine, SearchScratch, compile_engine,
    compile_forced,
};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn haystack() -> Vec<u8> {
    let mut hay = Vec::new();
    for round in 0..400_usize {
        hay.extend_from_slice(b"let value = parse_line(input); // TODO tidy\n");
        hay.extend_from_slice(format!("ERR{} at 0x{:08x} FIXME\n", round % 1000, round).as_bytes());
        hay.extend_from_slice("caf\u{e9} \u{212A}12 aaab foo\n".as_bytes());
        hay.extend(std::iter::repeat_n(b'z', 300));
        hay.push(b'\n');
    }
    hay
}

fn build(pattern: &str, ignore_case: bool, kind: ForcedEngine) -> CompiledEngine {
    let cfg = SearchConfig {
        patterns: vec![pattern.to_owned()],
        case_mode: if ignore_case {
            CaseMode::Insensitive
        } else {
            CaseMode::Sensitive
        },
        ..SearchConfig::default()
    };
    match compile_forced(&cfg, kind) {
        Ok(Some(compiled)) => compiled,
        _ => panic!("{pattern} should build for {kind:?}"),
    }
}

fn selected(pattern: &str, ignore_case: bool) -> CompiledEngine {
    let cfg = SearchConfig {
        patterns: vec![pattern.to_owned()],
        case_mode: if ignore_case {
            CaseMode::Insensitive
        } else {
            CaseMode::Sensitive
        },
        ..SearchConfig::default()
    };
    match compile_engine(&cfg) {
        Ok(compiled) => compiled,
        Err(error) => panic!("{pattern} should compile: {error}"),
    }
}

fn count<E: EngineOps>(engine: &E, scratch: &mut SearchScratch, hay: &[u8]) -> u64 {
    engine.begin_window(hay, scratch);
    let (mut at, mut found) = (0, 0);
    while let Some(range) = engine.find_next_match(hay, at, scratch) {
        found += 1;
        at = if range.is_empty() {
            range.end + 1
        } else {
            range.end
        };
        if at > hay.len() {
            break;
        }
    }
    found
}

fn count_with(compiled: &CompiledEngine, scratch: &mut SearchScratch, hay: &[u8]) -> u64 {
    match compiled.engine() {
        SearchEngine::ShortBitap(e) => count(&**e, scratch, hay),
        SearchEngine::CustomFlatDfa(e) => count(&**e, scratch, hay),
        SearchEngine::CustomBoundedNfa(e) => count(&**e, scratch, hay),
        SearchEngine::MultiLiteral(e) => count(&**e, scratch, hay),
        other => panic!("unexpected engine {}", other.kind_name()),
    }
}

/// Allocator calls made by two cold passes over `hay`, and the matches found.
fn measure(compiled: &CompiledEngine, hay: &[u8]) -> (usize, u64) {
    let mut scratch = SearchScratch::new(compiled);
    let region = Region::new(GLOBAL);
    let first = count_with(compiled, &mut scratch, hay);
    let second = count_with(compiled, &mut scratch, hay);
    let change = region.change();
    assert_eq!(first, second, "a second pass finds the same matches");
    (
        change.allocations + change.reallocations + change.deallocations,
        first,
    )
}

/// The counter must see an allocation, or a pass above would prove nothing.
fn counter_sees_allocations() -> bool {
    let region = Region::new(GLOBAL);
    let probe = std::hint::black_box(vec![1_u8; 64]);
    let change = region.change();
    drop(probe);
    change.allocations >= 1
}

/// Prints the verdict of one check and returns true when it passed.
fn report(name: &str, calls: usize, matches: u64) -> bool {
    let passed = calls == 0 && matches > 0;
    let verdict = if passed { "pass" } else { "FAIL" };
    println!("alloc_hot_path: {verdict} {name} ({calls} allocator calls, {matches} matches)");
    passed
}

fn main() -> ExitCode {
    if !counter_sees_allocations() {
        println!("alloc_hot_path: FAIL the counting allocator saw nothing");
        return ExitCode::FAILURE;
    }
    let hay = haystack();
    let checks = [
        (
            "bitap ERR[0-9]{3}",
            "ERR[0-9]{3}",
            false,
            ForcedEngine::ShortBitap,
        ),
        (
            "bitap [a-z][0-9]{2}",
            "[a-z][0-9]{2}",
            false,
            ForcedEngine::ShortBitap,
        ),
        (
            "bitap -i k12 (gated)",
            "k[0-9]{2}",
            true,
            ForcedEngine::ShortBitap,
        ),
        ("dfa TODO|FIXME", "TODO|FIXME", false, ForcedEngine::FlatDfa),
        (
            "dfa [a-z]+_[a-z]+",
            "[a-z]+_[a-z]+",
            false,
            ForcedEngine::FlatDfa,
        ),
        ("dfa caf.*\\d", "caf.*[0-9]", false, ForcedEngine::FlatDfa),
        (
            "dfa ^let.*tidy$",
            "^let.*tidy$",
            false,
            ForcedEngine::FlatDfa,
        ),
        ("nfa a+b", "a+b", false, ForcedEngine::BoundedNfa),
        (
            "nfa \\bfoo\\b",
            "\\bfoo\\b",
            false,
            ForcedEngine::BoundedNfa,
        ),
    ];
    // The engine the selector picks for a set of words that ignores case: Teddy where the
    // machine has it, and the regex engine elsewhere, which this check does not cover.
    let teddy = selected("TODO|FIXME|XXX|caf", true);
    let mut failed = false;
    if matches!(teddy.engine(), SearchEngine::MultiLiteral(_)) {
        let (calls, matches) = measure(&teddy, &hay);
        failed |= !report("teddy -i set", calls, matches);
    }
    for (name, pattern, ignore_case, kind) in checks {
        let compiled = build(pattern, ignore_case, kind);
        let (calls, matches) = measure(&compiled, &hay);
        failed |= !report(name, calls, matches);
    }
    if failed {
        return ExitCode::FAILURE;
    }
    println!("alloc_hot_path: all checks allocate nothing");
    ExitCode::SUCCESS
}
