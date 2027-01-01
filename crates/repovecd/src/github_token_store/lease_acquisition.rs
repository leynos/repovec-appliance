//! Lock-file acquisition for the exclusive credential-store lease.
//!
//! The stable lock file is opened on a deadline-bounded worker because a
//! stalled directory can block `open(2)`. The advisory `flock(2)` call is
//! non-blocking and runs in the caller only after the bounded open completes.
//! Open and lock therefore share the caller's step deadline and the worker
//! never holds a descriptor that the caller could observe as a lease after a
//! timeout. A delay between the caller's open and lock can still be observed by
//! a competing caller as busy, which is the intended immediate busy result;
//! however no timed-out acquisition can have a worker acquire the lock later.

#[cfg(test)]
use std::time::Duration;
use std::time::Instant;

#[cfg(unix)]
use cap_std::fs_utf8::OpenOptionsExt;
use cap_std::fs_utf8::{Dir, File, OpenOptions};

#[cfg(test)]
use super::bounded_io::deadline_after;
use super::{LOCK_FILE, LeaseError, TimeoutAction, bounded_io::run_with_deadline};

/// Failure while opening and locking one lock file.
#[derive(Debug)]
pub(super) enum LockAttempt {
    /// Another operation currently holds the lease.
    Busy,
    /// Opening the lock file failed.
    OpenFailed(std::io::Error),
    /// The operating system refused the advisory lock.
    LockFailed(std::io::Error),
}

impl From<LockAttempt> for LeaseError {
    fn from(attempt: LockAttempt) -> Self {
        match attempt {
            LockAttempt::Busy => Self::Busy,
            LockAttempt::OpenFailed(error) => Self::Open(error),
            LockAttempt::LockFailed(error) => Self::Lock(error),
        }
    }
}

/// Takes the advisory exclusive lock without waiting.
///
/// The appliance is a Linux system service, so the lock is the Unix
/// `flock(2)` operation applied to the capability-rooted file descriptor. Any
/// other platform reports a lock failure rather than silently writing without
/// exclusion.
#[cfg(unix)]
pub(super) fn take_exclusive_lock(lock: &File) -> Result<(), LockAttempt> {
    match rustix::fs::flock(lock, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(()),
        Err(error) if error == rustix::io::Errno::WOULDBLOCK => Err(LockAttempt::Busy),
        Err(error) => Err(LockAttempt::LockFailed(error.into())),
    }
}

/// Reports that advisory locking is unavailable on this platform.
#[cfg(not(unix))]
pub(super) fn take_exclusive_lock(_lock: &File) -> Result<(), LockAttempt> {
    Err(LockAttempt::LockFailed(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "advisory file locking requires a Unix platform",
    )))
}

/// Opens the stable lock file with owner-only permissions when created.
pub(super) fn open_lock_file(root: &Dir) -> Result<File, LockAttempt> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    options.mode(0o600);
    root.open_with(LOCK_FILE, &options)
        .map_err(LockAttempt::OpenFailed)
}

/// Opens the stable lock file on a worker by `deadline`.
///
/// Returns `None` when the deadline expires. The caller returns immediately
/// without waiting for the abandoned worker because that worker only opens the
/// file and never calls `flock`. A worker that resumes after the abort drops
/// its descriptor without returning it. `open` is a narrow seam so tests can
/// deterministically delay the worker across the deadline.
pub(super) fn open_lock_file_by<F>(
    root: Dir,
    deadline: Instant,
    open: F,
) -> Option<Result<File, LockAttempt>>
where
    F: FnOnce(&Dir) -> Result<File, LockAttempt> + Send + 'static,
{
    run_with_deadline(deadline, || TimeoutAction::Release, move || open(&root)).ok()
}

/// Convenience wrapper computing the deadline `timeout` from now.
#[cfg(test)]
pub(super) fn open_lock_file_bounded<F>(
    root: Dir,
    timeout: Duration,
    open: F,
) -> Option<Result<File, LockAttempt>>
where
    F: FnOnce(&Dir) -> Result<File, LockAttempt> + Send + 'static,
{
    open_lock_file_by(root, deadline_after(Instant::now(), timeout), open)
}

#[cfg(test)]
mod tests {
    //! Deterministic tests for the bounded lock-file open boundary.

    use std::time::Instant;

    use super::*;

    /// Opens a temporary store root for the acquisition tests.
    fn temp_root(tempdir: &tempfile::TempDir) -> (camino::Utf8PathBuf, Dir) {
        let root_path = camino::Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf())
            .expect("temporary path should be UTF-8");
        let root = Dir::open_ambient_dir(&root_path, cap_std::ambient_authority())
            .expect("temporary root should open");
        (root_path, root)
    }

    #[test]
    fn a_delayed_open_worker_closes_its_descriptor_without_locking() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        };

        let tempdir = tempfile::tempdir().expect("tempdir should be created");
        let (root_path, root) = temp_root(&tempdir);
        let opened = Arc::new(AtomicBool::new(false));
        let worker_opened = Arc::clone(&opened);
        let (sender, receiver) = mpsc::channel();
        let started = Instant::now();
        let outcome = open_lock_file_bounded(root, Duration::from_millis(20), move |dir| {
            std::thread::sleep(Duration::from_millis(120));
            let result = open_lock_file(dir);
            worker_opened.store(true, Ordering::SeqCst);
            let _ignored = sender.send(());
            result
        });
        assert!(
            outcome.is_none(),
            "the delayed open worker must time out instead of returning a descriptor"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the bounded open must return without waiting for a stalled worker"
        );
        receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("the delayed worker should finish opening the lock file");
        assert!(
            opened.load(Ordering::SeqCst),
            "the delayed worker must have opened the lock file before the check"
        );
        let reopened = Dir::open_ambient_dir(&root_path, cap_std::ambient_authority())
            .expect("temporary root should reopen");
        let lock =
            open_lock_file(&reopened).expect("the lock file should open after the worker finishes");
        let taken = take_exclusive_lock(&lock);
        assert!(
            taken.is_ok(),
            "the timed-out worker must not hold the advisory lock after its descriptor closes"
        );
    }

    #[test]
    fn a_completed_open_returns_the_lock_file() {
        let tempdir = tempfile::tempdir().expect("tempdir should be created");
        let (_root_path, root) = temp_root(&tempdir);
        let outcome = open_lock_file_bounded(root, Duration::from_secs(2), open_lock_file);
        let opened = outcome
            .expect("an open finishing inside the deadline must return")
            .expect("the lock file should open");
        let taken = take_exclusive_lock(&opened);
        assert!(taken.is_ok(), "a freshly opened lock file must be lockable");
    }
}
