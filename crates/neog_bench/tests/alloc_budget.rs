//! Allocation-budget gate: hot paths must allocate nothing once warmed up.
//!
//! This is a standalone binary (`harness = false`) so its counting allocator never reaches
//! another test, a bench, or the `neog` binary. It prints one line per check and exits 1 when
//! any check is over budget.

use std::alloc::System;
use std::hint::black_box;
use std::path::Path;
use std::process::ExitCode;

use neog_common::limits::{CONTEXT_BUFFER_CAPACITY, OUTPUT_BUFFER_CAPACITY, PATH_SCRATCH_CAPACITY};
use neog_common::{
    ByteOffset, CaptureSlots, InterpolateContext, IoArena, IoArenaConfig, MatchSpan, PathScratch,
    ReplacementTemplate,
};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const ITERATIONS: usize = 1_000;

struct Check {
    name: &'static str,
    max_allocations: usize,
    run: fn() -> usize,
}

/// Counts allocations, reallocations, and frees made while `work` runs.
fn count_allocator_calls(work: impl FnOnce()) -> usize {
    let region = Region::new(GLOBAL);
    work();
    let change = region.change();
    change.allocations + change.reallocations + change.deallocations
}

fn span(start: u32, end: u32) -> MatchSpan {
    MatchSpan::new(ByteOffset(start), ByteOffset(end))
}

fn arena_reset() -> usize {
    let config = IoArenaConfig {
        needs_context: true,
        needs_captures: true,
        needs_multiline: true,
    };
    let mut arena = IoArena::new(config);
    for _ in 0..2 {
        arena.output_buffer.extend_from_slice(b"warm up");
        arena.reset_for_next_file();
    }
    assert!(arena.output_buffer.capacity() >= OUTPUT_BUFFER_CAPACITY);
    assert!(arena.context_ring.capacity() >= CONTEXT_BUFFER_CAPACITY);
    count_allocator_calls(|| {
        for round in 0..ITERATIONS {
            arena
                .output_buffer
                .extend_from_slice(black_box(b"matched line\n"));
            arena.match_spans.push(span(0, 7));
            arena.context_ring.extend_from_slice(black_box(b"context"));
            arena.capture_slots.group_count = 1;
            arena.capture_slots.push_match_slots(&[Some(span(0, 1))]);
            arena.reset_for_next_file();
            black_box(round);
        }
    })
}

fn path_scratch() -> usize {
    let mut scratch = PathScratch::new();
    scratch.set_root(Path::new("some/root"));
    assert_eq!(scratch.as_bytes(), b"some/root");
    assert!(scratch.capacity_bytes() >= PATH_SCRATCH_CAPACITY);
    count_allocator_calls(|| {
        for _ in 0..ITERATIONS {
            let outer = scratch.push_component(black_box(b"directory"));
            let inner = scratch.push_component(black_box(b"file.rs"));
            black_box(scratch.as_path());
            scratch.pop_to(inner);
            scratch.pop_to(outer);
        }
    })
}

fn interpolate() -> usize {
    let template = ReplacementTemplate::parse(b"[$2] <$1> $0 $$");
    let line = b"key=value rest of the line\n";
    let mut captures = CaptureSlots::new(3);
    captures.push_match_slots(&[Some(span(0, 9)), Some(span(0, 3)), Some(span(4, 9))]);
    let context = InterpolateContext {
        line,
        match_span: span(0, 9),
        match_index: 0,
        captures: &captures,
    };
    let mut out = Vec::with_capacity(256);
    template.interpolate(&context, &mut out);
    assert_eq!(out, b"[value] <key> key=value $");
    assert!(template.uses_captures());
    count_allocator_calls(|| {
        for _ in 0..ITERATIONS {
            out.clear();
            template.interpolate(black_box(&context), &mut out);
            black_box(out.len());
        }
    })
}

/// A deliberate allocation, to prove the counter can see one.
fn counter_sanity() -> usize {
    count_allocator_calls(|| {
        black_box(Vec::<u8>::with_capacity(black_box(64)));
    })
}

fn main() -> ExitCode {
    let checks = [
        Check {
            name: "IoArena::reset_for_next_file",
            max_allocations: 0,
            run: arena_reset,
        },
        Check {
            name: "PathScratch push/pop",
            max_allocations: 0,
            run: path_scratch,
        },
        Check {
            name: "ReplacementTemplate::interpolate",
            max_allocations: 0,
            run: interpolate,
        },
    ];
    let mut failures = 0_u32;
    for check in &checks {
        let used = (check.run)();
        let verdict = if used <= check.max_allocations {
            "pass"
        } else {
            "FAIL"
        };
        println!(
            "alloc_budget: {verdict} {} ({used} allocator calls, max {})",
            check.name, check.max_allocations
        );
        failures += u32::from(used > check.max_allocations);
    }
    let sanity = counter_sanity();
    if sanity == 0 {
        println!("alloc_budget: FAIL the counting allocator did not see a known allocation");
        failures += 1;
    } else {
        println!("alloc_budget: pass counter sanity ({sanity} allocator calls seen)");
    }
    if failures == 0 {
        println!("alloc_budget: all checks within budget");
        ExitCode::SUCCESS
    } else {
        println!("alloc_budget: {failures} check(s) failed");
        ExitCode::FAILURE
    }
}
