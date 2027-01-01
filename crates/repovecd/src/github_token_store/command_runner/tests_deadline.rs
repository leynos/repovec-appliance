//! Gated regression tests for the command runner's exit-observation deadline.
//!
//! The gate pauses the wait loop just before it observes an already-exited
//! child, letting the test advance past the deadline before the exit is
//! accepted.

use std::time::{Duration, Instant};

use camino::Utf8Path;

#[test]
fn completion_observed_after_the_deadline_is_reported_as_a_timeout() {
    // The child exits and drains its complete output before the deadline, but
    // the runner is gated just before it observes the exit until after the
    // deadline. Only the expiry check can reject that late completion.
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut child = super::super::spawn_child(Utf8Path::new("/bin/sh"), ["-c", "printf ok"])
        .expect("the test shell must spawn");
    let pid = child.id();
    let mut streams = super::super::streams::Streams::spawn(&mut child, b"")
        .expect("the test shell pipes must open");
    let exited = loop {
        let _progressed = streams.pump();
        if super::super::wait::child_exited_unreaped(pid)
            .expect("the test must observe the child's exit")
            && !streams.outputs_open()
        {
            break true;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(exited, "the test child must exit before the gate opens");
    let handle = std::thread::spawn(move || {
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
        let wait = super::super::wait::WaitContext::with_gate(deadline, None, &gate);
        let outcome = super::super::wait::wait_for_child(child, &mut streams, pid, &wait)
            .expect("the wait itself should not fail");
        let captured = streams.finish();
        (outcome, captured)
    });
    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the wait loop must reach the exit-observation gate");
    let sleep = Duration::from_millis(1200);
    std::thread::sleep(sleep);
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
