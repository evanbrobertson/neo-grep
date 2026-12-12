//! `neog_walk`: parallel directory traversal that matches `rg 16.0.0`.
//!
//! [`walk_parallel`] finds every file to search and hands each one to a visitor. It lists
//! directories, applies the ignore rules from `neog_ignore`, and visits files from several
//! threads that share work through lock-free deques. On Linux it lists with `getdents64`, trusts
//! `d_type` so a plain file costs no `stat`, never probes for an ignore file the listing did not
//! show, and opens files relative to their directory.
//!
//! With `--sort` the walk is single threaded and visits files in a fixed order.

#![deny(unsafe_code)]

#[cfg(target_os = "linux")]
mod backend_linux;

mod backend;
mod dir;
mod entries;
mod parallel;
mod roots;
mod shared;
mod sorted;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Mutex;

use neog_common::{Diagnostic, ErrorSink, SearchTarget, Severity, SortField, WalkConfig};
use neog_common::{WalkControl, limits::MAX_WORKERS};
use neog_ignore::IgnoreRoot;

pub use neog_ignore::{IgnoreEnv, IgnoreError};

use crate::roots::collect_roots;
use crate::shared::Shared;

/// Walks the paths of `cfg` and calls `visit` for every file to search.
///
/// `make_worker` runs once on each walker thread and builds that thread's state. `visit` gets
/// the state and one target, and returns [`WalkControl::Quit`] to stop every thread.
///
/// Explicit paths and `--in` entries are visited as named. Everything found below a directory
/// passes through the ignore rules first. Problems go to `error_sink` as non-fatal diagnostics:
/// an unreadable directory or file, a missing explicit path, an unreadable `--in` list, a
/// symlink loop under `-L`. A bad glob or file type is a fatal diagnostic, and nothing is
/// visited.
pub fn walk_parallel<W, M, V>(cfg: &WalkConfig, error_sink: &ErrorSink, make_worker: M, visit: V)
where
    M: Fn(usize) -> W + Sync,
    V: Fn(&mut W, SearchTarget<'_>) -> WalkControl + Sync,
{
    walk_with_env(
        cfg,
        error_sink,
        &IgnoreEnv::from_process(),
        make_worker,
        visit,
    );
}

/// [`walk_parallel`] with an explicit environment for finding the global gitignore.
pub fn walk_with_env<W, M, V>(
    cfg: &WalkConfig,
    error_sink: &ErrorSink,
    env: &IgnoreEnv,
    make_worker: M,
    visit: V,
) where
    M: Fn(usize) -> W + Sync,
    V: Fn(&mut W, SearchTarget<'_>) -> WalkControl + Sync,
{
    let ignore = match IgnoreRoot::new(cfg, env) {
        Ok(ignore) => ignore,
        Err(error) => {
            error_sink.report(&Diagnostic::new(Severity::Fatal, error.to_string()));
            assert!(error_sink.has_fatal_error(), "a bad flag value is fatal");
            return;
        }
    };
    for warning in ignore.warnings() {
        error_sink.report(warning);
    }
    let shared = Shared::new(cfg, error_sink, ignore);
    let roots = collect_roots(cfg, error_sink);
    assert!(cfg.sort.field == SortField::None || cfg.effective_threads() == 1);
    if cfg.sort.field == SortField::None {
        let threads = cfg.effective_threads();
        assert!((1..=MAX_WORKERS).contains(&threads));
        parallel::run_parallel(&shared, roots, threads, &make_worker, &visit);
    } else {
        sorted::run_sorted(&shared, &roots, &make_worker, &visit);
    }
}

/// The paths [`walk_with_env`] visits, in visiting order. With no `--sort` the order is
/// otherwise unspecified, so the result is sorted by path.
pub fn collect_paths_sorted(
    cfg: &WalkConfig,
    error_sink: &ErrorSink,
    env: &IgnoreEnv,
) -> Vec<PathBuf> {
    let found = Mutex::new(Vec::new());
    let visit = |(): &mut (), target: SearchTarget<'_>| {
        if let Some(path) = target.path {
            found
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(path.to_path_buf());
        }
        WalkControl::Continue
    };
    walk_with_env(cfg, error_sink, env, |_| (), visit);
    let mut paths = found
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if cfg.sort.field == SortField::None {
        paths.sort();
    }
    assert!(cfg.sort.field != SortField::None || paths.windows(2).all(|pair| pair[0] <= pair[1]));
    paths
}
