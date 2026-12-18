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
    let outcome = SystemCommandRunner.run(CommandInvocation {
        command: Utf8Path::new("/bin/sh"),
        args: ["-c", script],
        stdin,
        timeout,
    });
    (started.elapsed(), outcome)
}

/// Returns a payload larger than a typical pipe buffer.
fn large_payload() -> Vec<u8> { vec![b'x'; 1024 * 1024] }

#[test]
fn a_command_that_never_exits_is_killed_and_reaped() {
    let (elapsed, outcome) = run_shell("sleep 30", b"", Duration::from_millis(150));

    let output = outcome.expect("the runner itself should not fail");
    assert!(
        output.timed_out,
        "a command that outlives its deadline must report a timeout"
    );
    assert!(
        output.reaped,
        "a command killed at its deadline should be reaped within the allowance"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "the bounded wait should return promptly, took {elapsed:?}"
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
    assert_eq!(
        output.stdout_capture,
        StdoutCapture::Overflow,
        "a flooding command must report the output cap"
    );
    assert!(
        output.stdout.len() <= MAX_STDOUT_BYTES,
        "the kept output must respect the cap, kept {} bytes",
        output.stdout.len()
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "overflow should stop the child before the deadline, took {elapsed:?}"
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
    assert!(
        !output.timed_out,
        "a noisy but exiting child must not report a timeout"
    );
    assert_eq!(
        output.stderr.len(),
        MAX_STDERR_BYTES,
        "standard error must retain exactly its capped prefix"
    );
    assert!(
        output.stderr.iter().all(|byte| *byte == b'e'),
        "the retained standard-error prefix must come from the stream start"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "draining a noisy stream should finish promptly, took {elapsed:?}"
    );
}

#[test]
fn a_successful_command_returns_its_captured_output() {
    let (elapsed, outcome) = run_shell("cat", b"hello", Duration::from_secs(10));

    let output = outcome.expect("the runner itself should not fail");
    assert_eq!(output.status_code, Some(0), "cat should exit successfully");
    assert_eq!(
        output.stdout.as_slice(),
        b"hello",
        "standard output should round-trip unchanged"
    );
    assert!(
        !output.timed_out,
        "a fast command must not report a timeout"
    );
    assert_eq!(
        output.stdout_capture,
        StdoutCapture::Complete,
        "a small response must complete its standard-output capture"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "a fast command should finish promptly, took {elapsed:?}"
    );
}

#[test]
fn a_timed_out_command_tree_releases_its_output_readers() {
    // The shell waits for its child while both inherit the output pipe. Only
    // killing the whole process group closes the pipe and releases the reader.
    let (elapsed, outcome) = run_shell("sleep 30 & wait", b"", Duration::from_millis(150));

    let output = outcome.expect("the runner itself should not fail");
    assert!(
        output.timed_out,
        "a command tree that outlives its deadline must report a timeout"
    );
    assert_eq!(
        output.stdout_capture,
        StdoutCapture::Complete,
        "the killed process tree must release the output pipe reader"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "terminating the process group must stay within the bound, took {elapsed:?}"
    );
}
