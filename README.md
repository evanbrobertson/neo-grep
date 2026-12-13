![NEON SYSTEMS // NEO-GREP: the future is neon, drop 01](docs/assets/readme-hero.jpg)

![Badges: powered by safe Rust, safe Rust by default, rg 16.0 oracle all pass, best viewed at 12 cores](docs/assets/readme-badges.jpg)

# neo-grep (`neog`)

A TigerStyle reimplementation of `ripgrep 16.0.0` written in Rust that is safe by default (`unsafe` is confined to 4 SIMD blocks in one crate, `neog_sys`; every other crate keeps `#![forbid(unsafe_code)]`) and engineered for **byte-identical output**, **zero hot-path allocations**, and **lower wall time**.

First drop from **Neon Systems** — *The future is Neon*.

## Highlights

- **100% `ripgrep 16.0.0` parity:** Every case of the differential blackbox oracle & seeded CLI fuzz suite passes byte-for-byte against `rg 16.0.0` (stdout, stderr, and exit codes).
- **`unsafe` in one crate:** `neog_sys` holds 4 `unsafe` blocks, all SIMD (two unaligned vector loads and two calls into CPU-feature kernels), each one operation behind a run-time assertion and a `// SAFETY:` comment. Every other crate keeps `#![forbid(unsafe_code)]`, and `cargo xtask tigerstyle` enforces that boundary in CI, along with zero `#[allow(...)]` suppressions and a strict 100-column limit. C code is linked for two things: `mimalloc` (the allocator) and `libzstd`'s decoder (`.zst` files up to 2 MiB in process). Third-party Rust dependencies are outside this rule.
- **3.99× faster than `rg 16.0.0` on the 41-case suite** (`neog-pgo`, piped stdout): wins **41 / 41** cases, up to **12.55×** on `--count-matches` and **10.76×** on dense `--json`, **3.39×** on `--files` over 50k files, **3.33×** on 500 MiB case-insensitive scans. The smallest win is 1.27× (`huge-sparse -l`). `bgrep 0.1.7` is faster than `neog-pgo` on 4 of the 41 cases (all in regex-stress, by 3–12%, under 1 ms each) and on four short searches of `rust-3.9k` (`fn `, `-l`, `-c` and 3-way alternation, by 1–6%); the dataset keeps those rows.
- **Bounded single-file RSS:** **7.6 MiB** on a 500 MiB file (`rg`: 506 MiB). The 50 MiB dense log is searched in chunks on several threads, so it peaks at **7.7–15.6 MiB** (`rg`: 56 MiB).
- **Compact binary:** **3.81 MiB** stripped Linux x86_64 (`neog-pgo`, the binary the release archives ship; **3.93 MiB** without PGO, with full WHATWG/CJK encoding tables and runtime SIMD dispatch) vs `rg 16.0.0`'s **4.07 MiB** and `bgrep 0.1.7`'s **2.97 MiB**.

![Speed benchmarks: neog vs bgrep vs rg](docs/assets/readme-benchmarks.jpg)

## Benchmarks (`omarchy-desktop`, i5-10400F 6C/12T, Linux x86_64, piped stdout)

Measured on commit `8dd5d11`: 7 interleaved warm runs, median wall time, kernel `wait4` peak RSS. `rg 16.0.0` and `bgrep 0.1.7` are the references; speedups are against `rg`.

Peak RSS is the `wait4` `ru_maxrss` of the tool's own process; tools that decompress through child processes (`rg -z`, and `neog` for `.zst` files over 2 MiB) do not include those children's memory.

| Benchmark | `rg 16.0.0` | `bgrep 0.1.7` | `neog` | `neog-pgo` | Peak RSS (`rg / bgrep / pgo`) |
|---|---:|---:|---:|---:|---:|
| **41-case suite total** | 1,631.3 ms | 615.2 ms (2.65×) | 443.8 ms (3.68×) | **408.4 ms (3.99×)** | — |
| `tiny-tree` (50k files, 5 cases) | 137.0 ms | 86.0 ms (1.59×) | 76.9 ms (1.78×) | **72.2 ms (1.90×)** | 8.4 / **6.3** / 6.3 MiB |
| `tiny-tree --files` | 13.91 ms | 6.49 ms (2.14×) | 4.07 ms (3.42×) | 4.10 ms (3.39×) | 9.2 / 6.4 / **6.2** MiB |
| `dense-match --json` (145 MB out) | 660.4 ms | 192.0 ms (3.44×) | 75.58 ms (8.74×) | **61.39 ms (10.76×)** | 56.0 / **5.7** / 11.5 MiB |
| `dense-match --count-matches` | 59.82 ms | 15.80 ms (3.79×) | 4.80 ms (12.47×) | **4.77 ms (12.55×)** | 56.0 / 8.6 / **7.7** MiB |
| `huge-sparse -i` (500 MiB) | 93.53 ms | 33.56 ms (2.79×) | 27.90 ms (3.35×) | 28.11 ms (3.33×) | 506.1 / **6.3** / 7.8 MiB |
| `crates-65k --files` (78k files) | 29.99 ms | 17.62 ms (1.70×) | 13.21 ms (2.27×) | **13.11 ms (2.29×)** | 15.0 / 8.6 / **7.3** MiB |
| `crates-65k --sort path` (parallel) | 670.6 ms | 233.7 ms (2.87×) | 216.8 ms (3.09×) | 218.2 ms (3.07×) | **22.0** / 31.8 / 30.0 MiB |
| `crates-65k 'fn '` (128 MB out) | 135.6 ms | 108.0 ms (1.26×) | 107.5 ms (1.26×) | **104.2 ms (1.30×)** | 42.6 / **29.8** / 29.9 MiB |
| `-z` over 40 `.gz` files in 10 dirs | 11.14 ms | 8.99 ms (1.24×) | 6.34 ms (1.76×) | 6.39 ms (1.74×) | **7.7** / 10.5 / 10.2 MiB |
| `rg 16.0.0` oracle parity | ref | 1,005 / 1,379 (72.9%) | **1,379 / 1,379 (100%)** | **1,379 / 1,379 (100%)** | — |

The same code on `cargo xtask bench` (the built-in 41-case suite, 7 runs) puts the case totals at 1,606 ms for `rg`, 413 ms for `neog` (3.89×) and 374 ms for `neog-pgo` (4.30×), and every case is faster than `rg` on both.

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
