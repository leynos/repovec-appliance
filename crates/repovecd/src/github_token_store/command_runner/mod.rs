//! Execute credential commands with bounded I/O and a deadline.
//!
//! `systemd-creds` is a credential transform: it reads the credential from
//! standard input and writes the transformed bytes to standard output. A child
//! that never exits, floods its output, or ignores its input must not hold the
//! credential lease indefinitely, and writing all of standard input before
//! reading any output deadlocks once the child's stdout pipe fills. Each
//! direction therefore runs on its own thread, every wait is bounded, and a
//! killed child is reaped through the handle that owns it.

use std::{
    ffi::OsStr,
    io::{self, Read},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use camino::Utf8Path;

use super::bounded_io::{has_overflowed, mark_overflow, write_all};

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
    /// Whether standard output exceeded its cap.
    pub stdout_overflow: bool,
}

/// Production command runner backed by `std::process::Command`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemCommandRunner;

/// Standard output cap: the 64 KiB plaintext record limit, an 8 KiB
/// encryption-overhead allowance, and one sentinel byte.
pub(super) const MAX_STDOUT_BYTES: usize = (64 * 1024) + (8 * 1024) + 1;

/// Standard error cap; the remainder is drained and discarded.
pub(super) const MAX_STDERR_BYTES: usize = 4 * 1024;

/// Time allowed to reap a killed child before handing it to a detached reaper.
const REAP_ALLOWANCE: Duration = Duration::from_secs(2);

/// Poll interval for child exit, overflow, and reader completion.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// How long readers may take to reach EOF after the child is reaped.
const READER_GRACE: Duration = Duration::from_millis(250);

/// Fallback when a caller's timeout cannot be represented as an instant.
const LONGEST_PRACTICAL_TIMEOUT: Duration = Duration::from_hours(24);

/// A stream whose bytes are shared with the orchestrator as they arrive.
struct StreamBuffer {
    /// Bytes kept so far; bounded by the stream's limit.
    data: Mutex<Vec<u8>>,
    /// Whether the stream overflowed or failed while reading.
    overflow: AtomicBool,
}

/// How a bounded stream treats excess bytes.
#[derive(Clone, Copy)]
enum StreamMode {
    /// Keep the first limit bytes, then stop reading and mark overflow.
    Fail,
    /// Keep the first limit bytes and silently discard the rest.
    Truncate,
}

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
        let (stdout, stderr, readers) = spawn_streams(&mut child, stdin);
        let outcome = wait_for_child(child, timeout, &stdout.overflow)?;
        wait_for_readers(&readers);
        Ok(CommandOutput {
            status_code: outcome.status,
            stderr: snapshot(&stderr),
            stdout: snapshot(&stdout),
            timed_out: outcome.timed_out,
            reaped: outcome.reaped,
            stdout_overflow: has_overflowed(&stdout.overflow),
        })
    }
}

/// Spawns a child with piped standard streams.
fn spawn_child<I, S>(command: &Utf8Path, args: I) -> io::Result<Child>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Command::new(command.as_str())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
}

/// Starts the standard-input writer and both bounded output readers.
fn spawn_streams(
    child: &mut Child,
    stdin: &[u8],
) -> (Arc<StreamBuffer>, Arc<StreamBuffer>, Arc<AtomicUsize>) {
    let remaining = Arc::new(AtomicUsize::new(0));
    let stdout = Arc::new(new_buffer());
    let stderr = Arc::new(new_buffer());
    let payload = stdin.to_vec();
    if let Some(handle) = child.stdin.take() {
        let _writer = thread::spawn(move || write_all(handle, &payload));
    }
    if let Some(handle) = child.stdout.take() {
        spawn_reader(
            handle,
            StreamPolicy {
                limit: MAX_STDOUT_BYTES,
                mode: StreamMode::Fail,
            },
            Arc::clone(&stdout),
            Arc::clone(&remaining),
        );
    }
    if let Some(handle) = child.stderr.take() {
        spawn_reader(
            handle,
            StreamPolicy {
                limit: MAX_STDERR_BYTES,
                mode: StreamMode::Truncate,
            },
            Arc::clone(&stderr),
            Arc::clone(&remaining),
        );
    }
    (stdout, stderr, remaining)
}

/// Creates an empty shared stream buffer.
const fn new_buffer() -> StreamBuffer {
    StreamBuffer {
        data: Mutex::new(Vec::new()),
        overflow: AtomicBool::new(false),
    }
}

/// Keeps the byte cap and overflow treatment of one stream.
#[derive(Clone, Copy)]
struct StreamPolicy {
    /// Maximum bytes kept.
    limit: usize,
    /// How excess bytes are treated.
    mode: StreamMode,
}

/// Spawns a reader that keeps bounded bytes and signals completion.
fn spawn_reader<R>(
    mut reader: R,
    policy: StreamPolicy,
    buffer: Arc<StreamBuffer>,
    remaining: Arc<AtomicUsize>,
) where
    R: Read + Send + 'static,
{
    remaining.fetch_add(1, Ordering::SeqCst);
    let _reader = thread::spawn(move || {
        read_stream(&mut reader, policy.limit, policy.mode, &buffer);
        remaining.fetch_sub(1, Ordering::SeqCst);
    });
}

/// Reads a stream into its shared buffer under the stream's cap.
fn read_stream<R: Read>(reader: &mut R, limit: usize, mode: StreamMode, buffer: &StreamBuffer) {
    let mut chunk = [0_u8; 8 * 1024];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => return,
            Ok(read) => {
                let Some(bytes) = chunk.get(..read) else {
                    mark_overflow(&buffer.overflow);
                    return;
                };
                if !append(buffer, bytes, limit, mode) {
                    return;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => {
                mark_overflow(&buffer.overflow);
                return;
            }
        }
    }
}

/// Appends bytes under the cap and reports whether reading should continue.
fn append(buffer: &StreamBuffer, bytes: &[u8], limit: usize, mode: StreamMode) -> bool {
    let Ok(mut data) = buffer.data.lock() else {
        return false;
    };
    let room = limit.saturating_sub(data.len());
    if bytes.len() <= room {
        data.extend_from_slice(bytes);
        return true;
    }
    if let Some(prefix) = bytes.get(..room) {
        data.extend_from_slice(prefix);
    }
    match mode {
        StreamMode::Fail => {
            mark_overflow(&buffer.overflow);
            false
        }
        StreamMode::Truncate => true,
    }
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

/// Kills the child, then reaps it within the allowance or detaches the wait.
fn kill_and_reap(mut child: Child, timed_out: bool) -> io::Result<ChildOutcome> {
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

/// Waits briefly for readers to reach EOF, so their buffers are complete.
fn wait_for_readers(remaining: &AtomicUsize) {
    let deadline = Instant::now() + READER_GRACE;
    while remaining.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
        thread::sleep(POLL_INTERVAL);
    }
}

/// Copies the bytes kept so far from a shared buffer.
fn snapshot(buffer: &StreamBuffer) -> Vec<u8> {
    buffer
        .data
        .lock()
        .map_or_else(|_| Vec::new(), |data| data.clone())
}

#[cfg(test)]
mod tests;
