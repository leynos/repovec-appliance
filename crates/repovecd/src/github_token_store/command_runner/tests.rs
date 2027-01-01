//! Bounded-process tests for the credential command runner.
//!
//! Each test starts a real `/bin/sh` child, so the behaviour under test is the
//! process contract rather than a mock: a stalled child must be killed and
//! reaped, a flooding child must stop at its cap, and a stalled reader must not
//! deadlock the caller. The assertions bound the elapsed time generously; the
//! runner's own deadline is the small value supplied to it.

use std::{
    io,
    time::{Duration, Instant},
};

use camino::Utf8Path;
#[cfg(target_os = "linux")]
use cleanup::{ProcessGuard, parse_pid, wait_for_process_exit};

use super::{
    CommandInvocation,
    streams::{MAX_STDERR_BYTES, MAX_STDOUT_BYTES},
};
use crate::github_token_store::{CommandOutput, CommandRunner, StdoutCapture, SystemCommandRunner};

/// Runs one shell script and returns its elapsed time and outcome.
fn run_shell(
    script: &str,
    stdin: &[u8],
    timeout: Duration,
) -> (Duration, Result<CommandOutput, io::Error>) {
    let started = Instant::now();
    let deadline = started
        .checked_add(timeout)
        .unwrap_or_else(|| started + Duration::from_hours(24));
    let outcome = SystemCommandRunner.run(CommandInvocation {
        command: Utf8Path::new("/bin/sh"),
        args: ["-c", script],
        stdin,
        deadline,
        cancelled: None,
    });
    (started.elapsed(), outcome)
}

/// Returns a payload larger than a typical pipe buffer.
fn large_payload() -> Vec<u8> { vec![b'x'; 1024 * 1024] }

/// Asserts a deadline-terminated command was reaped with incomplete output.
fn assert_timed_out_and_reaped(output: &CommandOutput) {
    assert!(
        output.timed_out,
        "a command that outlives its deadline must report a timeout"
    );
    assert!(
        output.reaped,
        "a command killed at its deadline should be reaped within the allowance"
    );
    assert_eq!(
        output.stdout_capture,
        StdoutCapture::Incomplete,
        "a timed-out command must not report a complete capture"
    );
}

/// Asserts a flooding command stopped at the output cap and was reaped.
fn assert_overflow_capped(output: &CommandOutput) {
    assert_eq!(
        output.stdout_capture,
        StdoutCapture::Overflow,
        "a flooding command must report the output cap"
    );
    assert!(
        output.reaped,
        "an overflowing command should be reaped within the allowance"
    );
    assert!(
        output.stdout.len() <= MAX_STDOUT_BYTES,
        "the kept output must respect the cap, kept {} bytes",
        output.stdout.len()
    );
}

/// Asserts a command exited successfully without timing out.
fn assert_clean_exit(output: &CommandOutput) {
    assert_eq!(
        output.status_code,
        Some(0),
        "a clean command must report a successful exit code"
    );
    assert!(
        !output.timed_out,
        "a clean command must not report a timeout"
    );
}

/// Asserts standard error kept exactly its capped leading prefix.
fn assert_stderr_capped(output: &CommandOutput) {
    assert_eq!(
        output.stderr.len(),
        MAX_STDERR_BYTES,
        "standard error must retain exactly its capped prefix"
    );
    assert!(
        output.stderr.iter().all(|byte| *byte == b'e'),
        "the retained standard-error prefix must come from the stream start"
    );
}

/// Asserts a command's bounded wait completed within `limit`.
fn assert_within(elapsed: Duration, limit: Duration, outcome: &str) {
    assert!(
        elapsed < limit,
        "{outcome} must finish within {limit:?}, took {elapsed:?}"
    );
}

/// Runs `script` until its deadline and asserts bounded termination.
fn assert_deadline_terminates(script: &str, timeout: Duration, outcome_label: &str) {
    let (elapsed, outcome) = run_shell(script, b"", timeout);
    let output = outcome.expect("the runner itself should not fail");
    assert_timed_out_and_reaped(&output);
    assert_within(elapsed, Duration::from_secs(3), outcome_label);
}

#[test]
fn a_command_that_never_exits_is_killed_and_reaped() {
    assert_deadline_terminates(
        "sleep 30",
        Duration::from_millis(150),
        "a command killed at its deadline",
    );
}

#[test]
fn a_command_that_floods_standard_output_is_stopped_at_the_cap() {
    let (elapsed, outcome) = run_shell(
        "while true; do printf 'xxxxxxxxxxxxxxxx'; done",
        b"",
        Duration::from_secs(10),
    );

    let output = outcome.expect("the runner itself should not fail");
    assert_overflow_capped(&output);
    assert_within(
        elapsed,
        Duration::from_secs(5),
        "a command stopped at its output cap",
    );
}

#[test]
fn a_command_that_ignores_standard_input_cannot_deadlock() {
    let payload = large_payload();
    let (elapsed, outcome) = run_shell("sleep 0.2", &payload, Duration::from_secs(10));

    let output = outcome.expect("the runner itself should not fail");
    assert!(
        !output.timed_out,
        "a child that exits without reading its input must not report a timeout"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "writing a large payload to an absent reader must not deadlock, took {elapsed:?}"
    );
}

#[test]
fn a_large_payload_with_a_stalled_child_times_out() {
    let payload = large_payload();
    let (elapsed, outcome) = run_shell("sleep 30", &payload, Duration::from_millis(150));

    let output = outcome.expect("the runner itself should not fail");
    assert!(
        output.timed_out,
        "a stalled child with a full pipe must hit the deadline"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "the caller must regain control after the deadline, took {elapsed:?}"
    );
}

#[test]
fn standard_error_is_capped_and_drained() {
    let (elapsed, outcome) = run_shell(
        "i=0; while [ $i -lt 20000 ]; do printf 'e' >&2; i=$((i+1)); done",
        b"",
        Duration::from_secs(10),
    );

    let output = outcome.expect("the runner itself should not fail");
    assert_clean_exit(&output);
    assert_stderr_capped(&output);
    assert_within(elapsed, Duration::from_secs(5), "draining a noisy stream");
}

#[test]
fn a_successful_command_returns_its_captured_output() {
    let (elapsed, outcome) = run_shell("cat", b"hello", Duration::from_secs(10));

    let output = outcome.expect("the runner itself should not fail");
    assert_clean_exit(&output);
    assert_eq!(
        output.stdout.as_slice(),
        b"hello",
        "standard output should round-trip unchanged"
    );
    assert_eq!(
        output.stdout_capture,
        StdoutCapture::Complete,
        "a small response must complete its standard-output capture"
    );
    assert_within(elapsed, Duration::from_secs(5), "a fast command");
}

#[test]
fn completion_observed_after_the_deadline_is_reported_as_a_timeout() {
    // The child exits and drains its complete output before the deadline, but
    // the runner is gated just before it observes the exit until after the
    // deadline. Only the expiry check can reject that late completion.
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut child = super::spawn_child(Utf8Path::new("/bin/sh"), ["-c", "printf ok"])
        .expect("the test shell must spawn");
    let pid = child.id();
    let mut streams =
        super::streams::Streams::spawn(&mut child, b"").expect("the test shell pipes must open");
    let exited = loop {
        let _progressed = streams.pump();
        if super::wait::child_exited_unreaped(pid).expect("the test must observe the child's exit")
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
        let wait = super::wait::WaitContext::with_gate(deadline, None, &gate);
        let outcome = super::wait::wait_for_child(child, &mut streams, pid, &wait)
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

#[test]
fn a_spawn_delayed_past_the_deadline_terminates_the_child() {
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let deadline = Instant::now() + Duration::from_millis(50);
    let handle = std::thread::spawn(move || {
        super::run_invocation(
            CommandInvocation {
                command: Utf8Path::new("/bin/sh"),
                args: ["-c", "sleep 30"],
                stdin: b"",
                deadline,
                cancelled: None,
            },
            move |command, args| {
                entered_tx
                    .send(())
                    .expect("the test must receive the spawn gate signal");
                release_rx
                    .recv()
                    .expect("the test must release the spawn gate");
                super::spawn_child(command, args)
            },
        )
    });
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("the spawn step must reach the test gate");
    std::thread::sleep(Duration::from_millis(100));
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

#[test]
fn a_cancelled_invocation_does_not_spawn_a_child() {
    let spawned = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let spawned_flag = std::sync::Arc::clone(&spawned);
    let cancelled = || true;
    let outcome = super::run_invocation(
        CommandInvocation {
            command: Utf8Path::new("/bin/sh"),
            args: ["-c", "true"],
            stdin: b"",
            deadline: Instant::now() + Duration::from_secs(5),
            cancelled: Some(&cancelled),
        },
        move |_, _| {
            spawned_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            Err(io::Error::other("the cancelled invocation must not spawn"))
        },
    )
    .expect("a cancelled invocation is a timeout, not a runner error");

    assert!(
        !spawned.load(std::sync::atomic::Ordering::SeqCst),
        "a cancelled invocation must not invoke the spawn step"
    );
    assert!(
        outcome.timed_out,
        "a cancelled invocation must report a timeout"
    );
    assert!(
        !outcome.reaped,
        "a command that never spawned has nothing to reap"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_timed_out_command_tree_releases_its_output_readers() {
    // The shell waits for its child while both inherit the output pipe. Only
    // killing the whole process group closes the pipe and releases the reader.
    let script = "sleep 30 & child=$!; printf '%s\\n' \"$child\"; wait";
    let (elapsed, outcome) = run_shell(script, b"", Duration::from_millis(150));

    let output = outcome.expect("the runner itself should not fail");
    let pid = parse_pid(&output.stdout).expect("the script must print its descendant pid");
    let _guard = ProcessGuard::for_pid(pid);
    assert_timed_out_and_reaped(&output);
    assert_within(
        elapsed,
        Duration::from_secs(3),
        "terminating the process group",
    );
    assert!(
        wait_for_process_exit(pid, Duration::from_secs(1)),
        "a timed-out process group must terminate its descendant"
    );
}

#[test]
fn output_drain_after_exit_reports_a_deadline_timeout() {
    assert_deadline_terminates(
        "sleep 0.2 & exit 0",
        Duration::from_millis(50),
        "a deadline-bounded output drain",
    );
}

#[cfg(target_os = "linux")]
#[path = "tests_cleanup.rs"]
mod cleanup;
