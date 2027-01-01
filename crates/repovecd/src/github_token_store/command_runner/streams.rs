//! Nonblocking standard-stream handling for credential commands.
//!
//! The runner drives standard input, standard output, and standard error from
//! its own event loop using nonblocking pipes. No helper threads are created,
//! so returning from a run closes every pipe descriptor and leaves no worker
//! blocked on a descriptor held open by a descendant process.

use std::{
    io::{self, Read, Write},
    process::{Child, ChildStderr, ChildStdin, ChildStdout},
    time::{Duration, Instant},
};

use super::super::record::MAX_CIPHERTEXT_BYTES;

/// Poll interval for child exit, stream progress, and the reader grace period.
pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// How long outputs may drain after the direct child exits.
pub(super) const READER_GRACE: Duration = Duration::from_millis(250);

/// Standard output cap: the supported ciphertext limit plus one sentinel byte.
/// The runner captures up to that sentinel; the storage layer then rejects a
/// ciphertext that exceeds the supported limit.
pub(super) const MAX_STDOUT_BYTES: usize = MAX_CIPHERTEXT_BYTES + 1;

/// Standard error cap; the remainder is drained and discarded.
pub(super) const MAX_STDERR_BYTES: usize = 4 * 1024;

/// Read size for one nonblocking output poll.
const CHUNK_BYTES: usize = 8 * 1024;

/// Outcome of one nonblocking output read attempt.
enum OutputRead {
    /// Bytes were read into the caller's buffer.
    Data(usize),
    /// The reader reached end of stream.
    Eof,
    /// The call was interrupted; retry on the next pass.
    Interrupted,
    /// No bytes are ready; wait for the next poll.
    Blocked,
    /// The reader failed.
    Failed,
}

/// Reads one nonblocking chunk from an optional output handle.
fn read_output<R: Read>(handle: &mut Option<R>, chunk: &mut [u8]) -> OutputRead {
    let Some(reader) = handle.as_mut() else {
        return OutputRead::Blocked;
    };
    match reader.read(chunk) {
        Ok(0) => OutputRead::Eof,
        Ok(read) => OutputRead::Data(read),
        Err(error) => match error.kind() {
            io::ErrorKind::Interrupted => OutputRead::Interrupted,
            io::ErrorKind::WouldBlock => OutputRead::Blocked,
            _ => OutputRead::Failed,
        },
    }
}

/// Bytes captured from a child's output streams.
pub(super) struct Captured {
    /// Standard output kept within its cap.
    pub(super) stdout: Vec<u8>,
    /// Standard error kept within its cap.
    pub(super) stderr: Vec<u8>,
    /// Whether standard output exceeded its cap or failed while reading.
    pub(super) stdout_overflow: bool,
}

impl Captured {
    /// Returns an empty capture for a child terminated before its streams
    /// were taken.
    pub(super) const fn empty() -> Self {
        Self {
            stdout: Vec::new(),
            stderr: Vec::new(),
            stdout_overflow: false,
        }
    }
}

/// Nonblocking standard-input and output handles for one child process.
pub(super) struct Streams {
    /// Pending standard input writer, closed once the payload is consumed.
    stdin: Option<ChildStdin>,
    /// Payload copied from the invocation.
    stdin_payload: Vec<u8>,
    /// Number of payload bytes already written.
    stdin_offset: usize,
    /// Standard output reader, closed on EOF, overflow, or failure.
    stdout: Option<ChildStdout>,
    /// Standard error reader, closed on EOF or failure.
    stderr: Option<ChildStderr>,
    /// Captured standard-output bytes.
    stdout_bytes: Vec<u8>,
    /// Captured standard-error bytes.
    stderr_bytes: Vec<u8>,
    /// Whether standard output overflowed or failed.
    stdout_overflow: bool,
}

impl Streams {
    /// Takes the child's pipes and makes them nonblocking.
    ///
    /// # Errors
    ///
    /// Returns the I/O failure that prevented the descriptors from entering
    /// nonblocking mode. The caller kills the still-running child and reaps it
    /// within the bounded allowance, detaching the wait when that allowance
    /// expires, and then returns this original I/O error; the reaping outcome
    /// is not reported on this error path.
    pub(super) fn spawn(child: &mut Child, stdin: &[u8]) -> io::Result<Self> {
        let mut stdin_handle = child.stdin.take();
        let stdout_handle = child.stdout.take();
        let stderr_handle = child.stderr.take();
        if let Some(handle) = stdin_handle.as_ref() {
            make_nonblocking(handle)?;
        }
        if let Some(handle) = stdout_handle.as_ref() {
            make_nonblocking(handle)?;
        }
        if let Some(handle) = stderr_handle.as_ref() {
            make_nonblocking(handle)?;
        }
        if stdin.is_empty() {
            stdin_handle = None;
        }
        Ok(Self {
            stdin: stdin_handle,
            stdin_payload: stdin.to_vec(),
            stdin_offset: 0,
            stdout: stdout_handle,
            stderr: stderr_handle,
            stdout_bytes: Vec::new(),
            stderr_bytes: Vec::new(),
            stdout_overflow: false,
        })
    }

    /// Makes one bounded pass over the open streams and reports progress.
    pub(super) fn pump(&mut self) -> bool {
        let stdin = self.pump_stdin();
        let stdout = self.pump_stdout();
        let stderr = self.pump_stderr();
        stdin || stdout || stderr
    }

    /// Closes standard input so a descendant cannot keep its read end alive.
    pub(super) fn close_stdin(&mut self) { self.stdin = None; }

    /// Reports whether either output reader remains open.
    pub(super) const fn outputs_open(&self) -> bool {
        self.stdout.is_some() || self.stderr.is_some()
    }

    /// Reports whether standard output has not yet reached EOF.
    pub(super) const fn stdout_open(&self) -> bool { self.stdout.is_some() }

    /// Reports whether standard output exceeded its cap or failed.
    pub(super) const fn stdout_overflowed(&self) -> bool { self.stdout_overflow }

    /// Pumps outputs for the grace period, capped at `deadline`, and reports EOF.
    pub(super) fn wait_for_grace(&mut self, deadline: Instant) -> bool {
        let grace_deadline = Instant::now()
            .checked_add(READER_GRACE)
            .map_or(deadline, |grace| grace.min(deadline));
        while self.outputs_open() {
            let progressed = self.pump();
            if !self.outputs_open() {
                return true;
            }
            if Instant::now() >= grace_deadline {
                return false;
            }
            if !progressed {
                std::thread::sleep(POLL_INTERVAL);
            }
        }
        true
    }

    /// Closes every remaining pipe descriptor and returns captured bytes.
    pub(super) fn finish(mut self) -> Captured {
        self.close_stdin();
        self.stdout = None;
        self.stderr = None;
        Captured {
            stdout: self.stdout_bytes,
            stderr: self.stderr_bytes,
            stdout_overflow: self.stdout_overflow,
        }
    }

    /// Attempts one standard-input write and closes input when finished.
    fn pump_stdin(&mut self) -> bool {
        if self.stdin_offset >= self.stdin_payload.len() {
            let had_handle = self.stdin.take().is_some();
            return had_handle;
        }
        let Some(remaining) = self.stdin_payload.get(self.stdin_offset..) else {
            self.stdin = None;
            return true;
        };
        let Some(writer) = self.stdin.as_mut() else {
            return false;
        };
        let outcome = writer.write(remaining);
        match outcome {
            Ok(0) => {
                self.stdin = None;
                true
            }
            Ok(written) => {
                self.stdin_offset = self.stdin_offset.saturating_add(written);
                if self.stdin_offset >= self.stdin_payload.len() {
                    self.stdin = None;
                }
                true
            }
            Err(error) => match error.kind() {
                io::ErrorKind::Interrupted => true,
                io::ErrorKind::WouldBlock => false,
                _ => {
                    self.stdin = None;
                    true
                }
            },
        }
    }

    /// Attempts one standard-output read under the output cap.
    fn pump_stdout(&mut self) -> bool {
        let mut chunk = [0_u8; CHUNK_BYTES];
        match read_output(&mut self.stdout, &mut chunk) {
            OutputRead::Data(read) => self.accept_stdout(&chunk, read),
            OutputRead::Eof => {
                self.stdout = None;
                true
            }
            OutputRead::Interrupted => true,
            OutputRead::Blocked => false,
            OutputRead::Failed => {
                self.stdout_overflow = true;
                self.stdout = None;
                true
            }
        }
    }

    /// Appends standard-output bytes, marking overflow past the cap.
    fn accept_stdout(&mut self, chunk: &[u8], read: usize) -> bool {
        let Some(bytes) = chunk.get(..read) else {
            self.stdout_overflow = true;
            self.stdout = None;
            return true;
        };
        let room = MAX_STDOUT_BYTES.saturating_sub(self.stdout_bytes.len());
        if bytes.len() <= room {
            self.stdout_bytes.extend_from_slice(bytes);
            return true;
        }
        if let Some(prefix) = bytes.get(..room) {
            self.stdout_bytes.extend_from_slice(prefix);
        }
        self.stdout_overflow = true;
        self.stdout = None;
        true
    }

    /// Attempts one standard-error read, draining bytes past the cap.
    fn pump_stderr(&mut self) -> bool {
        let mut chunk = [0_u8; CHUNK_BYTES];
        match read_output(&mut self.stderr, &mut chunk) {
            OutputRead::Data(read) => self.accept_stderr(&chunk, read),
            OutputRead::Eof | OutputRead::Failed => {
                self.stderr = None;
                true
            }
            OutputRead::Interrupted => true,
            OutputRead::Blocked => false,
        }
    }

    /// Appends the bounded standard-error prefix and discards the rest.
    fn accept_stderr(&mut self, chunk: &[u8], read: usize) -> bool {
        if let Some(bytes) = chunk.get(..read) {
            let room = MAX_STDERR_BYTES.saturating_sub(self.stderr_bytes.len());
            let keep = bytes.len().min(room);
            if let Some(prefix) = bytes.get(..keep) {
                self.stderr_bytes.extend_from_slice(prefix);
            }
        }
        true
    }
}

/// Puts one pipe handle into nonblocking mode on Unix.
#[cfg(unix)]
fn make_nonblocking<F: std::os::fd::AsFd>(handle: &F) -> io::Result<()> {
    let flags = rustix::fs::fcntl_getfl(handle).map_err(io::Error::from)?;
    rustix::fs::fcntl_setfl(handle, flags | rustix::fs::OFlags::NONBLOCK).map_err(io::Error::from)
}

/// Leaves descriptors untouched on platforms without nonblocking pipe mode.
#[cfg(not(unix))]
fn make_nonblocking<F>(_handle: &F) -> io::Result<()> { Ok(()) }
