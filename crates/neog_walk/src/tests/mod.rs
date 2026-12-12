//! Black-box tests of the public walk API on temporary trees, and differential tests against
//! `rg`. The working-directory tests live in `tests/cwd.rs`, which gets its own process.

mod ignore_rules;
mod oracle;
#[cfg(all(target_os = "linux", feature = "io-uring"))]
mod prefetch;
mod support;
mod traversal;
