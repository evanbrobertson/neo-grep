# neo-grep (neog)

A byte-identical, safe-Rust rebuild of ripgrep 16.0.0. The design is in `docs/SPEC.txt`.

The spec calls the project `rgx`. The code uses `neog` everywhere the spec says `rgx`: crates are `neog_*`, the binary is `neog`.

## Layout

- `crates/neog_common`: frozen shared contracts (limits, layouts, configs, traits). Standard library only.
- `crates/neog_flags`, `neog_ignore`, `neog_walk`, `neog_regex`, `neog_search`, `neog_printer`: subsystem crates.
- `crates/neog`: the binary. Nothing depends on it.
- `crates/neog_bench`: Criterion benches and the allocation-budget test.
- `xtask`: project automation, standard library only.

## Commands

- `cargo xtask ci`: fmt check, tigerstyle, tests, allocation budget, oracle smoke check.
- `cargo xtask tigerstyle`: clippy with `-D warnings`, plus no `unsafe`, no `allow(...)`, no line over 100 columns, workspace lints in every crate.
- `cargo xtask oracle`: checks that `rg` is the pinned 16.0.0 and that `neog` builds.
- `cargo xtask bench`, `build-pgo`, `mutants`: see `cargo xtask` for usage.
