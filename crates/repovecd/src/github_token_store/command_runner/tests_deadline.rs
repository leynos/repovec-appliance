//! Gated regression tests for the command runner's exit-observation deadline.
//!
//! The gate pauses the wait loop just before it observes an already-exited
//! child, letting the test advance past the deadline before the exit is
//! accepted.

use std::{
    process::Child,
    thread,
    time::{Duration, Instant},
};

use camino::Utf8Path;

use super::super::streams::Streams;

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

#[test]
fn completion_observed_after_the_deadline_is_reported_as_a_timeout() {
    // The child exits and drains its complete output before the deadline, but
    // the runner is gated just before it observes the exit until after the
    // deadline. Only the expiry check can reject that late completion.
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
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
    let base = Instant::now();
    let offset = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let clock_offset = std::sync::Arc::clone(&offset);
    let clock = move || {
        base + Duration::from_millis(clock_offset.load(std::sync::atomic::Ordering::SeqCst))
    };
    let deadline = base + Duration::from_secs(60);
    let child = guard.take();
    let handle = thread::spawn(move || {
        let once = std::sync::atomic::AtomicBool::new(false);
        let entered = std::sync::Mutex::new(entered_tx);
        let release = std::sync::Mutex::new(release_rx);
        let gate = move || {
            if !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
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
            super::super::wait::WaitContext::with_gate_and_clock(deadline, None, &gate, &clock);
        let outcome = super::super::wait::wait_for_child(child, &mut streams, pid, &wait)
            .expect("the wait itself should not fail");
        let captured = streams.finish();
        (outcome, captured)
    });
    entered_rx
        .recv_timeout(SETUP_BOUND)
        .expect("the wait loop must reach the exit-observation gate");
    offset.store(120_000, std::sync::atomic::Ordering::SeqCst);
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
