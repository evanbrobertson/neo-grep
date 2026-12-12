//! Placeholder Criterion bench. The corpus presets land in Milestone 3.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use neog_common::{IoArena, IoArenaConfig};

fn arena_reset(criterion: &mut Criterion) {
    let mut arena = IoArena::new(IoArenaConfig::default());
    criterion.bench_function("io_arena_reset", |bencher| {
        bencher.iter(|| {
            arena.output_buffer.extend_from_slice(black_box(b"line\n"));
            arena.reset_for_next_file();
        });
    });
}

criterion_group!(benches, arena_reset);
criterion_main!(benches);
