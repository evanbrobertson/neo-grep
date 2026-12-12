//! `neog_walk`: parallel directory traversal that matches `rg 16.0.0`.
//!
//! [`walk_parallel`] finds every file to search and hands each one to a visitor. It lists
//! directories, applies the ignore rules from `neog_ignore`, and visits files from several
//! threads that share work through lock-free deques. On Linux it lists with `getdents64`, trusts
//! `d_type` so a plain file costs no `stat`, never probes for an ignore file the listing did not
//! show, and opens files relative to their directory.
//!
//! With `--sort` the walk is single threaded and visits files in a fixed order. [`walk_held`]
//! runs that walk but keeps its diagnostics back, so a caller that searches the files on other
//! threads can report each one at the point of the walk where `rg` raises it.

#![deny(unsafe_code)]

#[cfg(target_os = "linux")]
mod backend_linux;

mod backend;
mod dir;
mod entries;
mod parallel;
#[cfg(all(target_os = "linux", feature = "io-uring"))]
mod prefetch;
mod roots;
mod shared;
mod sorted;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::path::PathBuf;
use std::sync::Mutex;

use neog_common::{Diagnostic, ErrorSink, SearchTarget, Severity, SortField, WalkConfig};
use neog_common::{WalkControl, limits::MAX_WORKERS};
use neog_ignore::IgnoreRoot;

pub use neog_ignore::{IgnoreEnv, IgnoreError};

#[cfg(all(target_os = "linux", feature = "io-uring"))]
pub use crate::prefetch::Readahead;
#[cfg(all(target_os = "linux", feature = "io-uring"))]
use crate::prefetch::Verdict;
use crate::roots::collect_roots;
use crate::shared::{Reports, Shared};

pub use crate::shared::Held;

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
    let setup = Setup {
        cfg,
        reports: Reports::from(error_sink),
        env,
        prefetch: false,
        #[cfg(all(target_os = "linux", feature = "io-uring"))]
        readahead: Readahead::Auto,
    };
    walk_reports(&setup, make_worker, ignoring_bytes(visit));
}

/// What a walk that reads ahead already read of a file.
pub enum Prefetched<'a> {
    /// The whole file.
    Whole(&'a [u8]),
    /// The first bytes of a larger file, and the open file, positioned right after them.
    Head(&'a [u8], File),
}

/// Wraps a visitor that takes no bytes for a walk that reads none ahead.
fn ignoring_bytes<W, V>(
    visit: V,
) -> impl Fn(&mut W, SearchTarget<'_>, Option<Prefetched<'_>>) -> WalkControl
where
    V: Fn(&mut W, SearchTarget<'_>) -> WalkControl,
{
    move |worker, target, read| {
        assert!(
            read.is_none(),
            "a walk that reads nothing ahead has no bytes"
        );
        visit(worker, target)
    }
}

/// [`walk_parallel`] that puts every diagnostic in `held` instead of reporting it. The caller
/// takes them out of `held` from its `visit`, which then runs on the walking thread in the order
/// the walk raised them, and reports them itself. Whatever remains after the walk returns,
/// including a fatal diagnostic, is in `held` too.
pub fn walk_held<W, M, V>(
    cfg: &WalkConfig,
    held: &Held,
    error_sink: &ErrorSink,
    make_worker: M,
    visit: V,
) where
    M: Fn(usize) -> W + Sync,
    V: Fn(&mut W, SearchTarget<'_>) -> WalkControl + Sync,
{
    let setup = Setup {
        cfg,
        reports: Reports::held(error_sink, held),
        env: &IgnoreEnv::from_process(),
        prefetch: false,
        #[cfg(all(target_os = "linux", feature = "io-uring"))]
        readahead: Readahead::Auto,
    };
    walk_reports(&setup, make_worker, ignoring_bytes(visit));
}

/// [`walk_parallel`] for a visitor that takes a file's bytes when the walk already has them.
///
/// With `--features io-uring` on Linux, each worker reads the small files of a directory in
/// batches through `io_uring` and passes the whole file, or the first bytes of a larger one
/// with the open file positioned after them. The visitor gets `None` and an ordinary target for
/// everything else: unreadable files, explicit paths, and every file of a `--sort` or
/// single-thread walk. When the system refuses `io_uring`, or `readahead` finds that it does
/// not pay, it is always `None`.
#[cfg(all(target_os = "linux", feature = "io-uring"))]
pub fn walk_parallel_prefetch<W, M, V>(
    cfg: &WalkConfig,
    error_sink: &ErrorSink,
    readahead: Readahead,
    make_worker: M,
    visit: V,
) where
    M: Fn(usize) -> W + Sync,
    V: Fn(&mut W, SearchTarget<'_>, Option<Prefetched<'_>>) -> WalkControl + Sync,
{
    let setup = Setup {
        cfg,
        reports: Reports::from(error_sink),
        env: &IgnoreEnv::from_process(),
        prefetch: true,
        readahead,
    };
    walk_reports(&setup, make_worker, visit);
}

/// What every walk entry point passes to [`walk_reports`].
struct Setup<'a> {
    cfg: &'a WalkConfig,
    reports: Reports<'a>,
    env: &'a IgnoreEnv,
    /// Workers read small files ahead. Only a build with `io-uring` asks for it.
    prefetch: bool,
    /// When they use the ring to do so.
    #[cfg(all(target_os = "linux", feature = "io-uring"))]
    readahead: Readahead,
}

fn walk_reports<W, M, V>(setup: &Setup<'_>, make_worker: M, visit: V)
where
    M: Fn(usize) -> W + Sync,
    V: Fn(&mut W, SearchTarget<'_>, Option<Prefetched<'_>>) -> WalkControl + Sync,
{
    let Setup {
        cfg,
        reports,
        env,
        prefetch,
        #[cfg(all(target_os = "linux", feature = "io-uring"))]
        readahead,
    } = *setup;
    let ignore = match IgnoreRoot::new(cfg, env) {
        Ok(ignore) => ignore,
        Err(error) => {
            reports.report(&Diagnostic::new(Severity::Fatal, error.to_string()));
            assert!(reports.has_fatal_error(), "a bad flag value is fatal");
            return;
        }
    };
    for warning in ignore.warnings() {
        reports.report(warning);
    }
    #[cfg(all(target_os = "linux", feature = "io-uring"))]
    let shared = {
        let mut shared = Shared::new(cfg, reports, ignore);
        shared.prefetch = prefetch && !cfg.files_only;
        shared.verdict = Verdict::new(readahead);
        shared
    };
    #[cfg(not(all(target_os = "linux", feature = "io-uring")))]
    let shared = {
        assert!(!prefetch, "only a build with `io-uring` reads ahead");
        Shared::new(cfg, reports, ignore)
    };
    let roots = collect_roots(cfg, reports);
    let threads = cfg.effective_threads();
    assert!((1..=MAX_WORKERS).contains(&threads));
    assert!(cfg.sort.field == SortField::None || threads == 1);
    if threads == 1 {
        let visit = |worker: &mut W, target: SearchTarget<'_>| visit(worker, target, None);
        sorted::run_sorted(&shared, &roots, &make_worker, &visit);
    } else {
        parallel::run_parallel(&shared, roots, threads, &make_worker, &visit);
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
