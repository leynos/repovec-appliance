//! Execute credential commands with bounded I/O and a deadline.
//!
//! `systemd-creds` is a credential transform: it reads the credential from
//! standard input and writes the transformed bytes to standard output. A child
//! that never exits, floods its output, or ignores its input must not hold the
//! credential lease indefinitely, and writing all of standard input before
//! reading any output deadlocks once the child's stdout pipe fills. Each stream
//! is therefore nonblocking and driven by one event loop, every wait is
//! bounded, and a killed child is reaped through the handle that owns it.

#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{
    ffi::OsStr,
    io,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use camino::Utf8Path;
use streams::{POLL_INTERVAL, Streams};

mod streams;

/// Command runner boundary for invoking `systemd-creds`.
pub trait CommandRunner {
    /// Error returned by the runner.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Runs a command and returns its bounded output.
    ///
    /// The absolute deadline covers spawning, writing standard input, draining
    /// both output streams, and reaping the child. The runner checks it, and
    /// the invocation's cancellation predicate, before spawning and again
    /// after spawning; a child that starts at or after the deadline is
    /// terminated. A timeout or an overflow is reported in the returned
    /// [`CommandOutput`], not as an error, so the credential transform can map
    /// it to its own typed failure. Only an I/O failure of the runner itself
    /// is returned as an error.
    ///
    /// # Errors
    ///
    /// Returns the runner error when the process cannot be started, written to,
    /// or waited on.
    fn run<I, S>(&self, invocation: CommandInvocation<'_, I>) -> Result<CommandOutput, Self::Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>;
}

/// One bounded command invocation.
pub struct CommandInvocation<'a, I> {
    /// Executable path.
    pub command: &'a Utf8Path,
    /// Arguments passed verbatim.
    pub args: I,
    /// Bytes written to standard input.
    pub stdin: &'a [u8],
    /// Absolute deadline covering spawn, input, output, and exit.
    pub deadline: Instant,
    /// Optional cancellation predicate checked before spawning and while
    /// waiting. A predicate that reports cancellation before the spawn prevents
    /// the child from starting.
    pub cancelled: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
}

/// How completely standard output was captured.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StdoutCapture {
    /// The reader reached EOF and captured every byte.
    Complete,
    /// The stream exceeded its cap; only the prefix was kept.
    Overflow,
    /// The reader did not reach EOF within the allowance; output may be partial.
    Incomplete,
}

/// Output returned by a command runner.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandOutput {
    /// Process exit code, or `None` if it was terminated by signal.
    pub status_code: Option<i32>,
    /// Captured standard error, capped and passed through redaction.
    pub stderr: Vec<u8>,
    /// Captured standard output.
    pub stdout: Vec<u8>,
    /// Whether the deadline expired before the child exited.
    pub timed_out: bool,
    /// Whether the child was reaped within the post-kill allowance.
    pub reaped: bool,
    /// State of the standard-output capture.
    ///
    /// A caller must not treat overflowed or partial output as a successful
    /// transform result.
    pub stdout_capture: StdoutCapture,
}

/// Production command runner backed by `std::process::Command`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemCommandRunner;

/// Time allowed to reap a killed child before handing it to a detached reaper.
const REAP_ALLOWANCE: Duration = Duration::from_secs(2);

/// The child's exit outcome.
struct ChildOutcome {
    /// Exit code, or `None` when terminated by a signal or left unreaped.
    status: Option<i32>,
    /// Whether the deadline expired before the child exited.
    timed_out: bool,
    /// Whether the child was reaped within the allowance.
    reaped: bool,
    /// Whether standard output was still open when the runner terminated.
    interrupted_stdout: bool,
}

impl CommandRunner for SystemCommandRunner {
    type Error = io::Error;

    fn run<I, S>(&self, invocation: CommandInvocation<'_, I>) -> Result<CommandOutput, Self::Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        run_invocation(invocation, spawn_child)
    }
}

/// Reports whether the invocation is cancelled or its deadline has passed.
fn is_expired(deadline: Instant, cancelled: Option<&(dyn Fn() -> bool + Send + Sync)>) -> bool {
    let aborted = cancelled.is_some_and(|check| check());
    aborted || Instant::now() >= deadline
}

/// Builds the timeout output for a command that was never spawned.
fn skipped_timeout_output() -> CommandOutput {
    CommandOutput {
        status_code: None,
        stderr: Vec::new(),
        stdout: Vec::new(),
        timed_out: true,
        reaped: false,
        stdout_capture: StdoutCapture::Incomplete,
    }
}

/// Builds the timeout output for a child terminated after its spawn returned.
fn timed_out_child_output(outcome: ChildOutcome) -> CommandOutput {
    CommandOutput {
        status_code: outcome.status,
        stderr: Vec::new(),
        stdout: Vec::new(),
        timed_out: true,
        reaped: outcome.reaped,
        stdout_capture: StdoutCapture::Incomplete,
    }
}

/// Builds the final command output from a child outcome and captured streams.
fn command_output(outcome: ChildOutcome, captured: streams::Captured) -> CommandOutput {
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

/// Runs one invocation with an injectable spawn step.
///
/// The deadline and cancellation state are checked before the spawn step and
/// again immediately after it returns, so a delayed spawn cannot start a
/// command past the deadline. The spawn step is a seam for a gated regression
/// test that blocks exactly at that boundary.
fn run_invocation<I, S>(
    invocation: CommandInvocation<'_, I>,
    spawn: impl FnOnce(&Utf8Path, I) -> io::Result<Child>,
) -> io::Result<CommandOutput>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let CommandInvocation {
        command,
        args,
        stdin,
        deadline,
        cancelled,
    } = invocation;
    if is_expired(deadline, cancelled) {
        return Ok(skipped_timeout_output());
    }
    let mut child = spawn(command, args)?;
    let process_group = child.id();
    if is_expired(deadline, cancelled) {
        let outcome = kill_and_reap(child, true)?;
        return Ok(timed_out_child_output(outcome));
    }
    let mut streams = match Streams::spawn(&mut child, stdin) {
        Ok(streams) => streams,
        Err(error) => {
            let _ignored = kill_and_reap(child, false);
            return Err(error);
        }
    };
    if is_expired(deadline, cancelled) {
        let outcome = match stop_interrupted(child, &mut streams, true) {
            Ok(outcome) => outcome,
            Err(error) => {
                let _captured = streams.finish();
                return Err(error);
            }
        };
        let captured = streams.finish();
        return Ok(command_output(outcome, captured));
    }
    let outcome = match wait_for_child(child, deadline, &mut streams, process_group, cancelled) {
        Ok(outcome) => outcome,
        Err(error) => {
            let _captured = streams.finish();
            return Err(error);
        }
    };
    let captured = streams.finish();
    Ok(command_output(outcome, captured))
}

/// Spawns a child with piped standard streams.
fn spawn_child<I, S>(command: &Utf8Path, args: I) -> io::Result<Child>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut process = Command::new(command.as_str());
    process
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        // A private process group lets a timeout or overflow terminate the
        // whole command tree, including any helper the command spawned.
        process.process_group(0);
    }
    process.spawn()
}

/// Waits for the child by `deadline` on Unix without reaping it early.
#[cfg(unix)]
fn wait_for_child(
    child: Child,
    deadline: Instant,
    streams: &mut Streams,
    pid: u32,
    cancelled: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> io::Result<ChildOutcome> {
    loop {
        let progressed = streams.pump();
        if streams.stdout_overflowed() {
            return stop_interrupted(child, streams, false);
        }
        match child_exited_unreaped(pid) {
            Ok(true) => return finish_exited_child(child, streams, pid, deadline),
            Ok(false) => {}
            Err(error) => {
                let _ignored = kill_and_reap(child, false);
                return Err(error);
            }
        }
        if is_expired(deadline, cancelled) {
            return stop_interrupted(child, streams, true);
        }
        if !progressed {
            thread::sleep(POLL_INTERVAL);
        }
    }
}

/// Kills the child's process tree and records whether stdout was interrupted.
fn stop_interrupted(
    child: Child,
    streams: &mut Streams,
    timed_out: bool,
) -> io::Result<ChildOutcome> {
    let mut outcome = kill_and_reap(child, timed_out)?;
    outcome.interrupted_stdout = streams.stdout_open();
    Ok(outcome)
}

/// Waits for the child by `deadline` using the portable fallback.
#[cfg(not(unix))]
fn wait_for_child(
    mut child: Child,
    deadline: Instant,
    streams: &mut Streams,
    _pid: u32,
    cancelled: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> io::Result<ChildOutcome> {
    loop {
        let progressed = streams.pump();
        if streams.stdout_overflowed() {
            return stop_interrupted(child, streams, false);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let complete = streams.wait_for_grace(deadline);
                let interrupted_stdout = streams.stdout_open();
                let timed_out = !complete && Instant::now() >= deadline;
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
        if is_expired(deadline, cancelled) {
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
fn kill_and_reap(mut child: Child, timed_out: bool) -> io::Result<ChildOutcome> {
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

#[cfg(test)]
mod tests;
