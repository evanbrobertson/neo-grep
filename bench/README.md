# Reproducible Benchmarks

This directory contains the self-contained harness used to measure `neog`, `bgrep`, and `ripgrep 16.0.0` with **piped stdout**, **interleaved warm runs**, **byte-level parity verification**, and **exact Linux kernel `wait4()` Peak RSS** (`ru_maxrss`).

## Why `measure.c`?

1. **No `/dev/null` short-circuiting:** stdout is drained through a 1 MiB Linux pipe in 256 KiB chunks.
2. **Accurate `ru_maxrss`:** Spawning directly from a ~1.5 MiB C helper avoids the Linux `fork()` `hiwater_rss` inheritance artifact that inflates child RSS measurements when spawning from Python (~10–12 MiB).

## Quick Start

```sh
# Build neog: the release build (fat LTO, one codegen unit, profile-guided), written to target/release/neog-pgo
cargo xtask build-pgo
# Another target that runs on this machine: target/<triple>/release/neog-pgo
cargo xtask build-pgo --target x86_64-unknown-linux-musl

# Run the built-in 41-case xtask benchmark suite against rg 16.0.0
cargo xtask bench --bin target/release/neog-pgo --runs 7

# Run the piped-stdout + kernel Peak RSS comparison (auto-compiles bench/measure.c)
python3 bench/compare_rivals.py --runs 7

# Include bgrep and an extra real-world directory tree
python3 bench/compare_rivals.py --bgrep /path/to/bgrep --repo /path/to/rust-tree --out results.json

# Point at another neog binary (default: target/release/neog-pgo, the output of cargo xtask build-pgo)
python3 bench/compare_rivals.py --neog path/to/neog
```

## Syscall Cost Check

A security agent, or any tracer that hooks system calls (`ptrace`, an eBPF program on `sys_enter_openat`), adds a fixed cost to every `openat`. A search of a source tree opens tens of thousands of files, so timings taken on such a machine do not compare with timings from a clean one.

Before it times anything, `compare_rivals.py` builds `syscall_cost.c` next to `measure.c` and runs it. The helper times an `openat` + `close` pair and an `openat2` + `close` pair (the median of 15 interleaved rounds of 100,000 calls) and prints both in nanoseconds. Hooks rarely cover `openat2`, so on a clean machine the two are within a few percent of each other (about 0.85 us each on the reference machine).

- The results JSON is `{"machine": {...}, "cases": [...]}`. `machine.openat_ns` and `machine.openat2_ns` hold the two numbers and `machine.hook_detected` the verdict.
- When `openat` costs more than 1.2x `openat2`, the harness prints `WARNING: syscall hook detected: results are not comparable with a clean machine` on stderr. Stop the agent, or note the condition next to every number you publish.
- `python3 bench/compare_rivals.py` prints the two numbers on its first line, so a log shows the machine state it was taken in.

## Reference Dataset

`results_evans_desktop.json` is the 66-case reference dataset recorded on commit `8dd5d11` on an Intel Core i5-10400F (6C/12T, AVX2, 15 GiB RAM, Linux x86_64), 7 interleaved runs and 2 warmups per tool, comparing `rg 16.0.0`, `bgrep 0.1.7` (`linux-x86_64` AVX2) and `neog` (the release build: fat LTO, one codegen unit, profile-guided optimization). The file is `{"machine": {...}, "cases": [...]}`: `machine` holds the two syscall costs, the `crates-65k` snapshot size and how `neog` was built (`neog_build`). Each case records the median, min and max wall time, the median kernel peak RSS and the parity verdict (`EXACT`, `SORTED` or `DIFF`) against `rg`. Rows whose min-max range exceeded 15% of a tool's median were measured again, up to two more times, and the pass with the narrowest worst range was kept; ten rows (`rust-3.9k -l fn` and `-P backref`, `crates-65k` 3-way alternation, `dense-match` `-n`, `--count-matches` and `-o`, `huge-sparse` `-i` and `-c`, and the regex-stress cases `err-code` and `error-type`) still had a range above 15% for at least one tool after the repeats and are kept as measured. The `-j1` proof rows (`ticket`, `icase-alt`, `long-token` on `regex-stress`) were measured twice, in `-j1` and default threading, and the pass with the narrower worst range was kept. Peak RSS is the tool's own process: a `zstd` child that `rg` starts for a `.zst` file, or that `neog` starts for a `.zst` file over 2 MiB compressed or decoded, is not included.

| Suite | Cases | Corpus |
|---|---:|---|
| `A1-bgrep-repo` | 6 | 3,887 real Rust source files (76 MiB): `fn `, `-l`, `-c`, 3-way alternation, `--files`, `--sort path` |
| `A2-crates-65k` | 7 | a fixed copy of the benchmark machine's `~/.cargo/registry/src` (78,310 files, 1.22 GiB, 1,500 crates), copied once so that every tool searches the same tree: the same six plus `\w{5}` with no literal |
| `A3-compressed` | 4 | two corpora of 40 shards of Rust source (`.zst` and `.gz`, about 260 KB each when decompressed), each in one flat directory: `-z 'fn '` and `-z -c 'fn '` |
| `A3b-compressed-tree` | 4 | the same shards spread over 10 subdirectories of 4 files |
| `A4-single-j1` | 1 | `dense.log` with `-j 1` |
| `A5-pcre2` | 3 | `-P` lookbehind, lookahead and backreference (`rg` and `bgrep` only; `neog` has no `-P`) |
| `B1-tiny-tree` .. `B4-regex-stress` | 41 | the generated corpora of `cargo xtask bench`: 50,000 tiny files, a 50 MiB dense log, a 500 MiB sparse file and 20 MiB of regex-stress text |

`compare_rivals.py` itself runs the `B` suites out of the box and the `A1`/`A2`-style repo cases through `--repo`. The `A` suites other than `A1` and `A2` need the local corpora above, which are not generated by this repository; the `.gz`/`.zst` shards were cut from the Rust tree. Rerun `compare_rivals.py` with your own trees to compare on your machine.
