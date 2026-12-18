//! Bounded standard-stream pumps for credential commands.
//!
//! Each stream is drained on its own thread into a shared, capped buffer.
//! Readers report completion through an atomic counter so the orchestrator can
//! distinguish a fully captured transform from a partial one held open by a
//! surviving descendant.

use std::{
    io::{self, Read},
    process::Child,
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use super::super::{
    bounded_io::{mark_overflow, write_all},
    record::MAX_RECORD_BYTES,
};

/// Poll interval for child exit, overflow, and reader completion.
pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// How long readers may take to reach EOF after the child is reaped.
const READER_GRACE: Duration = Duration::from_millis(250);

/// Base64 expansion of the largest plaintext record, rounded up to four bytes.
const BASE64_RECORD_BYTES: usize = MAX_RECORD_BYTES.div_ceil(3) * 4;

/// Standard output cap derived from the record limit: its base64 expansion,
/// an 8 KiB encryption-header allowance, and one sentinel byte.
pub(super) const MAX_STDOUT_BYTES: usize = BASE64_RECORD_BYTES + (8 * 1024) + 1;

/// Standard error cap; the remainder is drained and discarded.
pub(super) const MAX_STDERR_BYTES: usize = 4 * 1024;

/// A stream whose bytes are shared with the orchestrator as they arrive.
pub(super) struct StreamBuffer {
    /// Bytes kept so far; bounded by the stream's limit.
    data: Mutex<Vec<u8>>,
    /// Whether the stream overflowed or failed while reading.
    pub(super) overflow: AtomicBool,
}

/// How a bounded stream treats excess bytes.
#[derive(Clone, Copy)]
enum StreamMode {
    /// Keep the first limit bytes, then stop reading and mark overflow.
    Fail,
    /// Keep the first limit bytes and silently discard the rest.
    Truncate,
}

/// Keeps the byte cap and overflow treatment of one stream.
#[derive(Clone, Copy)]
struct StreamPolicy {
    /// Maximum bytes kept.
    limit: usize,
    /// How excess bytes are treated.
    mode: StreamMode,
}

/// Starts the standard-input writer and both bounded output readers.
pub(super) fn spawn_streams(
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

/// Waits briefly for readers to reach EOF, reporting whether all are done.
pub(super) fn wait_for_readers(remaining: &AtomicUsize) -> bool {
    let deadline = Instant::now() + READER_GRACE;
    while remaining.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
        thread::sleep(POLL_INTERVAL);
    }
    remaining.load(Ordering::SeqCst) == 0
}

/// Copies the bytes kept so far from a shared buffer.
pub(super) fn snapshot(buffer: &StreamBuffer) -> Vec<u8> {
    buffer
        .data
        .lock()
        .map_or_else(|_| Vec::new(), |data| data.clone())
}
