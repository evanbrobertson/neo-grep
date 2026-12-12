![NEON SYSTEMS // NEO-GREP: the future is neon, drop 01](docs/assets/readme-hero.jpg)

![Badges: powered by safe Rust, safe Rust by default, 1108/1108 oracle OK, best viewed at 12 cores](docs/assets/readme-badges.jpg)

# neo-grep (`neog`)

A TigerStyle reimplementation of `ripgrep 16.0.0` written in safe Rust (`#![forbid(unsafe_code)]` on every crate) and engineered for **byte-identical output**, **zero hot-path allocations**, and **lower wall time**.

First drop from **Neon Systems** — *The future is Neon*.

## Highlights

- **100% `ripgrep 16.0.0` parity:** **1,108 / 1,108** differential blackbox oracle & seeded CLI fuzz tests pass byte-for-byte against `rg 16.0.0` (stdout, stderr, and exit codes).
- **No `unsafe` anywhere:** `#![forbid(unsafe_code)]` on every crate of the workspace, zero `#[allow(...)]` suppressions, strict 100-column TigerStyle CI gate.
- **3.38× faster than `rg 16.0.0` on the 41-case suite** (`neog-pgo`, piped stdout): wins **41 / 41** cases, up to **10.23×** on dense `--json`, **9.59×** on `--count-matches`, **3.50×** on `--files` over 50k files, **2.87×** on 500 MiB case-insensitive scans. The smallest win is 1.26× (`regex-stress alt-levels`). `bgrep 0.1.7` is faster than `neog-pgo` on 28 of the 41 cases (23 of 25 regex-stress cases) and on most `fn` searches over real Rust trees; the table keeps those rows.
- **Bounded single-file RSS:** **7.0 MiB** on a 500 MiB file (`rg`: 506 MiB). The 50 MiB dense log is searched in chunks on several threads, so it peaks at **11.7–15.6 MiB** (`rg`: 56 MiB).
- **Compact binary:** **3.48 MiB** stripped Linux x86_64 (`neog-pgo`; **3.64 MiB** without PGO, with full WHATWG/CJK encoding tables and runtime SIMD dispatch) vs `rg 16.0.0`'s **4.07 MiB** and `bgrep 0.1.7`'s **2.97 MiB**.

![Speed benchmarks: neog vs bgrep vs rg](docs/assets/readme-benchmarks.jpg)

## Benchmarks (`omarchy-desktop`, i5-10400F 6C/12T, Linux x86_64, piped stdout)

Measured on commit `a03a8a0`, with no security agent or syscall hook (see [bench/README.md](bench/README.md#syscall-cost-check)): 7 interleaved warm runs, median wall time, kernel `wait4` peak RSS. `rg 16.0.0` and `bgrep 0.1.7` are the references; speedups are against `rg`.

Peak RSS is the `wait4` `ru_maxrss` of the tool's own process; tools that decompress through child processes (`rg -z`, and `neog` for large `.zst` files) do not include those children's memory.

| Benchmark | `rg 16.0.0` | `bgrep 0.1.7` | `neog` | `neog-pgo` | Peak RSS (`rg / bgrep / pgo`) |
|---|---:|---:|---:|---:|---:|
| **41-case suite total** | 1,628.8 ms | 609.4 ms (2.67×) | 530.4 ms (3.07×) | **481.6 ms (3.38×)** | — |
| `tiny-tree` (50k files, 5 cases) | 136.3 ms | 83.4 ms (1.63×) | 79.0 ms (1.72×) | **73.8 ms (1.85×)** | 8.2 / 6.2 / **5.9** MiB |
| `tiny-tree --files` | 14.23 ms | 6.54 ms (2.17×) | 4.11 ms (3.47×) | **4.07 ms (3.50×)** | 8.2 / 6.4 / **6.1** MiB |
| `dense-match --json` (145 MB out) | 653.3 ms | 190.7 ms (3.43×) | 80.94 ms (8.07×) | **63.84 ms (10.23×)** | 56.1 / **5.6** / 15.2 MiB |
| `dense-match --count-matches` | 60.68 ms | 16.04 ms (3.78×) | 6.37 ms (9.53×) | **6.33 ms (9.59×)** | 56.0 / **8.5** / 11.8 MiB |
| `huge-sparse -i` (500 MiB) | 86.27 ms | 32.75 ms (2.63×) | 29.73 ms (2.90×) | 30.05 ms (2.87×) | 506.0 / **6.1** / 6.9 MiB |
| `crates-65k --files` (78k files) | 39.33 ms | 22.27 ms (1.77×) | 15.17 ms (2.59×) | **14.96 ms (2.63×)** | 15.5 / 9.0 / **7.9** MiB |
| `crates-65k --sort path` (parallel) | 731.0 ms | 266.2 ms (2.75×) | 233.3 ms (3.13×) | 241.6 ms (3.03×) | **22.0** / 32.4 / 38.6 MiB |
| `crates-65k 'fn '` (128 MB out) | 146.0 ms | 109.8 ms (1.33×) | 129.0 ms (1.13×) | 124.7 ms (1.17×) | 43.8 / **30.4** / 46.0 MiB |
| `-z` over 40 `.gz` files in 10 dirs | 11.17 ms | 9.11 ms (1.23×) | 6.32 ms (1.77×) | 6.33 ms (1.77×) | **7.8** / 10.3 / 9.7 MiB |
| `rg 16.0.0` oracle parity | ref | 887 / 1,108 (80.1%) | **1,108 / 1,108 (100%)** | **1,108 / 1,108 (100%)** | — |

The same code on `cargo xtask bench` (the built-in 41-case suite, 7 runs) puts the case totals at 1,571 ms for `rg`, 492 ms for `neog` (3.19×) and 437 ms for `neog-pgo` (3.59×), and every case is faster than `rg` on both.

`crates-65k` is a fixed copy of the benchmark machine's `~/.cargo/registry/src` (78,310 files, 1.22 GiB, 1,500 crates), taken once so that every tool searches the same tree.

Full raw measurements (66 cases, four tools, with min/max) are stored in [bench/results_evans_desktop.json](bench/results_evans_desktop.json).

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

# 3. Head-to-head piped-stdout wall-time + kernel wait4 Peak RSS comparison vs rg (and bgrep if installed).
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
- `site`: static website for Neon Systems — Drop 01.1 (`neo-grep`)
