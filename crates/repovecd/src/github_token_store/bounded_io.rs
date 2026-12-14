//! Bounded process I/O helpers for the credential command runner.
//!
//! A credential transform reads standard input and writes standard output, so
//! both directions can deadlock on a full pipe: writing all of standard input
//! before reading any output stalls once the child's stdout pipe fills, and a
//! child that floods its output stalls once the caller stops reading. The
//! helpers here move each direction onto its own thread and cap what is kept,
//! so the orchestrator only has to bound the wait.

use std::{
    io::{self, Write},
    sync::atomic::{AtomicBool, Ordering},
};

/// Writes the whole standard-input payload and reports the outcome.
///
/// The caller runs this on its own thread so a child that ignores its input
/// cannot block the orchestrator. A broken pipe is reported as an I/O error;
/// the child's exit status remains the authoritative outcome.
pub(super) fn write_all<W: Write>(mut writer: W, payload: &[u8]) -> io::Result<()> {
    writer.write_all(payload)?;
    writer.flush()
}

/// Marks a bounded stream as overflowed.
pub(super) fn mark_overflow(overflow: &AtomicBool) { overflow.store(true, Ordering::Relaxed); }

/// Reports whether a bounded stream has overflowed.
pub(super) fn has_overflowed(overflow: &AtomicBool) -> bool { overflow.load(Ordering::Relaxed) }
