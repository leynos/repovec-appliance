//! Run one blocking storage operation on a worker thread within a deadline.
//!
//! Rust's synchronous filesystem and `cap_std` APIs cannot be interrupted, so a
//! stalled read, write, sync, or rename cannot be cancelled in place. Running
//! each storage operation on its own thread lets the caller stop waiting at the
//! deadline, but the finished worker releases its phase when the call returns.
//! The worker owns a duplicated descriptor for the exclusive writer lease and
//! shares mutation state with the caller. Each filesystem mutation closure
//! claims an in-flight slot before touching files; a timeout aborts the worker
//! and then either closes its duplicate when no mutation has started, or
//! retains the duplicate until the closure returns. The complete atomic-write
//! sequence (temporary create, write, flush, sync, rename, cleanup, and
//! directory sync) is one such closure, and each numbered backup-preservation
//! attempt including its directory sync is another. A timeout therefore never
//! releases the lease with a filesystem write in flight, and a closure that
//! starts claims its slot before any side effect, so no gap exists between an
//! abort check and a write. A process-wide pool admits a bounded number of
//! outstanding workers until each detached thread actually returns.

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
    /// The worker has no filesystem mutation in flight; cancel it and release
    /// the lock duplicate.
    Release,
    /// The worker is inside a filesystem mutation; retain the lock duplicate
    /// until that mutation returns and the worker releases it.
    Retain,
}

/// Shared mutation state between one caller and its storage worker.
///
/// Each mutation is a closure that the worker runs only while no timeout has
/// aborted it. The worker claims the in-flight slot before running the
/// closure, and the timeout handler records the abort before deciding whether
/// to release the lease. Both sides use sequentially consistent atomic
/// operations, so either the worker saw the abort and never starts the
/// mutation, or the handler sees the in-flight slot held and retains the
/// duplicate. There is no gap between an abort check and a filesystem write
/// in which the caller could release the lease beneath a mutation that is
/// about to start.
pub(crate) struct OperationControl {
    /// Set once by the caller when its deadline expires.
    aborted: AtomicBool,
    /// Set while the worker is inside a filesystem mutation closure.
    in_flight: AtomicBool,
}

/// One claimed mutation that releases its in-flight slot on drop.
///
/// The drop guard clears the slot on every exit path, including a panic, so
/// a failed closure never leaves a stale in-flight claim behind.
struct MutationClaim<'a>(&'a AtomicBool);

impl Drop for MutationClaim<'_> {
    fn drop(&mut self) { self.0.store(false, Ordering::SeqCst); }
}

impl OperationControl {
    /// Creates a control for an operation that has not begun mutating files.
    pub(crate) const fn new() -> Self {
        Self {
            aborted: AtomicBool::new(false),
            in_flight: AtomicBool::new(false),
        }
    }

    /// Claims the in-flight slot unless the caller has already aborted.
    ///
    /// The caller abort and this claim each perform one sequentially
    /// consistent write, so they are totally ordered: either this check
    /// observes the abort and refuses the claim, or the timeout handler
    /// observes the held slot and retains the lease.
    fn claim(&self) -> Option<MutationClaim<'_>> {
        if self.aborted.load(Ordering::SeqCst) {
            return None;
        }
        self.in_flight.store(true, Ordering::SeqCst);
        if self.aborted.load(Ordering::SeqCst) {
            self.in_flight.store(false, Ordering::SeqCst);
            return None;
        }
        Some(MutationClaim(&self.in_flight))
    }

    /// Reports whether the caller has aborted this worker.
    pub(super) fn is_aborted(&self) -> bool { self.aborted.load(Ordering::SeqCst) }

    /// Runs `mutation` only when the caller has not aborted this worker.
    ///
    /// The claim is taken before `mutation` starts and released by the drop
    /// guard when it returns, so a timeout observed during the closure retains
    /// the lease until the complete filesystem operation finishes. Returns
    /// `None` without invoking `mutation` when the worker has been aborted.
    pub(crate) fn run_mutation<T>(&self, mutation: impl FnOnce() -> T) -> Option<T> {
        let _claim = self.claim()?;
        Some(mutation())
    }

    /// Decides whether a timed-out worker may release its lease duplicate,
    /// marking the worker aborted so any later mutation call is refused.
    ///
    /// The abort is recorded before checking the in-flight slot, and every
    /// call checks that slot afresh. A repeated timeout while a closure is
    /// still running therefore keeps returning [`TimeoutAction::Retain`]; once
    /// no mutation is in flight, a later call returns
    /// [`TimeoutAction::Release`]. Release is a safe no-op when the worker
    /// already called [`StorageGuard::finish_mutation`], and no caller can
    /// close the duplicate while a closure holds the in-flight slot.
    pub(crate) fn abort_or_retain(&self) -> TimeoutAction {
        self.aborted.store(true, Ordering::SeqCst);
        if self.in_flight.load(Ordering::SeqCst) {
            TimeoutAction::Retain
        } else {
            TimeoutAction::Release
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

/// Predicate that reports a worker's abort state or reached deadline.
///
/// The credential command boundary checks this immediately before spawning a
/// child, so a worker already aborted or past its deadline at that check
/// returns a timeout without starting a command. The check is not atomic with
/// the blocking `spawn` call: a worker that passes it can still start a child
/// if the deadline expires before or during `spawn`, and that child is
/// terminated when `spawn` returns. The predicate borrows the shared guard
/// control and is safe to send across the weak command threads.
#[derive(Clone)]
pub(crate) struct AbortCheck {
    /// Control shared between the caller timeout and the worker.
    pub(super) control: Arc<OperationControl>,
    /// Absolute deadline for the operation.
    pub(super) deadline: Instant,
}

impl AbortCheck {
    /// Reports whether the worker was aborted or the deadline has passed.
    pub(crate) fn is_cancelled(&self) -> bool {
        self.control.is_aborted() || Instant::now() >= self.deadline
    }

    /// Creates a checker over `control` and absolute `deadline`.
    #[cfg(test)]
    pub(crate) const fn new(control: Arc<OperationControl>, deadline: Instant) -> Self {
        Self { control, deadline }
    }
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

    /// Runs one filesystem mutation, or returns `None` when a timeout has
    /// aborted the worker so the operation must stop without touching files.
    pub(crate) fn run_mutation<T>(&self, mutation: impl FnOnce() -> T) -> Option<T> {
        self.control.run_mutation(mutation)
    }

    /// Returns a predicate reporting whether this worker was aborted or its
    /// absolute deadline has been reached.
    pub(crate) fn cancellation_checker(&self, deadline: Instant) -> AbortCheck {
        AbortCheck {
            control: Arc::clone(&self.control),
            deadline,
        }
    }

    /// Decides whether a timed-out worker may release its lease duplicate.
    ///
    /// The abort is recorded before the in-flight check. Before any filesystem
    /// mutation the worker is aborted and its duplicate is closed. While a
    /// mutation closure is running the duplicate is retained, so no write can
    /// be in flight after the lease is released; when the closure returns the
    /// worker can release the duplicate before an independent step. The
    /// `_claim` stored in this guard keeps the lease's in-flight slot held
    /// until the worker actually returns.
    pub(crate) fn abort_on_timeout(&self) -> TimeoutAction {
        match self.control.abort_or_retain() {
            TimeoutAction::Release => {
                self.release_duplicate();
                TimeoutAction::Release
            }
            TimeoutAction::Retain => TimeoutAction::Retain,
        }
    }

    /// Releases the duplicated lock descriptor after the last mutation.
    pub(crate) fn finish_mutation(&self) { self.release_duplicate(); }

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

/// Returns the absolute deadline for a worker wait `timeout` from `started`.
pub(super) fn deadline_after(started: Instant, timeout: Duration) -> Instant {
    started
        .checked_add(timeout)
        .unwrap_or_else(|| started + LONGEST_PRACTICAL_TIMEOUT)
}

/// Runs `operation` on a detached worker, returning its result by `deadline`.
///
/// Dropping the returned receiver never interrupts the worker; a worker that
/// finishes after the deadline is simply discarded and its result is never
/// reported. On timeout `abort_on_timeout` decides whether the worker keeps
/// or releases the lease. Every worker holds a slot in the process-wide pool
/// until its thread actually returns, so a stalled filesystem cannot
/// accumulate unbounded detached workers under repeated deadlines; a new
/// operation is refused with [`StorageTimeout`] when the pool is full.
pub(super) fn run_with_deadline<T, E>(
    deadline: Instant,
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
