//! Run one blocking storage operation on a worker thread within a deadline.
//!
//! Rust's synchronous filesystem and `cap_std` APIs cannot be interrupted, so a
//! stalled read, write, sync, or rename cannot be cancelled in place. Running
//! each storage operation on its own thread lets the caller stop waiting at the
//! deadline. The worker owns a duplicated descriptor for the exclusive writer
//! lease and a phase control shared with the caller. A timeout before the
//! worker starts mutating files cancels that worker and releases the lock, so
//! the hold is bounded. During the single atomic rename syscall the lock is
//! retained to preserve exclusion; after rename returns the lock is released
//! before the independent directory sync, so only an uninterruptible rename
//! call can extend the hold.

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

    /// Decides whether a timed-out worker may be abandoned safely.
    pub(crate) fn abort_or_retain(&self) -> TimeoutAction {
        match self.phase.lock() {
            Ok(mut phase) => match *phase {
                OperationPhase::Preparing => {
                    *phase = OperationPhase::Aborted;
                    TimeoutAction::Release
                }
                OperationPhase::Writing => TimeoutAction::Retain,
                OperationPhase::Aborted | OperationPhase::Committed => TimeoutAction::Release,
            },
            Err(_poisoned) => TimeoutAction::Retain,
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
/// until its operation returns. The same lease therefore refuses a second
/// operation instead of letting a later write overtake an earlier one.
pub(crate) struct OperationClaim {
    /// Lease-wide in-flight flag.
    in_flight: Arc<AtomicBool>,
}

impl OperationClaim {
    /// Takes the lease's in-flight slot, or returns `None` when it is held.
    pub(crate) fn try_acquire(in_flight: Arc<AtomicBool>) -> Option<Self> {
        in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self { in_flight })
    }

    /// Returns the flag whose slot this claim holds.
    pub(crate) fn slot(&self) -> Arc<AtomicBool> { Arc::clone(&self.in_flight) }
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
    /// Lease-wide in-flight slot held until the worker returns.
    in_flight: Arc<AtomicBool>,
}

impl StorageGuard {
    /// Duplicates the locked descriptor and in-flight slot for a worker.
    pub(crate) fn duplicate(lock: &File, in_flight: Arc<AtomicBool>) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            let duplicate = rustix::io::dup(lock).map_err(std::io::Error::from)?;
            Ok(Self {
                lock: Arc::new(Mutex::new(Some(File::from(duplicate)))),
                control: Arc::new(OperationControl::new()),
                in_flight,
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

    /// Releases the in-flight slot when the worker's guard drops.
    pub(crate) fn claim(self, claim: OperationClaim) -> ClaimedGuard {
        debug_assert!(
            Arc::ptr_eq(&self.in_flight, &claim.in_flight),
            "the claim must belong to the guard lease"
        );
        ClaimedGuard {
            guard: self,
            _claim: claim,
        }
    }

    /// Marks the start of a filesystem mutation, or refuses after abort.
    pub(crate) fn begin_write(&self) -> bool { self.control.begin_write() }

    /// Decides whether a timed-out worker may release its lease duplicate.
    ///
    /// Before any filesystem mutation the worker is aborted and its duplicate
    /// is closed. During the single atomic rename syscall the duplicate is
    /// retained so no write can be in flight after the lease is released; once
    /// rename returns, `finish_mutation` releases it before directory sync.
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

/// A storage worker's guard tied to its in-flight claim.
pub(crate) struct ClaimedGuard {
    /// Lock duplicate and phase control.
    guard: StorageGuard,
    /// In-flight claim released when the worker returns.
    _claim: OperationClaim,
}

impl ClaimedGuard {
    /// Marks the start of a filesystem mutation, or refuses after abort.
    pub(crate) fn begin_write(&self) -> bool { self.guard.begin_write() }

    /// Releases the lease duplicate once the atomic rename has returned, so
    /// the directory sync that follows does not hold the writer lock.
    pub(crate) fn finish_mutation(&self) { self.guard.finish_mutation(); }

    /// Returns a clone of the lock duplicate for the caller's abort path.
    pub(crate) fn guard_clone(&self) -> StorageGuard { self.guard.clone() }
}

/// Runs `operation` on a detached worker, returning its result within `timeout`.
///
/// Dropping the returned receiver never interrupts the worker; a worker that
/// finishes after the timeout is simply discarded and its result is never
/// reported. Callers that hold the writer lease pass a [`StorageGuard`] into the
/// operation and an abort callback that decides whether its duplicate may be
/// closed on timeout.
pub(super) fn run_with_timeout<T, E>(
    timeout: Duration,
    abort_on_timeout: impl FnOnce() -> TimeoutAction,
    operation: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<Result<T, E>, StorageTimeout>
where
    T: Send + 'static,
    E: Send + 'static,
{
    let (sender, receiver) = mpsc::channel();
    let started = Instant::now();
    let deadline = started
        .checked_add(timeout)
        .unwrap_or_else(|| started + LONGEST_PRACTICAL_TIMEOUT);
    let worker = thread::spawn(move || {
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
            // A worker before its first mutation is aborted and its lock
            // duplicate closed; one already inside the atomic rename retains
            // the duplicate until the uninterruptible call returns.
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
