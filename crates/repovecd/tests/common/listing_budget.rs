//! Output writer fixtures for listing failure tests.
//!
//! The budget writer lets a test fail a write at an exact byte boundary so the
//! composition's partial-output and diagnostic contracts can be observed.

use std::io::{self, Write};

/// A writer that refuses every byte past a fixed budget.
#[derive(Debug)]
pub struct ByteBudgetWriter {
    /// Bytes accepted so far.
    pub written: Vec<u8>,
    /// Total bytes the writer will accept.
    budget: usize,
}

impl ByteBudgetWriter {
    /// Creates a writer that accepts exactly `budget` bytes.
    #[must_use]
    pub const fn new(budget: usize) -> Self {
        Self {
            written: Vec::new(),
            budget,
        }
    }
}

impl Write for ByteBudgetWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if self.written.len().saturating_add(buffer.len()) > self.budget {
            return Err(io::Error::other("the stream is closed"));
        }
        self.written.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}
