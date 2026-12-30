//! Error types for encrypted credential persistence.
//!
//! Variants separate root, read, write, decode, lease, and transform failures.

use thiserror::Error;

use super::{LossyStderr, StorageTimeout};

/// Errors returned by encrypted token persistence.
#[derive(Debug, Error)]
pub enum TokenStoreError<E>
where
    E: std::error::Error + Send + Sync + 'static,
{
    /// The token store root could not be opened.
    #[error("failed to open GitHub token store root")]
    OpenRoot(#[source] std::io::Error),
    /// The record could not be encrypted.
    #[error("failed to encrypt the GitHub credential record")]
    Encrypt(#[source] E),
    /// The encrypted record could not be written.
    #[error("failed to write the GitHub credential record")]
    Write(#[source] std::io::Error),
    /// The encrypted record could not be read.
    #[error("failed to read the GitHub credential record")]
    Read(#[source] std::io::Error),
    /// The encrypted record could not be decrypted.
    #[error("failed to decrypt the GitHub credential record")]
    Decrypt(#[source] E),
    /// The record could not be serialized.
    #[error("failed to encode the GitHub credential record")]
    Encode(#[source] serde_json::Error),
    /// The record could not be parsed.
    #[error("failed to decode the GitHub credential record")]
    RecordDecode(#[source] serde_json::Error),
    /// The record exceeds the supported plaintext size.
    #[error("the GitHub credential record exceeds the supported size")]
    RecordTooLarge,
    /// The record's schema version is not supported.
    #[error("GitHub credential record version {0} is not supported")]
    UnsupportedRecordVersion(u32),
    /// The record is truncated or lacks its header.
    #[error("the GitHub credential record is malformed")]
    RecordMalformed,
    /// The record's fields are inconsistent.
    #[error("the GitHub credential record is inconsistent")]
    RecordInconsistent,
    /// The legacy record is not a usable bearer value.
    #[error("the legacy GitHub credential record is not a usable bearer")]
    LegacyRecordInvalid,
    /// No exclusive backup name is available for a corrupt record.
    #[error("no credential backup name is available")]
    BackupUnavailable,
    /// The bounded storage operation did not finish within its deadline.
    #[error("the GitHub credential storage operation exceeded its deadline")]
    TimedOut(#[from] StorageTimeout),
    /// Another storage operation is still in flight through this lease.
    #[error("another storage operation is in flight through this lease")]
    InFlight,
    /// A timed-out worker was aborted before its filesystem mutation began.
    #[error("the GitHub credential storage operation was aborted at its deadline")]
    OperationAborted,
}

/// Errors returned by the `systemd-creds` encryptor.
#[derive(Debug, Error)]
pub enum SystemdCredsError<E>
where
    E: std::error::Error + Send + Sync + 'static,
{
    /// The `systemd-creds` command failed to run.
    #[error("failed to run systemd-creds")]
    Run(#[source] E),
    /// The `systemd-creds` command returned a non-zero exit status.
    #[error("systemd-creds {operation} failed with status {status:?}: {stderr}")]
    CommandFailed {
        /// Operation name.
        operation: &'static str,
        /// Status code reported by the process, or `None` for a signal.
        status: Option<i32>,
        /// Captured standard error.
        stderr: LossyStderr,
    },
    /// The `systemd-creds` command exceeded its deadline.
    #[error("systemd-creds {operation} exceeded its deadline")]
    Timeout {
        /// Operation name.
        operation: &'static str,
        /// Whether the killed child was reaped within the allowance.
        reaped: bool,
    },
    /// The `systemd-creds` command produced more standard output than accepted.
    #[error("systemd-creds {operation} produced more standard output than accepted")]
    OutputTooLarge {
        /// Operation name.
        operation: &'static str,
        /// Whether the killed child was reaped within the allowance.
        reaped: bool,
    },
    /// Standard output capture did not finish within the reader allowance.
    ///
    /// A partial stream is never returned as a successful transform result.
    #[error("systemd-creds {operation} output capture did not complete")]
    CaptureIncomplete {
        /// Operation name.
        operation: &'static str,
        /// Whether the killed child was reaped within the allowance.
        reaped: bool,
    },
}
