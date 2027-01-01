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

/// Deadline and cancellation state shared by one child wait.
pub(super) struct WaitContext<'a> {
    /// Absolute deadline for the wait.
    deadline: Instant,
    /// Optional cancellation predicate checked while waiting.
    cancelled: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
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
        }
    }

    /// Reports whether the wait must stop because the invocation expired.
    pub(super) fn is_expired(&self) -> bool { is_expired(self.deadline, self.cancelled) }
}

/// Reports whether the invocation is cancelled or its deadline has passed.
fn is_expired(deadline: Instant, cancelled: Option<&(dyn Fn() -> bool + Send + Sync)>) -> bool {
    let aborted = cancelled.is_some_and(|check| check());
    aborted || Instant::now() >= deadline
}

/// Waits for the child by the wait deadline on Unix without reaping it early.
#[cfg(unix)]
pub(super) fn wait_for_child(
    child: Child,
    streams: &mut Streams,
    pid: u32,
    wait: &WaitContext<'_>,
) -> io::Result<ChildOutcome> {
    loop {
        let progressed = streams.pump();
        if streams.stdout_overflowed() {
            return stop_interrupted(child, streams, false);
        }
        match child_exited_unreaped(pid) {
            Ok(true) => return finish_exited_child(child, streams, pid, wait.deadline),
            Ok(false) => {}
            Err(error) => {
                let _ignored = kill_and_reap(child, false);
                return Err(error);
            }
        }
        if wait.is_expired() {
            return stop_interrupted(child, streams, true);
        }
        if !progressed {
            thread::sleep(POLL_INTERVAL);
        }
    }
}

/// Kills the child's process tree and records whether stdout was interrupted.
pub(super) fn stop_interrupted(
    child: Child,
    streams: &mut Streams,
    timed_out: bool,
) -> io::Result<ChildOutcome> {
    let mut outcome = kill_and_reap(child, timed_out)?;
    outcome.interrupted_stdout = streams.stdout_open();
    Ok(outcome)
}

/// Waits for the child by the wait deadline using the portable fallback.
#[cfg(not(unix))]
pub(super) fn wait_for_child(
    mut child: Child,
    streams: &mut Streams,
    _pid: u32,
    wait: &WaitContext<'_>,
) -> io::Result<ChildOutcome> {
    loop {
        let progressed = streams.pump();
        if streams.stdout_overflowed() {
            return stop_interrupted(child, streams, false);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let complete = streams.wait_for_grace(wait.deadline);
                let interrupted_stdout = streams.stdout_open();
                let timed_out = !complete && Instant::now() >= wait.deadline;
                streams.close_stdin();
                return Ok(ChildOutcome {
                    status: status.code(),
                    timed_out,
                    reaped: true,
                    interrupted_stdout: !complete && interrupted_stdout,
                });
            }
            Ok(None) => {}
            Err(error) => {
                let _ignored = kill_and_reap(child, false);
                return Err(error);
            }
        }
        if wait.is_expired() {
            return stop_interrupted(child, streams, true);
        }
        if !progressed {
            thread::sleep(POLL_INTERVAL);
        }
    }
}

/// Finishes a child that has exited but is still unreaped.
///
/// Keeping the direct child unreaped until after group termination keeps its
/// process-group identifier owned, so a reused identifier is never signalled.
#[cfg(unix)]
fn finish_exited_child(
    child: Child,
    streams: &mut Streams,
    pid: u32,
    deadline: Instant,
) -> io::Result<ChildOutcome> {
    streams.close_stdin();
    let outputs_complete = streams.wait_for_grace(deadline);
    let interrupted_stdout = streams.stdout_open();
    let timed_out = !outputs_complete && Instant::now() >= deadline;
    if streams.stdout_overflowed() || !outputs_complete {
        terminate_process_group(pid);
    }
    let mut outcome = reap_exited_child(child, interrupted_stdout)?;
    outcome.timed_out = timed_out;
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
            let mut outcome = kill_and_reap(child, false)?;
            outcome.interrupted_stdout = interrupted_stdout;
            Ok(outcome)
        }
        Err(error) => {
            let _ignored = kill_and_reap(child, false);
            Err(error)
        }
    }
}

/// Kills the child and its process group, then reaps it within the allowance
/// or detaches the wait.
pub(super) fn kill_and_reap(mut child: Child, timed_out: bool) -> io::Result<ChildOutcome> {
    let pid = child.id();
    terminate_process_group(pid);
    let _ignored = child.kill();
    let deadline = Instant::now() + REAP_ALLOWANCE;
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
fn child_exited_unreaped(pid: u32) -> io::Result<bool> {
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
