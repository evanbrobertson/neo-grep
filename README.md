![NEON SYSTEMS // NEO-GREP: the future is neon, drop 01](docs/assets/readme-hero.jpg)

![Badges: powered by safe Rust, safe Rust by default, rg 16.0 oracle all pass, best viewed at 12 cores](docs/assets/readme-badges.jpg)

# neo-grep (`neog`)

A TigerStyle reimplementation of `ripgrep 16.0.0` written in safe Rust (`#![forbid(unsafe_code)]` on every crate) and engineered for **byte-identical output**, **zero hot-path allocations**, and **lower wall time**.

First drop from **Neon Systems** — *The future is Neon*.

## Highlights

- **100% `ripgrep 16.0.0` parity:** Every case of the differential blackbox oracle & seeded CLI fuzz suite passes byte-for-byte against `rg 16.0.0` (stdout, stderr, and exit codes).
- **No `unsafe` anywhere:** `#![forbid(unsafe_code)]` on every crate of the workspace, zero `#[allow(...)]` suppressions, strict 100-column TigerStyle CI gate.
- **3.54× faster than `rg 16.0.0` on the 41-case suite** (`neog-pgo`, piped stdout): wins **41 / 41** cases, up to **10.26×** on dense `--json`, **9.77×** on `--count-matches`, **3.72×** on `--files` over 50k files, **2.89×** on 500 MiB case-insensitive scans. The smallest win is 1.32× (`huge-sparse -l`). `bgrep 0.1.7` is faster than `neog-pgo` on 25 of the 41 cases (21 of 25 regex-stress cases) and on most `fn` searches over real Rust trees; the table keeps those rows.
- **Bounded single-file RSS:** **7.0 MiB** on a 500 MiB file (`rg`: 506 MiB). The 50 MiB dense log is searched in chunks on several threads, so it peaks at **11.8–15.6 MiB** (`rg`: 56 MiB).
- **Compact binary:** **3.70 MiB** stripped Linux x86_64 (`neog-pgo`; **3.86 MiB** without PGO, with full WHATWG/CJK encoding tables and runtime SIMD dispatch) vs `rg 16.0.0`'s **4.07 MiB** and `bgrep 0.1.7`'s **2.97 MiB**.

![Speed benchmarks: neog vs bgrep vs rg](docs/assets/readme-benchmarks.jpg)

## Benchmarks (`omarchy-desktop`, i5-10400F 6C/12T, Linux x86_64, piped stdout)

Measured on commit `bae7557`: 7 interleaved warm runs, median wall time, kernel `wait4` peak RSS. `rg 16.0.0` and `bgrep 0.1.7` are the references; speedups are against `rg`.

Peak RSS is the `wait4` `ru_maxrss` of the tool's own process; tools that decompress through child processes (`rg -z`, and `neog` for large `.zst` files) do not include those children's memory.

| Benchmark | `rg 16.0.0` | `bgrep 0.1.7` | `neog` | `neog-pgo` | Peak RSS (`rg / bgrep / pgo`) |
|---|---:|---:|---:|---:|---:|
| **41-case suite total** | 1,625.9 ms | 610.1 ms (2.66×) | 505.8 ms (3.21×) | **459.9 ms (3.54×)** | — |
| `tiny-tree` (50k files, 5 cases) | 135.5 ms | 83.6 ms (1.62×) | 75.1 ms (1.81×) | **70.8 ms (1.91×)** | 8.1 / 6.2 / **6.2** MiB |
| `tiny-tree --files` | 14.72 ms | 6.48 ms (2.27×) | 4.06 ms (3.63×) | **3.96 ms (3.72×)** | 7.8 / 6.5 / **6.1** MiB |
| `dense-match --json` (145 MB out) | 655.0 ms | 191.9 ms (3.41×) | 78.27 ms (8.37×) | **63.81 ms (10.26×)** | 56.1 / **5.6** / 15.5 MiB |
| `dense-match --count-matches` | 60.01 ms | 15.82 ms (3.79×) | 6.28 ms (9.56×) | **6.14 ms (9.77×)** | 56.1 / **8.6** / 12.0 MiB |
| `huge-sparse -i` (500 MiB) | 86.41 ms | 31.95 ms (2.70×) | 29.67 ms (2.91×) | 29.86 ms (2.89×) | 506.1 / **6.3** / 7.0 MiB |
| `crates-65k --files` (78k files) | 29.49 ms | 17.43 ms (1.69×) | 13.09 ms (2.25×) | **13.05 ms (2.26×)** | 14.0 / 8.5 / **7.1** MiB |
| `crates-65k --sort path` (parallel) | 673.1 ms | 223.8 ms (3.01×) | 216.0 ms (3.12×) | 217.0 ms (3.10×) | **21.9** / 31.8 / 29.6 MiB |
| `crates-65k 'fn '` (128 MB out) | 133.1 ms | 105.6 ms (1.26×) | 109.3 ms (1.22×) | 105.7 ms (1.26×) | 44.3 / **29.7** / 29.9 MiB |
| `-z` over 40 `.gz` files in 10 dirs | 10.98 ms | 8.87 ms (1.24×) | 6.62 ms (1.66×) | **6.30 ms (1.74×)** | **7.5** / 10.5 / 10.0 MiB |
| `rg 16.0.0` oracle parity | ref | 1,007 / 1,373 (73.3%) | **1,373 / 1,373 (100%)** | **1,373 / 1,373 (100%)** | — |

The same code on `cargo xtask bench` (the built-in 41-case suite, 7 runs) puts the case totals at 1,581 ms for `rg`, 471 ms for `neog` (3.35×) and 425 ms for `neog-pgo` (3.72×), and every case is faster than `rg` on both.

`crates-65k` is a fixed copy of the benchmark machine's `~/.cargo/registry/src` (78,310 files, 1.22 GiB, 1,500 crates), taken once so that every tool searches the same tree.

Full raw measurements (66 cases, four tools, with min/max) are stored in [bench/results_evans_desktop.json](bench/results_evans_desktop.json).

## Build & Install

Requires Rust 1.88+ (Edition 2024).

```sh
# Release binary (target/release/neog)
cargo build --release -p neog

# Profile-guided optimized binary (target/release/neog-pgo, needs matching llvm-profdata)
cargo xtask build-pgo

# The same for another target that runs on this machine, e.g. musl on x86_64 Linux
# (target/x86_64-unknown-linux-musl/release/neog-pgo)
cargo xtask build-pgo --target x86_64-unknown-linux-musl
```

The release archives (`x86_64-unknown-linux-gnu`, `x86_64-unknown-linux-musl`, `aarch64-apple-darwin`) hold the profile-guided binary, built in CI with `cargo xtask build-pgo --no-bolt --target <triple>`. Run the **Release** workflow by hand with `dry_run` set to build and smoke-test all three targets and keep the archives as workflow artifacts, without a release.

## Reproducing the Benchmarks & Oracle

Every benchmark and correctness check is reproducible from this repository:

```sh
# 1. Full CI gate: rustfmt, TigerStyle lints, unit tests, alloc budget, and the rg 16.0.0 oracle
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
- `xtask`: CI, TigerStyle linter, `rg` oracle, PGO/BOLT builder, and benchmark harness
- `bench`: reproducible piped-stdout + kernel `ru_maxrss` comparison harness
- `site`: static website for Neon Systems — Drop 01.1 (`neo-grep`)
