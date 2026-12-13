//! The only crate in the workspace that holds `unsafe`.
//!
//! Every other crate keeps `#![forbid(unsafe_code)]`. Here each `unsafe` block does one
//! operation, is justified by a `// SAFETY:` comment that names the invariant, and is guarded
//! by assertions that check that invariant at run time. The public API is safe: no
//! `pub unsafe fn`. One module per topic, added as `pub mod` lines below.
//!
//! `cargo xtask tigerstyle` enforces this: `unsafe` outside this crate, an undocumented
//! `unsafe`, a `pub unsafe fn`, a lint table that drifted from the workspace's, and a
//! dependent crate that is not on its allow list all fail the gate.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod teddy;
