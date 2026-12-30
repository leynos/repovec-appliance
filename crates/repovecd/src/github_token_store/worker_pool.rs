//! Process-wide cap on detached storage workers that have not yet returned.
//!
//! A timed-out worker cannot be interrupted inside a stalled filesystem
//! syscall, so the process counts every detached worker from spawn until its
//! thread actually returns and refuses new workers once the cap is reached.
//! This bounds outstanding work when repeated deadlines hit a stalled
//! filesystem, without relying on worker threads exiting promptly.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Maximum storage workers that may be outstanding at once across the process.
#[cfg(not(test))]
pub(super) const MAX_OUTSTANDING_WORKERS: usize = 8;

/// Larger test-only cap: unit tests run in parallel and may occupy many
/// slots, so the global test pool admits far more than the production cap.
/// The smaller cap's refusal path is tested through a local `WorkerPool`.
#[cfg(test)]
pub(super) const MAX_OUTSTANDING_WORKERS: usize = 1024;

/// Token proving one outstanding worker slot; dropping it frees the slot.
pub(super) struct WorkerTicket<'a> {
    /// Pool whose slot this ticket holds.
    pool: &'a WorkerPool,
}

impl Drop for WorkerTicket<'_> {
    fn drop(&mut self) { self.pool.outstanding.fetch_sub(1, Ordering::AcqRel); }
}

/// Counts workers that have not yet returned and admits new ones up to a cap.
pub(super) struct WorkerPool {
    /// Number of workers currently outstanding.
    outstanding: AtomicUsize,
    /// Maximum workers allowed outstanding at once.
    limit: usize,
}

impl WorkerPool {
    /// Creates a pool with the supplied cap.
    pub(super) const fn new(limit: usize) -> Self {
        Self {
            outstanding: AtomicUsize::new(0),
            limit,
        }
    }

    /// Reserves one worker slot, returning `None` when the pool is at its cap.
    pub(super) fn reserve(&self) -> Option<WorkerTicket<'_>> {
        self.outstanding
            .try_update(Ordering::AcqRel, Ordering::Acquire, |outstanding| {
                (outstanding < self.limit).then_some(outstanding + 1)
            })
            .ok()
            .map(|_| WorkerTicket { pool: self })
    }
}

/// Process-wide worker pool used by every storage operation.
static WORKER_POOL: WorkerPool = WorkerPool::new(MAX_OUTSTANDING_WORKERS);

/// Returns the process-wide storage worker pool.
pub(super) fn global_worker_pool() -> &'static WorkerPool { &WORKER_POOL }
