# neo-grep (`neog`)

A safe-Rust (`#![deny(unsafe_code)]`), TigerStyle reimplementation of `ripgrep 16.0.0` engineered for **byte-identical output**, **zero hot-path allocations**, and **lower wall time and peak RSS**.

First drop from **Neon Systems** — *The future is Neon*.

## Highlights

- **100% `ripgrep 16.0.0` parity:** **1,108 / 1,108** differential blackbox oracle & seeded CLI fuzz tests pass byte-for-byte against `rg 16.0.0` (stdout, stderr, and exit codes).
- **Zero `unsafe`:** `#![deny(unsafe_code)]` enforced workspace-wide, zero `#[allow(...)]` suppressions in crates, strict 100-column TigerStyle CI gate.
- **2.64×–2.77× faster than `rg 16.0.0`:** Wins **41 / 41** benchmark cases on `cargo xtask bench` (up to **7.87×–9.40×** on dense `--json`, **5.93×** on `--count-matches`, **3.18×** on `--files`, **2.87×** on 500 MiB case-insensitive scans).
- **Flat single-file RSS:** Streams large files through bounded buffers (**7.8–8.2 MiB** RSS on 50–500 MiB files vs `rg`'s `mmap`-backed **56–506 MiB** RSS).
- **Compact binary:** **3.13 MiB** stripped Linux x86_64 (`neog-pgo`, with full WHATWG/CJK encoding tables and runtime SIMD dispatch) vs `rg 16.0.0`'s **4.07 MiB**.

## Benchmarks (`evans-desktop`, i5-10400F 6C/12T, Linux x86_64, piped stdout)

| Benchmark | `rg 16.0.0` | `bgrep 0.1.7` | `neog` | `neog-pgo` | Peak RSS (`rg / bgrep / pgo`) |
|---|---:|---:|---:|---:|---:|
| **41-case suite total** | 1,642.0 ms | 645.4 ms (2.54×) | 752.5 ms (2.18×) | **622.7 ms (2.64×)** | — |
| `tiny-tree` (50k files, 5 cases) | 170.4 ms | 119.6 ms (1.43×) | 119.6 ms (1.42×) | **112.5 ms (1.51×)** | 8.1 / 6.3 / **5.9 MiB** |
| `tiny-tree --files` | 14.82 ms | 7.05 ms (2.10×) | 4.67 ms (3.17×) | **4.66 ms (3.18×)** | 7.6 / 6.5 / **5.9 MiB** |
| `dense-match --json` (145 MB out) | 655.4 ms | 190.9 ms (3.43×) | 118.9 ms (5.51×) | **83.3 ms (7.87×)** | 56.0 / **5.6** / 7.8 MiB |
| `dense-match --count-matches` | 59.73 ms | 15.90 ms (3.76×) | 10.78 ms (5.54×) | **10.07 ms (5.93×)** | 55.9 / 8.6 / **7.0 MiB** |
| `huge-sparse -i` (500 MiB) | 86.60 ms | 33.00 ms (2.62×) | 30.35 ms (2.85×) | **30.22 ms (2.87×)** | 506.0 / **6.1** / 8.2 MiB |
| `crates-65k --files` (65k files) | 29.03 ms | 16.68 ms (1.74×) | 13.82 ms (2.10×) | **13.32 ms (2.18×)** | 13.6 / 8.1 / **7.1 MiB** |
| `rg 16.0.0` oracle parity | ref | 887 / 1,108 (80.1%) | **1,108 / 1,108 (100%)** | **1,108 / 1,108 (100%)** | — |

Full raw measurements are stored in [bench/results_evans_desktop.json](bench/results_evans_desktop.json).

## Build & Install

Requires Rust 1.88+ (Edition 2024).

```sh
# Release binary (target/release/neog)
cargo build --release -p neog

# Profile-guided optimized binary (target/release/neog-pgo, needs matching llvm-profdata)
cargo xtask build-pgo
```

## Reproducing the Benchmarks & Oracle

Every benchmark and correctness check is reproducible from this repository:

```sh
# 1. Full CI gate: rustfmt, TigerStyle lints, unit tests, alloc budget, and 1,108-case rg 16.0.0 oracle
cargo xtask ci

# 2. 41-case parity-checked benchmark suite against rg 16.0.0 (auto-generates corpora in target/bench-corpus/)
cargo xtask bench --bin target/release/neog --bin target/release/neog-pgo --runs 7

# 3. Head-to-head piped-stdout wall-time + kernel wait4 Peak RSS comparison vs rg (and bgrep if installed)
python3 bench/compare_rivals.py
```

See [bench/README.md](bench/README.md) for `compare_rivals.py` options (custom rival binaries, `--runs`, optional real-repo/compressed suites) and [docs/SPEC.txt](docs/SPEC.txt) for the full TigerStyle architecture spec.

## Workspace Layout

- `crates/neog_common`: shared limits, configs, and zero-dependency contracts
- `crates/neog_flags`, `neog_ignore`, `neog_walk`, `neog_regex`, `neog_search`, `neog_printer`: subsystem crates
- `crates/neog`: CLI binary
- `crates/neog_bench`: Criterion microbenchmarks and allocation-budget assertions
- `xtask`: CI, TigerStyle linter, 1,108-case `rg` oracle, PGO/BOLT builder, and benchmark harness
- `bench`: reproducible piped-stdout + kernel `ru_maxrss` comparison harness
- `site`: static website for Neon Systems — Drop 01 (`neo-grep`)
