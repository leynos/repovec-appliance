//! Unit tests for deadline-bounded storage execution.
//!
//! These tests cover returning a result before a deadline, abandoning a
//! blocked worker, keeping a guard alive until the worker finishes, and the
//! phase rules that decide whether a timeout releases or retains the lease.

use std::{
    sync::{
        Arc,
        Barrier,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use crate::github_token_store::{
    bounded_io::{OperationControl, TimeoutAction, run_with_timeout},
    worker_pool::WorkerPool,
};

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
    let outcome = run_with_timeout(
        Duration::from_secs(5),
        || TimeoutAction::Retain,
        || Ok::<_, std::io::Error>(7),
    );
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

    let outcome = run_with_timeout(
        Duration::from_millis(50),
        || TimeoutAction::Retain,
        move || {
            let _waited = worker_barrier.wait();
            Ok::<_, std::io::Error>(1)
        },
    );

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

    let outcome = run_with_timeout(
        Duration::from_millis(50),
        || TimeoutAction::Retain,
        move || {
            let _held = guard;
            let _waited = worker_barrier.wait();
            Ok::<_, std::io::Error>(1)
        },
    );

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
fn an_aborted_preparing_worker_releases_and_never_writes() {
    let control = OperationControl::new();
    assert_eq!(
        control.abort_or_retain(),
        TimeoutAction::Release,
        "a preparing worker must be safely abandoned on timeout"
    );
    assert!(
        !control.begin_write(),
        "an aborted worker must not start a filesystem write"
    );
}

#[test]
fn a_writing_worker_retains_the_lease() {
    let control = OperationControl::new();
    assert!(
        control.begin_write(),
        "a preparing worker must be allowed to begin writing"
    );
    assert_eq!(
        control.abort_or_retain(),
        TimeoutAction::Retain,
        "a worker that began writing must keep the lease until it finishes"
    );
}

#[test]
fn a_committed_worker_may_release_the_lease_before_directory_sync() {
    let control = OperationControl::new();
    assert!(
        control.begin_write(),
        "a preparing worker must be allowed to begin writing"
    );
    control.finish_mutation();
    assert_eq!(
        control.abort_or_retain(),
        TimeoutAction::Release,
        "after rename returns the worker must not retain the lease during directory sync"
    );
}

#[test]
fn a_worker_error_is_returned_unchanged() {
    let outcome = run_with_timeout(
        Duration::from_secs(5),
        || TimeoutAction::Retain,
        || Err::<(), _>(std::io::Error::other("failure")),
    );
    let is_error = matches!(outcome, Ok(Err(_)));

    assert!(
        is_error,
        "a worker failure inside the deadline must be reported as the operation error"
    );
}

#[test]
fn an_outstanding_worker_cap_refuses_new_workers() {
    let pool = WorkerPool::new(2);
    let first = pool
        .reserve()
        .expect("the first worker slot must be admitted");
    let second = pool
        .reserve()
        .expect("the second worker slot must be admitted");
    assert!(
        pool.reserve().is_none(),
        "a worker past the pool cap must be refused"
    );
    drop(first);
    let freed = pool
        .reserve()
        .expect("dropping a ticket must free one worker slot");
    drop(second);
    drop(freed);
}
