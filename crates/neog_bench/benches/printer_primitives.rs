//! The printer's inner loops: JSON escaping (SIMD clean scan against the scalar escape path)
//! and incremental line-number formatting.

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use neog_printer::{JsonEscaper, LineNumberFormatter};

const LINE_BYTES: usize = 100;

/// A clean ASCII line of `LINE_BYTES` bytes, newline included.
fn clean_line() -> Vec<u8> {
    let mut line = vec![b'x'; LINE_BYTES - 1];
    line.push(b'\n');
    line
}

/// The same length with a quote, a backslash, a tab, and a non-ASCII byte, so the SIMD scan
/// rejects it and the scalar escape path runs.
fn escaped_line() -> Vec<u8> {
    let mut line = clean_line();
    for (position, byte) in [(10, b'"'), (30, b'\\'), (50, b'\t'), (70, 0xC3)] {
        line[position] = byte;
    }
    line
}

fn json_escape(criterion: &mut Criterion) {
    let escaper = JsonEscaper::new();
    let mut group = criterion.benchmark_group("json_escape_line");
    group.throughput(Throughput::Bytes(LINE_BYTES as u64));
    for (name, line) in [
        ("simd_clean", clean_line()),
        ("scalar_escapes", escaped_line()),
    ] {
        let mut out = Vec::with_capacity(1024);
        escaper.write_line_data(&mut out, &line);
        assert!(out.len() >= LINE_BYTES - 2, "{name} wrote the whole line");
        group.bench_function(name, |bencher| {
            bencher.iter(|| {
                out.clear();
                escaper.write_line_data(&mut out, black_box(&line));
                black_box(out.len())
            });
        });
    }
    group.finish();
}

fn json_clean_scan(criterion: &mut Criterion) {
    let escaper = JsonEscaper::new();
    let mut group = criterion.benchmark_group("json_is_clean");
    for bytes in [64_usize, 1024, 16 * 1024] {
        let body = vec![b'a'; bytes];
        assert!(escaper.is_clean(&body));
        group.throughput(Throughput::Bytes(bytes as u64));
        group.bench_function(format!("{bytes}_bytes"), |bencher| {
            bencher.iter(|| black_box(escaper.is_clean(black_box(&body))));
        });
    }
    group.finish();
}

fn line_numbers(criterion: &mut Criterion) {
    const NUMBERS: u64 = 10_000;
    let mut group = criterion.benchmark_group("line_number_format");
    group.throughput(Throughput::Elements(NUMBERS));
    group.bench_function("incremental_from_1", |bencher| {
        let mut formatter = LineNumberFormatter::new();
        bencher.iter(|| {
            formatter.reset();
            let mut total = 0;
            for number in 1..=NUMBERS {
                total += formatter.format(black_box(number)).len();
            }
            black_box(total)
        });
    });
    group.bench_function("incremental_across_carries", |bencher| {
        let mut formatter = LineNumberFormatter::new();
        bencher.iter(|| {
            formatter.reset();
            let mut total = 0;
            for number in 999_990..999_990 + NUMBERS {
                total += formatter.format(black_box(number)).len();
            }
            black_box(total)
        });
    });
    group.bench_function("jumps_reload_through_itoa", |bencher| {
        let mut formatter = LineNumberFormatter::new();
        bencher.iter(|| {
            let mut total = 0;
            for step in 1..=NUMBERS {
                total += formatter.format(black_box(step * 7)).len();
            }
            black_box(total)
        });
    });
    group.finish();
}

criterion_group!(benches, json_escape, json_clean_scan, line_numbers);
criterion_main!(benches);
