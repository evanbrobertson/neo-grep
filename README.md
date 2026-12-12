![NEON SYSTEMS // NEO-GREP: the future is neon, drop 01](docs/assets/readme-hero.jpg)

![Badges: powered by safe Rust, safe Rust by default, 1108/1108 oracle OK, best viewed at 12 cores](docs/assets/readme-badges.jpg)

# neo-grep (`neog`)

A TigerStyle reimplementation of `ripgrep 16.0.0` written in safe Rust by default (`#![deny(unsafe_code)]`; one opt-in feature adds audited `unsafe`) and engineered for **byte-identical output**, **zero hot-path allocations**, and **lower wall time**.

First drop from **Neon Systems** — *The future is Neon*.

## Highlights

- **100% `ripgrep 16.0.0` parity:** **1,108 / 1,108** differential blackbox oracle & seeded CLI fuzz tests pass byte-for-byte against `rg 16.0.0` (stdout, stderr, and exit codes).
- **No `unsafe` in the default build:** `#![deny(unsafe_code)]` on every crate that `cargo build --release -p neog` links, zero `#[allow(...)]` suppressions there, strict 100-column TigerStyle CI gate. The opt-in `io-uring` feature adds `crates/neog_uring`: **5 `unsafe` blocks**, all in `src/ring.rs` behind a single `#![allow(unsafe_code)]`, each with a `SAFETY` comment (see [the `io-uring` feature](#the-io-uring-feature-opt-in)).
- **3.18× faster than `rg 16.0.0` on the 41-case suite** (`neog-pgo`, piped stdout): wins **41 / 41** cases, up to **10.16×** on dense `--json`, **7.33×** on `--count-matches`, **3.38×** on `--files` over 50k files, **2.85×** on 500 MiB case-insensitive scans. The smallest win is 1.16× (`regex-stress alt-levels`). `bgrep 0.1.7` is faster than `neog-pgo` on 28 of the 41 cases (22 of 25 regex-stress cases) and on most `fn` searches over real Rust trees; the table keeps those rows.
- **Bounded single-file RSS:** **6.8 MiB** on a 500 MiB file (`rg`: 506 MiB). The 50 MiB dense log is searched in chunks on several threads, so it peaks at **11.7–15.5 MiB** (`rg`: 56 MiB).
- **Compact binary:** **3.75 MiB** stripped Linux x86_64 (`neog-pgo`; **4.05 MiB** without PGO, with full WHATWG/CJK encoding tables and runtime SIMD dispatch) vs `rg 16.0.0`'s **4.07 MiB** and `bgrep 0.1.7`'s **2.97 MiB**.

![Speed benchmarks: neog vs bgrep vs rg](docs/assets/readme-benchmarks.jpg)

## Benchmarks (`omarchy-desktop`, i5-10400F 6C/12T, Linux x86_64, piped stdout)

Measured on commit `2a449ea`: 7 interleaved warm runs, median wall time, kernel `wait4` peak RSS. `rg 16.0.0` and `bgrep 0.1.7` are the references; speedups are against `rg`.

| Benchmark | `rg 16.0.0` | `bgrep 0.1.7` | `neog` | `neog-pgo` | Peak RSS (`rg / bgrep / pgo`) |
|---|---:|---:|---:|---:|---:|
| **41-case suite total** | 1,705.4 ms | 666.8 ms (2.56×) | 588.6 ms (2.90×) | **536.2 ms (3.18×)** | — |
| `tiny-tree` (50k files, 5 cases) | 180.0 ms | 123.5 ms (1.46×) | 116.6 ms (1.54×) | **108.1 ms (1.66×)** | 8.2 / 6.2 / **5.9 MiB** |
| `tiny-tree --files` | 15.54 ms | 7.24 ms (2.15×) | 4.79 ms (3.24×) | **4.59 ms (3.38×)** | 8.1 / 6.4 / **6.1 MiB** |
| `dense-match --json` (145 MB out) | 685.5 ms | 197.1 ms (3.48×) | 82.70 ms (8.29×) | **67.46 ms (10.16×)** | 56.1 / **5.5** / 15.3 MiB |
| `dense-match --count-matches` | 62.75 ms | 17.26 ms (3.63×) | 8.68 ms (7.23×) | **8.56 ms (7.33×)** | 56.0 / **8.7** / 11.8 MiB |
| `huge-sparse -i` (500 MiB) | 87.29 ms | 32.57 ms (2.68×) | 30.98 ms (2.82×) | **30.64 ms (2.85×)** | 506.0 / **6.2** / 6.9 MiB |
| `crates-65k --files` (66k files) | 29.22 ms | 17.36 ms (1.68×) | 14.05 ms (2.08×) | **13.87 ms (2.11×)** | 13.8 / 7.7 / **7.1 MiB** |
| `crates-65k --sort path` (parallel) | 728.5 ms | 221.1 ms (3.30×) | 222.4 ms (3.28×) | 224.2 ms (3.25×) | **21.9** / 31.9 / 38.5 MiB |
| `crates-65k 'fn '` (128 MB out) | 138.9 ms | 109.8 ms (1.27×) | 128.0 ms (1.09×) | 126.0 ms (1.10×) | 44.2 / **29.4** / 41.6 MiB |
| `-z` over 40 `.gz` files in 10 dirs | 12.03 ms | 9.13 ms (1.32×) | 6.43 ms (1.87×) | **6.59 ms (1.83×)** | **7.7** / 10.4 / 9.8 MiB |
| `rg 16.0.0` oracle parity | ref | 887 / 1,108 (80.1%) | **1,108 / 1,108 (100%)** | **1,108 / 1,108 (100%)** | — |

The same run on `cargo xtask bench` (the built-in 41-case suite, 7 runs) puts the case totals at 1,686 ms for `rg`, 544 ms for `neog` (3.10×), 487 ms for `neog-pgo` (3.47×) and 509 ms for the `io-uring` build (3.32×), and every case is faster than `rg` on all three.

`crates-65k` is the live `~/.cargo/registry/src` of the benchmark machine (66,184 files, 1.09 GiB), so it changes over time; within one run all tools see the same tree.

Full raw measurements (66 cases, five tools, with min/max) are stored in [bench/results_evans_desktop.json](bench/results_evans_desktop.json).

## Build & Install

Requires Rust 1.88+ (Edition 2024).

```sh
# Release binary (target/release/neog)
cargo build --release -p neog

# Profile-guided optimized binary (target/release/neog-pgo, needs matching llvm-profdata)
cargo xtask build-pgo
```

## The `io-uring` feature (opt-in)

```sh
# Linux only. Off by default; this build is not covered by `xtask build-pgo`.
cargo build --release -p neog --features io-uring
```

With the feature on, each walker thread reads the small files of a directory in batches through `io_uring` (open, read and close in one submission) instead of one `openat`/`read`/`close` per file. Everything else (large files, `--sort`, `-z`, `--pre`, explicit paths, `-j1`) takes the ordinary path, so output and error text are unchanged. If the kernel refuses `io_uring`, the build falls back to the ordinary path.

- **Safety:** the default build contains no `unsafe`. The feature builds `crates/neog_uring`, the only crate in the workspace with `unsafe`: 5 `unsafe` blocks in `src/ring.rs`, each with a `SAFETY` comment, behind one `#![allow(unsafe_code)]`. It also pulls in the third-party `io-uring` and `libc` crates. `cargo xtask tigerstyle` allows `unsafe` in that one file and nowhere else.
- **Where it helps:** many small files. On `tiny-tree` (50,000 files of a few KiB) the four search cases run **24–33% faster** than the default `neog` (17.9–24.8 ms against 24.6–37.0 ms).
- **Where it does not:** trees with larger files or few files per directory. A directory needs at least 8 regular files that fit one buffer to use the ring. On the Rust source trees it is slower, and it adds 3–7 MiB of peak RSS everywhere it is used:

  | Case (`neog` vs `neog` + `io-uring`) | Wall time and peak RSS, default | Wall time and peak RSS, `io-uring` | Change |
  |---|---:|---:|---:|
  | `tiny-tree` literal | 25.27 ms / 6.3 MiB | 17.89 ms / 12.2 MiB | -29% |
  | `tiny-tree -uuu` literal | 36.98 ms / 5.3 MiB | 24.77 ms / 12.1 MiB | -33% |
  | `crates-65k 'fn '` | 128.02 ms / 42.1 MiB | 144.20 ms / 45.3 MiB | +13% |
  | `crates-65k -l fn` | 89.98 ms / 36.6 MiB | 110.42 ms / 40.4 MiB | +23% |
  | `rust-3.9k 'fn '` (3,887 files) | 11.73 ms / 8.9 MiB | 14.44 ms / 15.2 MiB | +23% |
  | `rust-3.9k -l fn` | 7.06 ms / 8.2 MiB | 10.21 ms / 14.6 MiB | +45% |

- **Memory limits:** the kernel charges the registered ring buffers to `RLIMIT_MEMLOCK` (8 MiB by default). `neog` sizes the per-slot buffer from that limit and the worker count: at most 64 KiB, and 32 KiB with 12 workers on the default limit. Files larger than the buffer are read a second time through the ordinary path. A higher `ulimit -l` allows bigger slots.

The `io-uring` build is not PGO-trained (`cargo xtask build-pgo` always builds the default feature set), so the comparison above is against the non-PGO `neog`.

## Reproducing the Benchmarks & Oracle

Every benchmark and correctness check is reproducible from this repository:

```sh
# 1. Full CI gate: rustfmt, TigerStyle lints, unit tests, alloc budget, and 1,108-case rg 16.0.0 oracle
cargo xtask ci

# 2. 41-case parity-checked benchmark suite against rg 16.0.0 (auto-generates corpora in target/bench-corpus/)
cargo xtask bench --bin target/release/neog --bin target/release/neog-pgo --runs 7

# 3. Head-to-head piped-stdout wall-time + kernel wait4 Peak RSS comparison vs rg (and bgrep if installed).
#    Picks up target/release/neog-uring when an io-uring build is copied there.
python3 bench/compare_rivals.py
```

See [bench/README.md](bench/README.md) for `compare_rivals.py` options (custom rival binaries, `--runs`, optional real-repo/compressed suites) and [docs/SPEC.txt](docs/SPEC.txt) for the full TigerStyle architecture spec.

## Workspace Layout

- `crates/neog_common`: shared limits, configs, and zero-dependency contracts
- `crates/neog_flags`, `neog_ignore`, `neog_walk`, `neog_regex`, `neog_search`, `neog_printer`: subsystem crates
- `crates/neog_uring`: the opt-in `io-uring` batch reader; the only crate with `unsafe` code, built only with `--features io-uring`
- `crates/neog`: CLI binary
- `crates/neog_bench`: Criterion microbenchmarks and allocation-budget assertions
- `xtask`: CI, TigerStyle linter, 1,108-case `rg` oracle, PGO/BOLT builder, and benchmark harness
- `bench`: reproducible piped-stdout + kernel `ru_maxrss` comparison harness
- `site`: static website for Neon Systems — Drop 01.1 (`neo-grep`)
