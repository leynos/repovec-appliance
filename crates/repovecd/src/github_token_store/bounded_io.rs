//! Run one blocking storage operation on a worker thread within a deadline.
//!
//! Rust's synchronous filesystem and `cap_std` APIs cannot be interrupted, so a
//! stalled read, write, sync, or rename cannot be cancelled in place. Running
//! each storage operation on its own thread lets the caller stop waiting at the
//! deadline. The worker also owns a duplicated descriptor for the exclusive
//! writer lease, so the operation returns within its budget while a timed-out
//! worker cannot keep writing beyond the caller's lease.

use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use cap_std::fs_utf8::File;

/// Longest practical timeout used when adding a duration would overflow.
const LONGEST_PRACTICAL_TIMEOUT: Duration = Duration::from_hours(24);

/// Keeps the exclusive writer lease held while a storage worker runs.
pub(crate) struct LeaseGuard {
    /// Advisory lock descriptor; dropping it releases the lease.
    _lock: File,
}

impl LeaseGuard {
    /// Duplicates the locked descriptor for a worker that outlives a caller.
    pub(crate) fn duplicate(lock: &File) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            let duplicate = rustix::io::dup(lock).map_err(std::io::Error::from)?;
            Ok(Self {
                _lock: File::from(duplicate),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = lock;
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "advisory file locking requires a Unix platform",
            ))
        }
    }
}

/// Runs `operation` on a detached worker, returning its result within `timeout`.
///
/// Dropping the returned receiver never interrupts the worker; a worker that
/// finishes after the timeout is simply discarded and its result is never
/// reported. Callers that hold the writer lease pass a [`LeaseGuard`] into the
/// operation so the lock remains held while the worker runs.
pub(super) fn run_with_timeout<T, E>(
    timeout: Duration,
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
        Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {
            // The worker may still be in a filesystem call and holds its own
            // duplicate of the lease descriptor; dropping the handle detaches
            // the thread so the caller returns at the deadline.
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

#[cfg(test)]
mod tests {
    //! Unit tests for deadline-bounded storage execution.

    use std::{
        sync::{
            Arc,
            Barrier,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    };

    use super::run_with_timeout;

    /// A guard that counts how many clones exist.
    struct CountingGuard(Arc<AtomicUsize>);

    impl CountingGuard {
        fn new(guards: &Arc<AtomicUsize>) -> Self {
            guards.fetch_add(1, Ordering::SeqCst);
            Self(Arc::clone(guards))
        }
    }

    impl Drop for CountingGuard {
        fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); }
    }

    #[test]
    fn a_result_within_the_deadline_is_returned() {
        let outcome = run_with_timeout(Duration::from_secs(5), || Ok::<_, std::io::Error>(7));
        let value = outcome.ok().and_then(Result::ok);

        assert_eq!(
            value,
            Some(7),
            "a worker finishing inside the deadline must return its result"
        );
    }

    #[test]
    fn a_worker_past_the_deadline_times_out_without_waiting_for_it() {
        let barrier = Arc::new(Barrier::new(2));
        let worker_barrier = Arc::clone(&barrier);
        let started = Instant::now();

        let outcome = run_with_timeout(Duration::from_millis(50), move || {
            let _waited = worker_barrier.wait();
            Ok::<_, std::io::Error>(1)
        });

        assert!(
            outcome.is_err(),
            "a blocked worker must not be reported as a result"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the caller must stop waiting at its deadline"
        );
        let _released = barrier.wait();
    }

    #[test]
    fn a_timed_out_worker_keeps_a_guard_until_it_finishes() {
        let barrier = Arc::new(Barrier::new(2));
        let worker_barrier = Arc::clone(&barrier);
        let guards = Arc::new(AtomicUsize::new(0));
        let guard = CountingGuard::new(&guards);

        let outcome = run_with_timeout(Duration::from_millis(50), move || {
            let _held = guard;
            let _waited = worker_barrier.wait();
            Ok::<_, std::io::Error>(1)
        });

        assert!(
            outcome.is_err(),
            "a blocked worker must not be reported as a result"
        );
        assert_eq!(
            guards.load(Ordering::SeqCst),
            1,
            "the worker must still hold the guard after the caller times out"
        );
        let _released = barrier.wait();
        let deadline = Instant::now() + Duration::from_secs(2);
        while guards.load(Ordering::SeqCst) != 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            guards.load(Ordering::SeqCst),
            0,
            "the guard must drop once the worker finishes"
        );
    }

    #[test]
    fn a_worker_error_is_returned_unchanged() {
        let outcome = run_with_timeout(Duration::from_secs(5), || {
            Err::<(), _>(std::io::Error::other("failure"))
        });
        let is_error = matches!(outcome, Ok(Err(_)));

        assert!(
            is_error,
            "a worker failure inside the deadline must be reported as the operation error"
        );
    }
}
