//! Test helpers for capturing `tracing` output.
//!
//! They restore the global subscriber and return captured text or errors.

use std::{
    io::{self, Write},
    string::FromUtf8Error,
    sync::{Arc, Mutex},
};

use repovec_test_helpers::anchor_interest_cache;
use thiserror::Error;
use tracing::Level;

/// Captures formatted text logs produced at `INFO` or above.
pub(crate) fn capture_info_logs<F, R>(action: F) -> Result<(R, String), CaptureLogsError>
where
    F: FnOnce() -> R,
{
    anchor_interest_cache();
    let (writer, captured) = captured_writer();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(Level::INFO)
        .with_ansi(false)
        .without_time()
        .with_writer(move || writer.clone())
        .finish();
    let result = tracing::subscriber::with_default(subscriber, action);
    collect(result, &captured)
}

/// Captures JSON logs produced at `INFO` or above.
pub(crate) fn capture_info_json_logs<F, R>(action: F) -> Result<(R, String), CaptureLogsError>
where
    F: FnOnce() -> R,
{
    anchor_interest_cache();
    let (writer, captured) = captured_writer();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_max_level(Level::INFO)
        .with_ansi(false)
        .without_time()
        .with_file(false)
        .with_line_number(false)
        .with_thread_ids(false)
        .with_thread_names(false)
        .with_writer(move || writer.clone())
        .finish();
    let result = tracing::subscriber::with_default(subscriber, action);
    collect(result, &captured)
}

/// Builds the shared writer and the buffer it appends to.
fn captured_writer() -> (CapturedWriter, Arc<Mutex<Vec<u8>>>) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    (CapturedWriter(Arc::clone(&captured)), captured)
}

/// Converts the captured bytes into text after the action completes.
fn collect<R>(result: R, captured: &Arc<Mutex<Vec<u8>>>) -> Result<(R, String), CaptureLogsError> {
    let bytes = captured
        .lock()
        .map_err(|_| CaptureLogsError::Poisoned)?
        .clone();
    let logs = String::from_utf8(bytes)?;
    Ok((result, logs))
}

#[derive(Debug, Error)]
pub(crate) enum CaptureLogsError {
    #[error("captured tracing output mutex was poisoned")]
    Poisoned,
    #[error("captured tracing output was not UTF-8")]
    NonUtf8(#[from] FromUtf8Error),
}

#[derive(Clone, Debug)]
struct CapturedWriter(Arc<Mutex<Vec<u8>>>);

impl Write for CapturedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut captured = self
            .0
            .lock()
            .map_err(|_| io::Error::other("captured tracing output mutex was poisoned"))?;
        captured.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}
