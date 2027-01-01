//! Gated regression tests for the command runner's deadline boundaries.
//!
//! Each test pauses a real runner at one boundary (the spawn step or the exit
//! observation) behind a gate, advances a controllable clock past the deadline
//! only after the runner reaches that gate, and then releases the gate, so the
//! test never depends on scheduling timing.

use std::{
    process::Child,
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use camino::Utf8Path;

use super::super::{CommandInvocation, streams::Streams};
use crate::github_token_store::StdoutCapture;

/// How long the pre-drain setup may take before the test fails.
const SETUP_BOUND: Duration = Duration::from_secs(5);

/// Kills and reaps a child when the test unwinds before handing it to the wait.
struct ChildGuard {
    child: Option<Child>,
}

impl ChildGuard {
    /// Takes ownership of a spawned child.
    const fn new(child: Child) -> Self { Self { child: Some(child) } }

    /// Borrows the child for setup steps that do not consume the handle.
    fn child_mut(&mut self) -> &mut Child {
        self.child
            .as_mut()
            .expect("the guarded child is present until take")
    }

    /// Hands the child to the wait step.
    fn take(&mut self) -> Child {
        self.child
            .take()
            .expect("the guarded child is taken exactly once")
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _kill = child.kill();
            let _wait = child.wait();
        }
    }
}

/// Drains a child that must exit with its output closed within `SETUP_BOUND`.
fn drain_exited_child(child: &mut Child, streams: &mut Streams) -> bool {
    let pid = child.id();
    let setup_deadline = Instant::now() + SETUP_BOUND;
    while Instant::now() < setup_deadline {
        let _progressed = streams.pump();
        if super::super::wait::child_exited_unreaped(pid)
            .expect("the test must observe the child's exit")
            && !streams.outputs_open()
        {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    false
}

/// Virtual monotonic clock advanced explicitly by a gated test.
struct VirtualClock {
    base: Instant,
    offset: Arc<AtomicU64>,
}

impl VirtualClock {
    /// Starts the clock at the current instant with no offset.
    fn new() -> Self {
        Self {
            base: Instant::now(),
            offset: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Returns the deadline sixty seconds after the base instant.
    fn deadline(&self) -> Instant { self.base + Duration::from_secs(60) }

    /// Returns a clock reading closure for `WaitContext`.
    fn reader(&self) -> impl Fn() -> Instant + Send + Sync + 'static {
        let base = self.base;
        let offset = Arc::clone(&self.offset);
        move || base + Duration::from_millis(offset.load(Ordering::SeqCst))
    }

    /// Advances the clock past the deadline.
    fn advance_past_deadline(&self) { self.offset.store(120_000, Ordering::SeqCst); }
}

#[test]
fn completion_observed_after_the_deadline_is_reported_as_a_timeout() {
    // The child exits and drains its complete output before the deadline, but
    // the runner is gated just before it observes the exit until after the
    // deadline. Only the expiry check can reject that late completion.
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let mut guard = ChildGuard::new(
        super::super::spawn_child(Utf8Path::new("/bin/sh"), ["-c", "printf ok"])
            .expect("the test shell must spawn"),
    );
    let pid = guard.child_mut().id();
    let mut streams =
        Streams::spawn(guard.child_mut(), b"").expect("the test shell pipes must open");
    assert!(
        drain_exited_child(guard.child_mut(), &mut streams),
        "the test child must exit and close its outputs within {SETUP_BOUND:?}"
    );
    let clock = VirtualClock::new();
    let reader = clock.reader();
    let deadline = clock.deadline();
    let child = guard.take();
    let handle = thread::spawn(move || {
        let once = AtomicBool::new(false);
        let entered = Mutex::new(entered_tx);
        let release = Mutex::new(release_rx);
        let gate = move || {
            if !once.swap(true, Ordering::SeqCst) {
                let _sent = entered
                    .lock()
                    .expect("the exit-observation gate must acquire its entry lock")
                    .send(());
                let _released = release
                    .lock()
                    .expect("the exit-observation gate must acquire its release lock")
                    .recv();
            }
        };
        let wait =
            super::super::wait::WaitContext::with_test_seams(deadline, None, &reader, Some(&gate));
        let outcome = super::super::wait::wait_for_child(child, &mut streams, pid, &wait)
            .expect("the wait itself should not fail");
        let captured = streams.finish();
        (outcome, captured)
    });
    entered_rx
        .recv_timeout(SETUP_BOUND)
        .expect("the wait loop must reach the exit-observation gate");
    clock.advance_past_deadline();
    release_tx
        .send(())
        .expect("the test must release the exit-observation gate");
    let (outcome, captured) = handle.join().expect("the wait thread must not panic");

    assert!(
        outcome.timed_out,
        "an exit first observed after the deadline must report a timeout"
    );
    assert_eq!(
        captured.stdout.as_slice(),
        b"ok",
        "the child's output must still be captured for the timed-out report"
    );
}

#[test]
fn a_spawn_delayed_past_the_deadline_terminates_the_child() {
    // The runner is gated inside its spawn step and the controllable clock is
    // advanced past the deadline only after the gate is entered, so the
    // post-spawn expiry check is reached regardless of thread scheduling.
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let clock = VirtualClock::new();
    let reader = clock.reader();
    let deadline = clock.deadline();
    let handle = thread::spawn(move || {
        let wait = super::super::wait::WaitContext::with_test_seams(deadline, None, &reader, None);
        super::super::run_invocation_with_wait(
            CommandInvocation {
                command: Utf8Path::new("/bin/sh"),
                args: ["-c", "sleep 30"],
                stdin: b"",
                deadline,
                cancelled: None,
            },
            &wait,
            move |command, args| {
                entered_tx
                    .send(())
                    .expect("the test must receive the spawn gate signal");
                release_rx
                    .recv()
                    .expect("the test must release the spawn gate");
                super::super::spawn_child(command, args)
            },
        )
    });
    entered_rx
        .recv_timeout(SETUP_BOUND)
        .expect("the spawn step must reach the test gate");
    clock.advance_past_deadline();
    release_tx
        .send(())
        .expect("the test must release the spawn gate");
    let outcome = handle
        .join()
        .expect("the runner thread must not panic")
        .expect("the runner itself should not fail");

    assert!(
        outcome.timed_out,
        "a child spawned after the deadline must be reported as timed out"
    );
    assert!(
        outcome.reaped,
        "a child terminated after its late spawn should be reaped"
    );
    assert_eq!(
        outcome.status_code, None,
        "the terminated child must not report an exit code"
    );
    assert_eq!(
        outcome.stdout_capture,
        StdoutCapture::Incomplete,
        "a terminated late-spawned child must not report a complete capture"
    );
}
