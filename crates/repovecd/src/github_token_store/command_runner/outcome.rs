//! Command outcome construction for the credential command runner.
//!
//! These helpers keep the runner's timeout and capture mapping in one place,
//! so a skipped spawn, a late-spawned child, and a normal child share one
//! output shape.

use super::{CommandOutput, StdoutCapture, streams::Captured, wait::ChildOutcome};

/// Builds the timeout output for a command that was never spawned.
pub(super) const fn skipped_timeout() -> CommandOutput {
    timeout_output(None, false, Vec::new(), Vec::new())
}

/// Builds the timeout output for a child terminated after its spawn returned.
pub(super) fn late_spawn_timeout(outcome: ChildOutcome, captured: Captured) -> CommandOutput {
    timeout_output(
        outcome.status,
        outcome.reaped,
        captured.stderr,
        captured.stdout,
    )
}

/// Builds a timeout output with the supplied status, reap state, and streams.
const fn timeout_output(
    status: Option<i32>,
    reaped: bool,
    stderr: Vec<u8>,
    stdout: Vec<u8>,
) -> CommandOutput {
    CommandOutput {
        status_code: status,
        stderr,
        stdout,
        timed_out: true,
        reaped,
        stdout_capture: StdoutCapture::Incomplete,
    }
}

/// Builds the final command output from a child outcome and captured streams.
pub(super) fn capture_output(outcome: ChildOutcome, captured: Captured) -> CommandOutput {
    let stdout_capture = if captured.stdout_overflow {
        StdoutCapture::Overflow
    } else if outcome.interrupted_stdout {
        // A writer interrupted while stdout was still open may have lost a
        // suffix, so its captured prefix is never reported as complete.
        StdoutCapture::Incomplete
    } else {
        StdoutCapture::Complete
    };
    CommandOutput {
        status_code: outcome.status,
        stderr: captured.stderr,
        stdout: captured.stdout,
        timed_out: outcome.timed_out,
        reaped: outcome.reaped,
        stdout_capture,
    }
}
