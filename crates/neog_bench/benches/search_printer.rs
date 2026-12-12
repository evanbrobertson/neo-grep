//! Fused search and print on in-memory haystacks: Standard `-n` and `--json`, dense and sparse.
//!
//! Throughput is input bytes per second, so the figures compare with `rg`'s GiB/s numbers.

use std::hint::black_box;

use criterion::measurement::WallTime;
use criterion::{BenchmarkGroup, Criterion, Throughput, criterion_group, criterion_main};
use neog_bench::{MIB, SearchFixture, dense_haystack, sparse_haystack};

/// Registers one search of `haystack` under `args` in `group`.
fn bench_search(
    group: &mut BenchmarkGroup<'_, WallTime>,
    name: &str,
    args: &[&str],
    haystack: &[u8],
) {
    let fixture = SearchFixture::new(args);
    let runner = fixture.runner();
    let mut worker = fixture.worker(16 * MIB);
    let warm = worker.search(&runner, haystack);
    assert!(warm.matches > 0, "{name} must find matches");
    group.throughput(Throughput::Bytes(haystack.len() as u64));
    group.bench_function(name, |bencher| {
        bencher.iter(|| black_box(worker.search(&runner, black_box(haystack))));
    });
}

fn dense(criterion: &mut Criterion) {
    let haystack = dense_haystack();
    let mut group = criterion.benchmark_group("search_dense_10k_matches");
    bench_search(
        &mut group,
        "standard_n",
        &["-n", "needle", "input.txt"],
        &haystack,
    );
    bench_search(&mut group, "standard", &["needle", "input.txt"], &haystack);
    bench_search(
        &mut group,
        "json",
        &["--json", "needle", "input.txt"],
        &haystack,
    );
    bench_search(
        &mut group,
        "count",
        &["-c", "needle", "input.txt"],
        &haystack,
    );
    bench_search(
        &mut group,
        "only_matching",
        &["-o", "needle", "input.txt"],
        &haystack,
    );
    group.finish();
}

fn sparse(criterion: &mut Criterion) {
    let haystack = sparse_haystack();
    let mut group = criterion.benchmark_group("search_sparse_1_in_4096");
    bench_search(
        &mut group,
        "standard_n",
        &["-n", "needle", "input.txt"],
        &haystack,
    );
    bench_search(
        &mut group,
        "json",
        &["--json", "needle", "input.txt"],
        &haystack,
    );
    bench_search(
        &mut group,
        "ignore_case",
        &["-in", "needle", "input.txt"],
        &haystack,
    );
    bench_search(
        &mut group,
        "regex",
        &["-n", "nee+dle", "input.txt"],
        &haystack,
    );
    group.finish();
}

criterion_group!(benches, dense, sparse);
criterion_main!(benches);
