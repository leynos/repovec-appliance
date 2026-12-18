//! Execute credential commands with bounded I/O and a deadline.
//!
//! `systemd-creds` is a credential transform: it reads the credential from
//! standard input and writes the transformed bytes to standard output. A child
//! that never exits, floods its output, or ignores its input must not hold the
//! credential lease indefinitely, and writing all of standard input before
//! reading any output deadlocks once the child's stdout pipe fills. Each
//! direction therefore runs on its own thread, every wait is bounded, and a
//! killed child is reaped through the handle that owns it.

#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{
    ffi::OsStr,
    io,
    process::{Child, Command, Stdio},
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};

use camino::Utf8Path;
use streams::{POLL_INTERVAL, snapshot, spawn_streams, wait_for_readers};

use super::bounded_io::has_overflowed;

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
        let (stdout, stderr, readers) = spawn_streams(&mut child, stdin);
        let outcome = wait_for_child(child, timeout, &stdout.overflow)?;
        let stdout_complete = wait_for_readers(&readers) || {
            // A descendant may still hold the pipe open. Kill the process
            // group so the reader workers are released and the caller reports
            // a bounded failure instead of partial output.
            terminate_process_group(process_group);
            wait_for_readers(&readers)
        };
        let stdout_capture = if has_overflowed(&stdout.overflow) {
            StdoutCapture::Overflow
        } else if stdout_complete {
            StdoutCapture::Complete
        } else {
            StdoutCapture::Incomplete
        };
        Ok(CommandOutput {
            status_code: outcome.status,
            stderr: snapshot(&stderr),
            stdout: snapshot(&stdout),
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

/// Waits for the child within the deadline, then reaps or hands it off.
fn wait_for_child(
    mut child: Child,
    timeout: Duration,
    overflow: &AtomicBool,
) -> io::Result<ChildOutcome> {
    let started = Instant::now();
    let deadline = started
        .checked_add(timeout)
        .unwrap_or_else(|| started + LONGEST_PRACTICAL_TIMEOUT);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(ChildOutcome {
                status: status.code(),
                timed_out: false,
                reaped: true,
            });
        }
        if has_overflowed(overflow) {
            return kill_and_reap(child, false);
        }
        if Instant::now() >= deadline {
            return kill_and_reap(child, true);
        }
        thread::sleep(POLL_INTERVAL);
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
            });
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// Sends `SIGKILL` to the child's process group on Unix.
///
/// The child is spawned as its own group leader, so this reaches descendants
/// that would otherwise keep the output pipes open.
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
