//! Run one blocking storage operation on a worker thread within a deadline.
//!
//! Rust's synchronous filesystem and `cap_std` APIs cannot be interrupted, so a
//! stalled read, write, sync, or rename cannot be cancelled in place. Running
//! each storage operation on its own thread lets the caller stop waiting at the
//! deadline, but the finished worker releases its phase when the call returns.
//! The worker owns a duplicated descriptor for the exclusive writer lease and
//! shares a phase control with the caller. A timeout before the worker starts
//! mutating files cancels that worker and releases the lock, so the hold is
//! bounded. During the single atomic rename syscall the lock is retained to
//! preserve exclusion; after rename returns the lock is released before the
//! independent directory sync, so only one uninterruptible rename call can
//! extend the hold. Cleanup of an unpublished temporary file is deferred until
//! the stalled syscall returns, and a process-wide pool admits a bounded
//! number of outstanding workers until each detached thread actually returns.

use std::{
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use cap_std::fs_utf8::File;

use super::worker_pool::global_worker_pool;

/// Longest practical timeout used when adding a duration would overflow.
const LONGEST_PRACTICAL_TIMEOUT: Duration = Duration::from_hours(24);

/// Whether a timed-out worker can be abandoned safely.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TimeoutAction {
    /// The worker has not begun mutating files; cancel it and release the lock.
    Release,
    /// The worker may already be inside an uninterruptible filesystem mutation.
    Retain,
}

/// Shared phase state between one caller and its storage worker.
pub(crate) struct OperationControl {
    /// Current worker phase.
    phase: Mutex<OperationPhase>,
}

/// Phase of a storage worker relative to its first filesystem mutation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OperationPhase {
    /// Reading, decoding, encoding, or encrypting before any mutation.
    Preparing,
    /// A filesystem write, rename, or directory sync has begun.
    Writing,
    /// The caller timed out before mutation began; the worker must not write.
    Aborted,
    /// The atomic rename returned; no further credential mutation is in flight.
    Committed,
}

impl OperationControl {
    /// Creates a control for an operation that has not begun mutating files.
    pub(crate) const fn new() -> Self {
        Self {
            phase: Mutex::new(OperationPhase::Preparing),
        }
    }

    /// Starts the mutation phase, or refuses once the caller has aborted.
    pub(crate) fn begin_write(&self) -> bool {
        match self.phase.lock() {
            Ok(mut phase) => match *phase {
                OperationPhase::Preparing => {
                    *phase = OperationPhase::Writing;
                    true
                }
                OperationPhase::Writing | OperationPhase::Aborted | OperationPhase::Committed => {
                    false
                }
            },
            Err(_poisoned) => false,
        }
    }

    /// Decides whether a timed-out worker may be abandoned safely, marking the
    /// worker aborted so any retry loop between mutations stops at once.
    pub(crate) fn abort_or_retain(&self) -> TimeoutAction {
        match self.phase.lock() {
            Ok(mut phase) => match *phase {
                OperationPhase::Preparing => {
                    *phase = OperationPhase::Aborted;
                    TimeoutAction::Release
                }
                OperationPhase::Writing => {
                    *phase = OperationPhase::Aborted;
                    TimeoutAction::Retain
                }
                OperationPhase::Aborted | OperationPhase::Committed => TimeoutAction::Release,
            },
            Err(_poisoned) => TimeoutAction::Retain,
        }
    }

    /// Reports whether the caller aborted the worker, so no further mutation
    /// step may begin.
    pub(crate) fn is_aborted(&self) -> bool {
        match self.phase.lock() {
            Ok(phase_state) => *phase_state == OperationPhase::Aborted,
            Err(_poisoned) => true,
        }
    }

    /// Marks the atomic rename as returned, so the lease may be released
    /// before the independent directory sync finishes.
    pub(crate) fn finish_mutation(&self) {
        if let Ok(mut phase) = self.phase.lock()
            && *phase == OperationPhase::Writing
        {
            *phase = OperationPhase::Committed;
        }
    }
}

/// Holds one lease's in-flight slot until its worker finishes.
///
/// A timed-out caller drops its own handle, but the worker keeps this claim
/// until its operation returns, and a fresh lease cannot acquire a second
/// claim while this slot is still held. A later operation therefore cannot
/// overtake a worker that is still running, even after the earlier lease's
/// duplicate has been closed.
pub(crate) struct OperationClaim {
    /// Lease-wide in-flight flag.
    in_flight: Arc<AtomicBool>,
}

impl OperationClaim {
    /// Takes the lease's in-flight slot, or returns `None` when it is held.
    pub(crate) fn try_acquire(slot: &Arc<AtomicBool>) -> Option<Arc<Self>> {
        slot.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| {
                Arc::new(Self {
                    in_flight: Arc::clone(slot),
                })
            })
    }
}

impl Drop for OperationClaim {
    fn drop(&mut self) { self.in_flight.store(false, Ordering::Release); }
}

/// Keeps the exclusive writer lease held while a storage worker runs.
///
/// Clones share one duplicated descriptor, so a caller that timed out before a
/// mutation began can close the worker's duplicate and release the lock while
/// the worker is still unwinding a stalled transform.
#[derive(Clone)]
pub(crate) struct StorageGuard {
    /// Advisory lock descriptor; closing it drops this duplicate.
    lock: Arc<Mutex<Option<File>>>,
    /// Phase control shared with the caller.
    control: Arc<OperationControl>,
    /// Lease-wide in-flight claim held until the guard drops.
    _claim: Arc<OperationClaim>,
}

impl StorageGuard {
    /// Duplicates the locked descriptor for a worker and takes the lease's
    /// in-flight claim, reporting contention as `AlreadyExists`.
    pub(crate) fn duplicate(lock: &File, in_flight: &Arc<AtomicBool>) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            let duplicate = rustix::io::dup(lock).map_err(std::io::Error::from)?;
            let claim = OperationClaim::try_acquire(in_flight).ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "storage operation already in flight",
                )
            })?;
            Ok(Self {
                lock: Arc::new(Mutex::new(Some(File::from(duplicate)))),
                control: Arc::new(OperationControl::new()),
                _claim: claim,
            })
        }
        #[cfg(not(unix))]
        {
            let _ = (lock, in_flight);
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "advisory file locking requires a Unix platform",
            ))
        }
    }

    /// Marks the start of a filesystem mutation, or refuses after abort.
    pub(crate) fn begin_write(&self) -> bool { self.control.begin_write() }

    /// Decides whether a timed-out worker may release its lease duplicate.
    ///
    /// Before any filesystem mutation the worker is aborted and its duplicate
    /// is closed. During a filesystem mutation such as the atomic rename
    /// syscall or a backup-preservation retry the duplicate is retained so no
    /// write can be in flight after the lease is released; once the mutation
    /// returns, `finish_mutation` (or the retry loop's abort check) releases
    /// it before the next independent step. The `_claim` stored in this guard
    /// keeps the lease's in-flight slot held until the worker actually returns.
    pub(crate) fn abort_on_timeout(&self) -> TimeoutAction {
        match self.control.abort_or_retain() {
            TimeoutAction::Release => {
                self.release_duplicate();
                TimeoutAction::Release
            }
            TimeoutAction::Retain => TimeoutAction::Retain,
        }
    }

    /// Releases the duplicated lock descriptor after the atomic rename returns.
    pub(crate) fn finish_mutation(&self) {
        self.control.finish_mutation();
        self.release_duplicate();
    }

    /// Reports whether a timeout aborted this worker between mutations.
    pub(crate) fn is_aborted(&self) -> bool { self.control.is_aborted() }

    /// Closes the shared duplicate descriptor, releasing the advisory lock once
    /// the caller's own lease descriptor is also closed.
    fn release_duplicate(&self) {
        let duplicate = match self.lock.lock() {
            Ok(mut slot) => slot.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        drop(duplicate);
    }
}

/// Runs `operation` on a detached worker, returning its result within `timeout`.
///
/// Dropping the returned receiver never interrupts the worker; a worker that
/// finishes after the timeout is simply discarded and its result is never
/// reported. On timeout `abort_on_timeout` decides whether the worker keeps
/// or releases the lease. Every worker holds a slot in the process-wide pool
/// until its thread actually returns, so a stalled filesystem cannot
/// accumulate unbounded detached workers under repeated deadlines; a new
/// operation is refused with [`StorageTimeout`] when the pool is full.
pub(super) fn run_with_timeout<T, E>(
    timeout: Duration,
    abort_on_timeout: impl FnOnce() -> TimeoutAction,
    operation: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<Result<T, E>, StorageTimeout>
where
    T: Send + 'static,
    E: Send + 'static,
{
    let Some(ticket) = global_worker_pool().reserve() else {
        return Err(StorageTimeout);
    };
    let (sender, receiver) = mpsc::channel();
    let started = Instant::now();
    let deadline = started
        .checked_add(timeout)
        .unwrap_or_else(|| started + LONGEST_PRACTICAL_TIMEOUT);
    let worker = thread::spawn(move || {
        let _ticket = ticket;
        let result = operation();
        let _ignored = sender.send(result);
    });
    let wait = deadline
        .checked_duration_since(Instant::now())
        .unwrap_or(Duration::ZERO);
    match receiver.recv_timeout(wait) {
        Ok(result) => {
            let _joined = worker.join();
            Ok(result)
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let _action = abort_on_timeout();
            drop(worker);
            Err(StorageTimeout)
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            drop(worker);
            Err(StorageTimeout)
        }
    }
}

/// Reports that a storage operation did not complete within its deadline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StorageTimeout;

impl std::fmt::Display for StorageTimeout {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the storage operation exceeded its deadline")
    }
}

impl std::error::Error for StorageTimeout {}
