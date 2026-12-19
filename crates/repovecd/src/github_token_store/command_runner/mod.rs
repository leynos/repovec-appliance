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
use streams::{POLL_INTERVAL, READER_GRACE, Streams};

mod streams;

/// Command runner boundary for invoking `systemd-creds`.
pub trait CommandRunner {
    /// Error returned by the runner.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Runs a command and returns its bounded output.
    ///
    /// The deadline covers spawning, writing standard input, draining both
    /// output streams, and reaping the child. A timeout or an overflow is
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
    /// Deadline covering spawn, input, output, and exit.
    pub timeout: Duration,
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

/// Fallback when a caller's timeout cannot be represented as an instant.
const LONGEST_PRACTICAL_TIMEOUT: Duration = Duration::from_hours(24);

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
        let CommandInvocation {
            command,
            args,
            stdin,
            timeout,
        } = invocation;
        let mut child = spawn_child(command, args)?;
        let process_group = child.id();
        let mut streams = match Streams::spawn(&mut child, stdin) {
            Ok(streams) => streams,
            Err(error) => {
                let _ignored = kill_and_reap(child, false);
                return Err(error);
            }
        };
        let outcome = match wait_for_child(child, timeout, &mut streams, process_group) {
            Ok(outcome) => outcome,
            Err(error) => {
                let _captured = streams.finish();
                return Err(error);
            }
        };
        let captured = streams.finish();
        let stdout_capture = if captured.stdout_overflow {
            StdoutCapture::Overflow
        } else if outcome.interrupted_stdout {
            // A writer interrupted while stdout was still open may have lost a
            // suffix, so its captured prefix is never reported as complete.
            StdoutCapture::Incomplete
        } else {
            StdoutCapture::Complete
        };
        Ok(CommandOutput {
            status_code: outcome.status,
            stderr: captured.stderr,
            stdout: captured.stdout,
            timed_out: outcome.timed_out,
            reaped: outcome.reaped,
            stdout_capture,
        })
    }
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

/// Waits for the child within the deadline on Unix without reaping it early.
#[cfg(unix)]
fn wait_for_child(
    child: Child,
    timeout: Duration,
    streams: &mut Streams,
    pid: u32,
) -> io::Result<ChildOutcome> {
    let started = Instant::now();
    let deadline = started
        .checked_add(timeout)
        .unwrap_or_else(|| started + LONGEST_PRACTICAL_TIMEOUT);
    loop {
        let progressed = streams.pump();
        match child_exited_unreaped(pid) {
            Ok(true) => return finish_exited_child(child, streams, pid),
            Ok(false) => {}
            Err(error) => {
                let _ignored = kill_and_reap(child, false);
                return Err(error);
            }
        }
        if streams.stdout_overflowed() {
            return stop_interrupted(child, streams, false);
        }
        if Instant::now() >= deadline {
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

/// Waits for the child within the deadline using the portable fallback.
#[cfg(not(unix))]
fn wait_for_child(
    mut child: Child,
    timeout: Duration,
    streams: &mut Streams,
    _pid: u32,
) -> io::Result<ChildOutcome> {
    let started = Instant::now();
    let deadline = started
        .checked_add(timeout)
        .unwrap_or_else(|| started + LONGEST_PRACTICAL_TIMEOUT);
    loop {
        let progressed = streams.pump();
        match child.try_wait() {
            Ok(Some(status)) => {
                let readers_complete = wait_for_grace(streams);
                let interrupted_stdout = streams.stdout_open();
                streams.close_stdin();
                return Ok(ChildOutcome {
                    status: status.code(),
                    timed_out: false,
                    reaped: true,
                    interrupted_stdout: !readers_complete && interrupted_stdout,
                });
            }
            Ok(None) => {}
            Err(error) => {
                let _ignored = kill_and_reap(child, false);
                return Err(error);
            }
        }
        if streams.stdout_overflowed() {
            return stop_interrupted(child, streams, false);
        }
        if Instant::now() >= deadline {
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
fn finish_exited_child(child: Child, streams: &mut Streams, pid: u32) -> io::Result<ChildOutcome> {
    streams.close_stdin();
    let outputs_complete = wait_for_grace(streams);
    let interrupted_stdout = streams.stdout_open();
    if !outputs_complete {
        terminate_process_group(pid);
    }
    reap_exited_child(child, interrupted_stdout)
}

/// Pumps outputs for the grace period and reports whether both reached EOF.
fn wait_for_grace(streams: &mut Streams) -> bool {
    let deadline = Instant::now() + READER_GRACE;
    while streams.outputs_open() {
        let progressed = streams.pump();
        if Instant::now() >= deadline {
            return !streams.outputs_open();
        }
        if !progressed {
            thread::sleep(POLL_INTERVAL);
        }
    }
    true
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
