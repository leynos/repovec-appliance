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
    bounded_io::{OperationControl, TimeoutAction, deadline_after, run_with_deadline},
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
    let outcome = run_with_deadline(
        deadline_after(Instant::now(), Duration::from_secs(5)),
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

    let outcome = run_with_deadline(
        deadline_after(Instant::now(), Duration::from_millis(50)),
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

    let outcome = run_with_deadline(
        deadline_after(Instant::now(), Duration::from_millis(50)),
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
fn an_aborted_preparing_worker_releases_and_never_mutates() {
    let control = OperationControl::new();
    assert_eq!(
        control.abort_or_retain(),
        TimeoutAction::Release,
        "a worker outside any mutation must be safely abandoned on timeout"
    );
    let mut ran = false;
    let result = control.run_mutation(|| {
        ran = true;
        7
    });
    assert!(
        result.is_none() && !ran,
        "an aborted worker must refuse the mutation closure without invoking it"
    );
    assert!(
        control.run_mutation(|| 1).is_none(),
        "a second mutation attempt after the timeout must also be refused"
    );
}

#[test]
fn an_in_flight_mutation_retains_the_lease_until_it_returns() {
    let control = Arc::new(OperationControl::new());
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let worker_control = Arc::clone(&control);
    let worker_entered = Arc::clone(&entered);
    let worker_release = Arc::clone(&release);
    let worker = std::thread::spawn(move || {
        worker_control.run_mutation(|| {
            let _arrived = worker_entered.wait();
            let _released = worker_release.wait();
            11
        })
    });
    let _worker_in_mutation = entered.wait();
    assert_eq!(
        control.abort_or_retain(),
        TimeoutAction::Retain,
        "a timeout while the mutation closure is running must retain the lease"
    );
    assert_eq!(
        control.abort_or_retain(),
        TimeoutAction::Retain,
        "a repeated timeout while the same mutation is still running must also retain"
    );
    let _finish = release.wait();
    assert_eq!(
        worker.join().expect("the mutation worker must finish"),
        Some(11),
        "an in-flight mutation must still return its result"
    );
    assert_eq!(
        control.abort_or_retain(),
        TimeoutAction::Release,
        "a later timeout after the mutation returns observes no running closure"
    );
    assert!(
        control.run_mutation(|| 1).is_none(),
        "the first timeout remains recorded, so no later mutation may start"
    );
}

#[test]
fn a_completed_mutation_reports_release_after_its_worker_returns() {
    let control = OperationControl::new();
    assert_eq!(
        control.run_mutation(|| 5),
        Some(5),
        "a mutation must run exactly once while the worker is not aborted"
    );
    assert_eq!(
        control.abort_or_retain(),
        TimeoutAction::Release,
        "a completed mutation must not be reported as retaining on a later timeout"
    );
}

#[test]
fn a_worker_error_is_returned_unchanged() {
    let outcome = run_with_deadline(
        deadline_after(Instant::now(), Duration::from_secs(5)),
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
fn a_cancellation_checker_reports_abort_and_deadline_expiry() {
    let control = Arc::new(OperationControl::new());
    let future = Instant::now() + Duration::from_secs(30);
    let live = super::AbortCheck::new(Arc::clone(&control), future);
    assert!(
        !live.is_cancelled(),
        "a worker before its deadline must not be reported as cancelled"
    );
    let expired = super::AbortCheck::new(Arc::clone(&control), Instant::now());
    assert!(
        expired.is_cancelled(),
        "a worker at or past its deadline must be reported as cancelled"
    );
    assert_eq!(
        control.abort_or_retain(),
        TimeoutAction::Release,
        "aborting an idle worker must allow the caller to release the lease"
    );
    assert!(
        live.is_cancelled(),
        "a worker aborted by its caller must be reported as cancelled before its deadline"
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
