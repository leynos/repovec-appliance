//! Child waiting, timeout, and process-group termination for credential commands.
//!
//! The runner waits against one absolute deadline while pumping the child's
//! streams. Keeping process-group termination and bounded reaping here makes
//! the spawn and stream sequence easy to read, and ensures both Unix and
//! portable waits share the same expiry and kill path.

use std::{
    io,
    process::Child,
    thread,
    time::{Duration, Instant},
};

use super::streams::{POLL_INTERVAL, Streams};

/// Time allowed to reap a killed child before handing it to a detached reaper.
const REAP_ALLOWANCE: Duration = Duration::from_secs(2);

/// Why a running child is being stopped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum StopReason {
    /// The deadline expired before the child exited.
    Timeout,
    /// Standard output exceeded its cap.
    Overflow,
    /// A child reported as exited failed to reap directly.
    Cleanup,
}

impl StopReason {
    /// Reports whether the stop reports a deadline timeout.
    const fn is_timed_out(self) -> bool { matches!(self, Self::Timeout) }
}

/// The child's exit outcome.
#[derive(Clone, Copy, Debug)]
pub(super) struct ChildOutcome {
    /// Exit code, or `None` when terminated by a signal or left unreaped.
    pub(super) status: Option<i32>,
    /// Whether the deadline expired before the child exited.
    pub(super) timed_out: bool,
    /// Whether the child was reaped within the allowance.
    pub(super) reaped: bool,
    /// Whether standard output was still open when the runner terminated.
    pub(super) interrupted_stdout: bool,
}

/// Test-only seams for gated deadline tests.
#[cfg(test)]
pub(super) struct TestSeams<'a> {
    /// Runs just before the child's exit state is observed.
    pub(super) gate: Option<&'a (dyn Fn() + Send + Sync)>,
    /// Runs just before the child's streams are opened.
    pub(super) stream_setup: Option<&'a (dyn Fn() + Send + Sync)>,
}

/// Deadline and cancellation state shared by one child wait.
pub(super) struct WaitContext<'a> {
    /// Absolute deadline for the wait.
    deadline: Instant,
    /// Optional cancellation predicate checked while waiting.
    cancelled: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
    /// Test-only gate run just before the child's exit state is observed.
    #[cfg(test)]
    gate: Option<&'a (dyn Fn() + Send + Sync)>,
    /// Test-only hook run just before the child's streams are opened.
    #[cfg(test)]
    stream_setup: Option<&'a (dyn Fn() + Send + Sync)>,
    /// Test-only clock reading, overriding the system clock when present.
    clock: Option<&'a (dyn Fn() -> Instant + Send + Sync)>,
}

impl<'a> WaitContext<'a> {
    /// Creates the wait state for one invocation.
    pub(super) const fn new(
        deadline: Instant,
        cancelled: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
    ) -> Self {
        Self {
            deadline,
            cancelled,
            #[cfg(test)]
            gate: None,
            #[cfg(test)]
            stream_setup: None,
            clock: None,
        }
    }

    /// Creates wait state with a test clock and explicit test seams.
    #[cfg(test)]
    pub(super) const fn with_test_seams(
        deadline: Instant,
        cancelled: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
        clock: &'a (dyn Fn() -> Instant + Send + Sync),
        seams: &TestSeams<'a>,
    ) -> Self {
        Self {
            deadline,
            cancelled,
            gate: seams.gate,
            stream_setup: seams.stream_setup,
            clock: Some(clock),
        }
    }

    /// Returns the current instant from the test clock seam or the system clock.
    fn now(&self) -> Instant { self.clock.map_or_else(Instant::now, |clock| clock()) }

    /// Runs the test gate, when present, before the child exit is observed.
    #[cfg(test)]
    fn observe_exit(&self) {
        if let Some(gate) = self.gate {
            gate();
        }
    }

    /// Runs the test hook, when present, before the child's streams are opened.
    #[cfg(test)]
    pub(super) fn observe_stream_setup(&self) {
        if let Some(hook) = self.stream_setup {
            hook();
        }
    }

    /// Reports whether the wait must stop because the invocation expired.
    pub(super) fn is_expired(&self) -> bool {
        let aborted = self.cancelled.is_some_and(|check| check());
        aborted || self.now() >= self.deadline
    }

    /// Reports whether a completion observed now counts as a deadline timeout.
    fn completion_timed_out(&self, outputs_complete: bool) -> bool {
        if self.is_expired() {
            return true;
        }
        !outputs_complete && self.now() >= self.deadline
    }

    /// Exposes the wait deadline to the stream grace period.
    const fn deadline(&self) -> Instant { self.deadline }
}

/// Evidence that the direct child has exited.
#[derive(Clone, Copy)]
struct ExitedChild {
    /// Process identifier of the child on Unix.
    #[cfg(unix)]
    pid: u32,
    /// Exit status already reaped by the portable fallback.
    #[cfg(not(unix))]
    status: std::process::ExitStatus,
}

/// Waits for the child by the wait deadline without reaping it early on Unix.
///
/// Expiry and cancellation are checked before each poll and again before the
/// exit is accepted, so completion first observed at or after the deadline is
/// reported as a timeout rather than a successful command.
pub(super) fn wait_for_child(
    mut child: Child,
    streams: &mut Streams,
    pid: u32,
    wait: &WaitContext<'_>,
) -> io::Result<ChildOutcome> {
    loop {
        if wait.is_expired() {
            return stop_interrupted(child, streams, StopReason::Timeout);
        }
        let progressed = streams.pump();
        if streams.stdout_overflowed() {
            return stop_interrupted(child, streams, StopReason::Overflow);
        }
        if wait.is_expired() {
            return stop_interrupted(child, streams, StopReason::Timeout);
        }
        #[cfg(test)]
        wait.observe_exit();
        match check_child_exit(&mut child, pid) {
            Ok(Some(exited)) => return finish_exited_child(child, streams, exited, wait),
            Ok(None) => {}
            Err(error) => {
                let _ignored = kill_and_reap(child, StopReason::Cleanup);
                return Err(error);
            }
        }
        if !progressed {
            thread::sleep(POLL_INTERVAL);
        }
    }
}

/// Checks whether the child has exited without reaping it on Unix.
#[cfg(unix)]
fn check_child_exit(_child: &mut Child, pid: u32) -> io::Result<Option<ExitedChild>> {
    if child_exited_unreaped(pid)? {
        Ok(Some(ExitedChild { pid }))
    } else {
        Ok(None)
    }
}

/// Checks whether the child has exited using the portable fallback.
#[cfg(not(unix))]
fn check_child_exit(child: &mut Child, _pid: u32) -> io::Result<Option<ExitedChild>> {
    Ok(child.try_wait()?.map(|status| ExitedChild { status }))
}

/// Finishes a child that has exited, rejecting a completion observed late.
fn finish_exited_child(
    child: Child,
    streams: &mut Streams,
    exited: ExitedChild,
    wait: &WaitContext<'_>,
) -> io::Result<ChildOutcome> {
    streams.close_stdin();
    let outputs_complete = streams.wait_for_grace(wait.deadline());
    let interrupted_stdout = streams.stdout_open();
    let timed_out = wait.completion_timed_out(outputs_complete);
    #[cfg(unix)]
    {
        let drain = DrainStatus {
            outputs_complete,
            stdout_overflowed: streams.stdout_overflowed(),
            timed_out,
        };
        if drain.needs_termination() {
            terminate_process_group(exited.pid);
        }
        let mut outcome = reap_exited_child(child, interrupted_stdout)?;
        outcome.timed_out = timed_out;
        Ok(outcome)
    }
    #[cfg(not(unix))]
    {
        let _ = child;
        Ok(ChildOutcome {
            status: exited.status.code(),
            timed_out,
            reaped: true,
            interrupted_stdout: !outputs_complete && interrupted_stdout,
        })
    }
}

/// Facts about a finished child's output drain on Unix.
#[cfg(unix)]
struct DrainStatus {
    /// Whether both output readers reached EOF within the grace period.
    outputs_complete: bool,
    /// Whether standard output exceeded its cap.
    stdout_overflowed: bool,
    /// Whether the deadline expired before completion was accepted.
    timed_out: bool,
}

#[cfg(unix)]
impl DrainStatus {
    /// Reports whether the finished child's process group must be terminated.
    const fn needs_termination(&self) -> bool {
        if self.timed_out || self.stdout_overflowed {
            return true;
        }
        !self.outputs_complete
    }
}

/// Kills the child's process tree and records whether stdout was interrupted.
pub(super) fn stop_interrupted(
    child: Child,
    streams: &mut Streams,
    reason: StopReason,
) -> io::Result<ChildOutcome> {
    let mut outcome = kill_and_reap(child, reason)?;
    outcome.interrupted_stdout = streams.stdout_open();
    Ok(outcome)
}

/// Reaps a child already known to have exited without signalling its group.
#[cfg(unix)]
fn reap_exited_child(mut child: Child, interrupted_stdout: bool) -> io::Result<ChildOutcome> {
    match child.try_wait() {
        Ok(Some(status)) => Ok(ChildOutcome {
            status: status.code(),
            timed_out: false,
            reaped: true,
            interrupted_stdout,
        }),
        Ok(None) => {
            let mut outcome = kill_and_reap(child, StopReason::Cleanup)?;
            outcome.interrupted_stdout = interrupted_stdout;
            Ok(outcome)
        }
        Err(error) => {
            let _ignored = kill_and_reap(child, StopReason::Cleanup);
            Err(error)
        }
    }
}

/// Kills the child and its process group, then reaps it within the allowance
/// or detaches the wait.
pub(super) fn kill_and_reap(mut child: Child, reason: StopReason) -> io::Result<ChildOutcome> {
    let pid = child.id();
    terminate_process_group(pid);
    let _ignored = child.kill();
    let deadline = Instant::now() + REAP_ALLOWANCE;
    let timed_out = reason.is_timed_out();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(ChildOutcome {
                status: status.code(),
                timed_out,
                reaped: true,
                interrupted_stdout: false,
            });
        }
        if Instant::now() >= deadline {
            let _reaper = thread::spawn(move || {
                drop(child.wait());
            });
            return Ok(ChildOutcome {
                status: None,
                timed_out,
                reaped: false,
                interrupted_stdout: false,
            });
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// Reports whether the direct child has exited without reaping it.
#[cfg(unix)]
pub(super) fn child_exited_unreaped(pid: u32) -> io::Result<bool> {
    let Some(child_pid) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        return Ok(false);
    };
    let options = rustix::process::WaitIdOptions::EXITED
        | rustix::process::WaitIdOptions::NOHANG
        | rustix::process::WaitIdOptions::NOWAIT;
    let status = rustix::process::waitid(rustix::process::WaitId::Pid(child_pid), options)
        .map_err(io::Error::from)?;
    Ok(status.is_some())
}

/// Sends `SIGKILL` to the child's process group on Unix.
///
/// The child is spawned as its own group leader, and callers invoke this only
/// while the direct child is unreaped, so the group identifier still belongs
/// to the child's tree. This reaches descendants that would otherwise keep
/// the output pipes open.
fn terminate_process_group(pid: u32) {
    #[cfg(unix)]
    {
        if let Ok(raw) = i32::try_from(pid)
            && let Some(group) = rustix::process::Pid::from_raw(raw)
        {
            let _ignored =
                rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}
