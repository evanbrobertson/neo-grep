# Reproducible Benchmarks

This directory contains the self-contained harness used to measure `neog`, `neog-pgo`, `bgrep`, and `ripgrep 16.0.0` with **piped stdout**, **interleaved warm runs**, **byte-level parity verification**, and **exact Linux kernel `wait4()` Peak RSS** (`ru_maxrss`).

## Why `measure.c`?

1. **No `/dev/null` short-circuiting:** stdout is drained through a 1 MiB Linux pipe in 256 KiB chunks.
2. **Accurate `ru_maxrss`:** Spawning directly from a ~1.5 MiB C helper avoids the Linux `fork()` `hiwater_rss` inheritance artifact that inflates child RSS measurements when spawning from Python (~10–12 MiB).

## Quick Start

```sh
# Build neog (and optional PGO binary)
cargo build --release -p neog
cargo xtask build-pgo

# Run the built-in 41-case xtask benchmark suite against rg 16.0.0
cargo xtask bench --bin target/release/neog --bin target/release/neog-pgo --runs 7

# Run the piped-stdout + kernel Peak RSS comparison (auto-compiles bench/measure.c)
python3 bench/compare_rivals.py --runs 7

# Include bgrep and an extra real-world directory tree
python3 bench/compare_rivals.py --bgrep /path/to/bgrep --repo /path/to/rust-tree --out results.json
```

## Reference Dataset

`results_evans_desktop.json` contains the full 66-case reference dataset recorded on an Intel Core i5-10400F (6C/12T, AVX2, 15 GiB RAM, Linux x86_64) comparing `rg 16.0.0`, `bgrep 0.1.7` (`linux-x86_64` AVX2), `neog`, and `neog-pgo`.
