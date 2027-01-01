//! Execute credential commands with bounded I/O and a deadline.
//!
//! `systemd-creds` is a credential transform: it reads the credential from
//! standard input and writes the transformed bytes to standard output. A child
//! that never exits, floods its output, or ignores its input must not hold the
//! credential lease indefinitely, and writing all of standard input before
//! reading any output deadlocks once the child's stdout pipe fills. Each stream
//! is therefore nonblocking and driven by one event loop, every wait is
//! bounded, and a killed child is reaped through the handle that owns it,
//! within a bounded allowance after which the wait is detached and reported as
//! `reaped = false`.

#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{
    ffi::OsStr,
    io,
    process::{Child, Command, Stdio},
    time::Instant,
};

use camino::Utf8Path;
use streams::Streams;
use wait::{StopReason, WaitContext, kill_and_reap, stop_interrupted, wait_for_child};

mod outcome;
mod streams;
mod wait;

/// Command runner boundary for invoking `systemd-creds`.
pub trait CommandRunner {
    /// Error returned by the runner.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Runs a command and returns its bounded output.
    ///
    /// The absolute deadline covers spawning, writing standard input, draining
    /// both output streams, and reaping the child. The runner checks it, and
    /// the invocation's cancellation predicate, immediately before spawning
    /// and again immediately after spawning returns; a child whose spawn
    /// returns at or after the deadline is killed and its streams are not
    /// used, and the wait stops at the deadline. Termination reaps the child
    /// within the allowance or reports `reaped = false` and hands the wait to
    /// a detached reaper thread. The blocking `spawn` call itself is not
    /// preempted; a spawn delayed past the deadline is observed when it
    /// returns and its child is terminated then. A timeout or an overflow is
    /// reported in the returned [`CommandOutput`], not as an error, so the
    /// credential transform can map it to its own typed failure. Only an I/O
    /// failure of the runner itself is returned as an error.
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
    /// waiting. A predicate that reports cancellation at the pre-spawn check
    /// stops the child from starting; a `spawn` already in progress cannot be
    /// preempted and is terminated when it returns.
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

/// Runs one invocation with an injectable spawn step.
///
/// The deadline and cancellation state are checked before the spawn step and
/// again immediately after it returns, so a child whose spawn returns past the
/// deadline is killed and its streams are not used; termination reaps within
/// the allowance or reports `reaped = false`. The spawn step itself is a
/// blocking call that cannot be preempted in safe Rust; the seam lets a gated
/// regression test block at that boundary and assert the child is terminated
/// once spawn returns.
fn run_invocation<I, S>(
    invocation: CommandInvocation<'_, I>,
    spawn: impl FnOnce(&Utf8Path, I) -> io::Result<Child>,
) -> io::Result<CommandOutput>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let wait = WaitContext::new(invocation.deadline, invocation.cancelled);
    run_invocation_with_wait(invocation, &wait, spawn)
}

/// Runs one invocation against an explicit wait context.
///
/// The production path builds the context from the invocation's deadline and
/// cancellation predicate; the test seam supplies a virtual clock so expiry
/// can be advanced only after a gated boundary is entered.
fn run_invocation_with_wait<I, S>(
    invocation: CommandInvocation<'_, I>,
    wait: &WaitContext<'_>,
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
        ..
    } = invocation;
    if wait.is_expired() {
        return Ok(outcome::skipped_timeout());
    }
    let mut child = spawn(command, args)?;
    let process_group = child.id();
    if wait.is_expired() {
        let child_outcome = kill_and_reap(child, StopReason::Timeout)?;
        return Ok(outcome::late_spawn_timeout(
            child_outcome,
            streams::Captured::empty(),
        ));
    }
    #[cfg(test)]
    wait.observe_stream_setup();
    let mut streams = match Streams::spawn(&mut child, stdin) {
        Ok(streams) => streams,
        Err(error) => {
            let _ignored = kill_and_reap(child, StopReason::Cleanup);
            return Err(error);
        }
    };
    if wait.is_expired() {
        return stop_expired_child(child, streams);
    }
    let outcome = match wait_for_child(child, &mut streams, process_group, wait) {
        Ok(outcome) => outcome,
        Err(error) => {
            let _captured = streams.finish();
            return Err(error);
        }
    };
    let captured = streams.finish();
    Ok(outcome::capture_output(outcome, captured))
}

/// Stops a child whose spawn and stream setup finished after the deadline.
fn stop_expired_child(child: Child, mut streams: Streams) -> io::Result<CommandOutput> {
    let outcome = match stop_interrupted(child, &mut streams, StopReason::Timeout) {
        Ok(outcome) => outcome,
        Err(error) => {
            let _captured = streams.finish();
            return Err(error);
        }
    };
    let captured = streams.finish();
    Ok(outcome::late_spawn_timeout(outcome, captured))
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

#[cfg(test)]
mod tests;
