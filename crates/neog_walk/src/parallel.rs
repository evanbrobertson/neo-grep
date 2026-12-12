//! The parallel walk: a lock-free Chase-Lev deque per worker, a global injector for roots, and
//! peers that steal from each other.
//!
//! A worker takes a task from its own overflow stack, then its own deque, then the injector,
//! then a peer. A directory it lists puts its subdirectories on the local deque. When the deque
//! already holds `LOCAL_DEQUE_MAX_ITEMS`, they go on the worker's own stack and run in-thread,
//! depth first, so the walk never waits on a full queue. `pending` counts tasks that exist and
//! have not finished, so the walk ends exactly when it reaches 0.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use crossbeam_deque::{Injector, Steal, Stealer, Worker};

use neog_common::limits::{LOCAL_DEQUE_MAX_ITEMS, MAX_WORKERS};
use neog_common::{CachePadded, SearchTarget, WalkControl};

use crate::Prefetched;
use crate::backend::DefaultBackend;
use crate::dir::{DirRun, Emit, open_and_list, run_batch, run_dir};
use crate::roots::{Root, RootSpec, resolve_root};
use crate::shared::{DirTask, FileBatch, Local, Shared};

enum Task {
    Root(RootSpec),
    Dir(Box<DirTask>),
    /// Files of a directory that another worker listed.
    Files(Box<FileBatch>),
}

/// What every worker reads and none writes while the walk runs, in one cache line pair.
struct Peers {
    stealers: Vec<Stealer<Task>>,
    /// Set when a visit asks to quit, or a worker panics. Written once.
    stop: AtomicBool,
}

/// Fields are ordered so that the two padded blocks sit beside the injector with no gap.
struct Pool {
    injector: Injector<Task>,
    /// Tasks created and not yet finished.
    pending: CachePadded<AtomicUsize>,
    peers: CachePadded<Peers>,
}

const _: () = assert!(std::mem::size_of::<Pool>() <= 512);

impl Pool {
    fn find(&self, index: usize) -> Option<Task> {
        assert!(!self.peers.stealers.is_empty());
        assert!(index < self.peers.stealers.len());
        loop {
            let mut retry = false;
            match self.injector.steal() {
                Steal::Success(task) => return Some(task),
                Steal::Retry => retry = true,
                Steal::Empty => {}
            }
            for (peer, stealer) in self.peers.stealers.iter().enumerate() {
                if peer == index {
                    continue;
                }
                match stealer.steal() {
                    Steal::Success(task) => return Some(task),
                    Steal::Retry => retry = true,
                    Steal::Empty => {}
                }
            }
            if !retry {
                return None;
            }
        }
    }
}

/// Stops the other workers if this one panics, so the walk cannot hang.
struct StopOnPanic<'a>(&'a AtomicBool);

impl Drop for StopOnPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.store(true, Ordering::Release);
        }
    }
}

struct ParEmit<'a, W, V> {
    pool: &'a Pool,
    deque: &'a Worker<Task>,
    overflow: &'a mut Vec<Task>,
    state: &'a mut W,
    visit: &'a V,
}

impl<W, V> Emit for ParEmit<'_, W, V>
where
    V: Fn(&mut W, SearchTarget<'_>, Option<Prefetched<'_>>) -> WalkControl,
{
    fn child(&mut self, task: DirTask) {
        assert!(
            self.deque.len() <= LOCAL_DEQUE_MAX_ITEMS,
            "the local deque stays bounded"
        );
        assert!(
            self.pool.pending.load(Ordering::Acquire) >= 1,
            "the parent task is pending"
        );
        self.pool.pending.fetch_add(1, Ordering::AcqRel);
        let task = Task::Dir(Box::new(task));
        if self.deque.len() < LOCAL_DEQUE_MAX_ITEMS {
            self.deque.push(task);
        } else {
            self.overflow.push(task);
        }
    }

    fn wants_batches(&self) -> bool {
        // Fewer tasks than workers: some worker has nothing to do, and a directory's files are
        // the work left to give it. A deep tree always has more tasks, so it never pays for one.
        self.pool.pending.load(Ordering::Relaxed) < self.pool.peers.stealers.len()
    }

    fn batch(&mut self, batch: FileBatch) {
        assert!(
            self.pool.pending.load(Ordering::Acquire) >= 1,
            "the listing task is pending"
        );
        self.pool.pending.fetch_add(1, Ordering::AcqRel);
        let task = Task::Files(Box::new(batch));
        if self.deque.len() < LOCAL_DEQUE_MAX_ITEMS {
            self.deque.push(task);
        } else {
            self.overflow.push(task);
        }
    }

    fn visit(&mut self, target: SearchTarget<'_>) -> WalkControl {
        self.visit_with(target, None)
    }

    #[cfg(all(target_os = "linux", feature = "io-uring"))]
    fn visit_prefetched(&mut self, target: SearchTarget<'_>, read: Prefetched<'_>) -> WalkControl {
        self.visit_with(target, Some(read))
    }
}

impl<W, V> ParEmit<'_, W, V>
where
    V: Fn(&mut W, SearchTarget<'_>, Option<Prefetched<'_>>) -> WalkControl,
{
    fn visit_with(
        &mut self,
        target: SearchTarget<'_>,
        read: Option<Prefetched<'_>>,
    ) -> WalkControl {
        assert!(self.deque.len() <= LOCAL_DEQUE_MAX_ITEMS);
        if self.pool.peers.stop.load(Ordering::Relaxed) {
            return WalkControl::Quit;
        }
        let control = (self.visit)(self.state, target, read);
        if control == WalkControl::Quit {
            self.pool.peers.stop.store(true, Ordering::Release);
        }
        control
    }
}

/// Everything a worker thread owns or borrows.
struct WorkerCx<'a, W, V> {
    shared: &'a Shared<'a>,
    pool: &'a Pool,
    deque: Worker<Task>,
    overflow: Vec<Task>,
    local: Local,
    state: W,
    visit: &'a V,
}

impl<W, V> WorkerCx<'_, W, V>
where
    V: Fn(&mut W, SearchTarget<'_>, Option<Prefetched<'_>>) -> WalkControl,
{
    fn run_task(&mut self, task: Task) {
        assert!(
            self.local.warnings.is_empty(),
            "warnings are flushed per directory"
        );
        assert!(
            self.pool.pending.load(Ordering::Acquire) >= 1,
            "a running task is pending"
        );
        let mut emit = ParEmit {
            pool: self.pool,
            deque: &self.deque,
            overflow: &mut self.overflow,
            state: &mut self.state,
            visit: self.visit,
        };
        match task {
            Task::Root(spec) => match resolve_root(self.shared, &spec) {
                Root::Dir(task) => emit.child(*task),
                Root::File => {
                    emit.visit(SearchTarget::explicit(&spec.path));
                }
                Root::Skip => {}
            },
            Task::Files(batch) => {
                run_batch::<DefaultBackend, _>(self.shared, &mut self.local, &batch, &mut emit);
            }
            Task::Dir(task) => {
                let shared = self.shared;
                if let Some(dir) = open_and_list::<DefaultBackend>(shared, &mut self.local, &task) {
                    let run = DirRun {
                        task: &task,
                        dir: &dir,
                        order: None,
                    };
                    run_dir::<DefaultBackend, _>(shared, &mut self.local, &run, &mut emit);
                }
            }
        }
    }

    fn next_task(&mut self, index: usize) -> Option<Task> {
        assert!(index < self.pool.peers.stealers.len());
        assert!(self.deque.len() <= LOCAL_DEQUE_MAX_ITEMS + 1);
        let pool = self.pool;
        let deque = &self.deque;
        self.overflow
            .pop()
            .or_else(|| deque.pop())
            .or_else(|| pool.find(index))
    }
}

/// A worker's walk buffers, with a prefetcher when the walk reads small files through `io_uring`.
#[cfg(all(target_os = "linux", feature = "io-uring"))]
fn new_local(shared: &Shared<'_>, workers: usize) -> Local {
    let mut local = Local::new();
    if shared.prefetch {
        local.prefetch = Some(crate::prefetch::Prefetcher::new(workers));
    }
    local
}

#[cfg(not(all(target_os = "linux", feature = "io-uring")))]
fn new_local(_shared: &Shared<'_>, _workers: usize) -> Local {
    Local::new()
}

fn back_off(idle: u32) {
    assert!(idle > 0, "the caller backs off after a miss");
    if idle < 64 {
        std::hint::spin_loop();
    } else if idle < 256 {
        std::thread::yield_now();
    } else {
        std::thread::sleep(Duration::from_micros(50));
    }
}

fn worker_main<W, M, V>(
    index: usize,
    deque: Worker<Task>,
    walk: (&Shared<'_>, &Pool),
    make_worker: &M,
    visit: &V,
) where
    M: Fn(usize) -> W + Sync,
    V: Fn(&mut W, SearchTarget<'_>, Option<Prefetched<'_>>) -> WalkControl + Sync,
{
    let (shared, pool) = walk;
    assert!(
        index < pool.peers.stealers.len(),
        "every worker has a stealer"
    );
    let _guard = StopOnPanic(&pool.peers.stop);
    let mut cx = WorkerCx {
        shared,
        pool,
        deque,
        overflow: Vec::new(),
        local: new_local(shared, pool.peers.stealers.len()),
        state: make_worker(index),
        visit,
    };
    let mut idle = 0_u32;
    while !pool.peers.stop.load(Ordering::Acquire) {
        if let Some(task) = cx.next_task(index) {
            idle = 0;
            cx.run_task(task);
            pool.pending.fetch_sub(1, Ordering::AcqRel);
        } else if pool.pending.load(Ordering::Acquire) == 0 {
            break;
        } else {
            idle = idle.saturating_add(1);
            back_off(idle);
        }
    }
    let stopped = pool.peers.stop.load(Ordering::Acquire);
    assert!(
        stopped || pool.pending.load(Ordering::Acquire) == 0,
        "a worker leaves when told to or done"
    );
}

/// Walks every root with `threads` workers.
pub(crate) fn run_parallel<W, M, V>(
    shared: &Shared<'_>,
    roots: Vec<RootSpec>,
    threads: usize,
    make_worker: &M,
    visit: &V,
) where
    M: Fn(usize) -> W + Sync,
    V: Fn(&mut W, SearchTarget<'_>, Option<Prefetched<'_>>) -> WalkControl + Sync,
{
    assert!((1..=MAX_WORKERS).contains(&threads));
    let deques: Vec<Worker<Task>> = (0..threads).map(|_| Worker::new_lifo()).collect();
    let pool = Pool {
        injector: Injector::new(),
        pending: CachePadded::new(AtomicUsize::new(roots.len())),
        peers: CachePadded::new(Peers {
            stealers: deques.iter().map(Worker::stealer).collect(),
            stop: AtomicBool::new(false),
        }),
    };
    for spec in roots {
        pool.injector.push(Task::Root(spec));
    }
    let walk = (shared, &pool);
    let mut deques = deques.into_iter().enumerate();
    let Some((_, first)) = deques.next() else {
        return;
    };
    std::thread::scope(|scope| {
        for (index, deque) in deques {
            scope.spawn(move || worker_main(index, deque, walk, make_worker, visit));
        }
        worker_main(0, first, walk, make_worker, visit);
    });
    assert!(pool.peers.stop.load(Ordering::Acquire) || pool.pending.load(Ordering::Acquire) == 0);
}
