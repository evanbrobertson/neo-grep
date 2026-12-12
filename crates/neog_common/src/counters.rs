//! Event counters that tests read to prove syscall and probe budgets.
//!
//! A crate that wants to be checked takes `&TestCounters` and calls `record_*` at the point
//! the event happens. Production code passes a counter it never reads, and the relaxed
//! atomic add is the whole cost.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::types::CachePadded;

/// One monotonic counter, padded so counters on different threads never share a cache line.
#[derive(Debug, Default)]
pub struct Counter(CachePadded<AtomicU64>);

impl Counter {
    /// Adds one.
    pub fn increment(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    /// Adds `amount`.
    pub fn add(&self, amount: u64) {
        self.0.fetch_add(amount, Ordering::Relaxed);
    }

    /// The current value.
    pub fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// The events the spec puts a budget on.
#[derive(Debug, Default)]
pub struct TestCounters {
    /// `openat` calls for files and directories.
    pub opens: Counter,
    /// `read` calls, the EOF read included.
    pub reads: Counter,
    /// `stat`, `fstat`, `fstatat`, and `statx` calls.
    pub stats: Counter,
    /// `openat` probes for an ignore file that turned out to be absent.
    pub negative_ignore_probes: Counter,
    /// Bytes read from files.
    pub bytes_read: Counter,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_count_across_threads() {
        let counters = TestCounters::default();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..100 {
                        counters.opens.increment();
                    }
                    counters.bytes_read.add(10);
                });
            }
        });
        assert_eq!(counters.opens.get(), 400);
        assert_eq!(counters.bytes_read.get(), 40);
        assert_eq!(counters.negative_ignore_probes.get(), 0);
    }
}
