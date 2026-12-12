# neo-grep (neog)

A byte-identical, safe-Rust rebuild of ripgrep 16.0.0. The design is in `docs/SPEC.txt`.

The spec calls the project `rgx`. The code uses `neog` everywhere the spec says `rgx`: crates are `neog_*`, the binary is `neog`.

## Layout

- `crates/neog_common`: frozen shared contracts (limits, layouts, configs, traits). Standard library only.
- `crates/neog_flags`, `neog_ignore`, `neog_walk`, `neog_regex`, `neog_search`, `neog_printer`: subsystem crates.
- `crates/neog`: the binary. Nothing depends on it.
- `crates/neog_bench`: Criterion benches and the allocation-budget test.
- `xtask`: project automation, standard library only.

## The binary

`neog` takes the flags of `rg 16.0.0` and wires them through the library crates: flags, walk, regex, search, printer. Each worker thread owns its buffers and printer. Output reaches stdout through one lock: a file that fits in one buffer takes it at the end of the file, and a file that fills the buffer holds it from its first flush to its last, so two files never interleave. The separator between files (`--` with context, a blank line with `--heading`) is written there too, once, whatever the thread count.

- `-z` runs `gzip`, `bzip2`, `xz`, `lz4`, `zstd`, `brotli`, or `uncompress` on a file whose extension or first bytes name a format. A missing tool means the file is searched as it is. `--pre CMD` runs `CMD PATH` with the file as stdin. The later of `-z` and `--pre` wins.
- Exit status: 0 for a match, 1 for none, 2 for any error (also with `--no-messages`), and 0 for a match under `-q` whatever else failed. A closed stdout ends the run with 0. A walk of the working directory that searches no file is an error, as in `rg`.
- With one thread (`-j1`, `--sort`, or one file) the walk is sequential: depth first, directories entered where the listing reaches them, and walk errors worded as `rg` words them (`IO error for operation on PATH: ...`). With several threads the order is unspecified.
- `cargo test -p neog_bench --test alloc_budget` fails when a search hot path allocates, or when the walk allocates per file.

## Commands

- `cargo xtask ci`: fmt check, tigerstyle, tests, allocation budget, oracle smoke check.
- `cargo xtask tigerstyle`: clippy with `-D warnings`, plus no `unsafe`, no `allow(...)`, no line over 100 columns, workspace lints in every crate.
- `cargo xtask oracle`: checks that `rg` is the pinned 16.0.0 and that `neog` builds.
- `cargo xtask bench`: times `neog` against `rg` on the four corpus presets (`tiny-tree`, `dense-match`, `huge-sparse`, `regex-stress`), one case at a time. Every case first checks that both tools give the same exit code and output. Corpora are generated once under `target/bench-corpus/`. Options: `--bin PATH` (repeatable, adds a column), `--preset NAME`, `--runs N`, `--scale N` (smaller corpora), `--rg PATH`, `--filter TEXT`. `--criterion -- <cargo bench args>` runs the Criterion benches instead.
- `cargo xtask build-pgo`: builds `target/release/neog-pgo` with profile-guided optimization, trained on the benchmark suite. The `llvm-profdata` version must match the one `rustc` uses (`rustc -vV`); the command stops with the fix when it does not. It also runs `llvm-bolt` when `llvm-bolt` and `merge-fdata` are on `PATH`, and writes `target/release/neog-bolt`.
- `cargo xtask mutants`: see `cargo xtask` for usage.
