//! One exclusive writer lease for the encrypted credential store.
//!
//! Every writer — initial login, re-login, migration, refresh, recovery, and
//! rejection reports — takes this same lease. The lock lives in a stable
//! sibling file that is created once and never deleted, so replacing the
//! credential file cannot split holders between two inodes. The operating
//! system releases an advisory lock when its holder exits or crashes, so a
//! dead process cannot leave the lease held.
//!
//! Acquisition never waits: an operation that finds the lease held returns a
//! typed busy result so the caller can retry after the active operation
//! finishes. There is no queue, lease expiry, or stealing. A lease permits only
//! one storage operation at a time: a second call while a worker is still in
//! flight returns [`TokenStoreError::InFlight`], so a timed-out caller cannot
//! start a later write that an earlier worker might then overwrite.

use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

#[cfg(unix)]
use cap_std::fs_utf8::OpenOptionsExt;
use cap_std::fs_utf8::{File, OpenOptions};
use repovec_core::github_oauth::lifecycle::{CredentialStatus, ReadyCredential};
use thiserror::Error;

use super::{
    CredentialEncryptor,
    EncryptedGitHubTokenStore,
    LoadedRecord,
    StorageGuard,
    StoredRecord,
    TokenStoreError,
};
use crate::{
    github_device_flow::TokenStore,
    github_token_lifecycle::{CommittedCredential, CredentialSession, LoadedCredential},
};

/// Stable sibling lock filename, created once and never replaced.
pub const LOCK_FILE: &str = "github-oauth-token.lock";

/// Errors returned when the exclusive lease cannot be acquired.
#[derive(Debug, Error)]
pub enum LeaseError {
    /// Another operation currently holds the lease.
    #[error("another GitHub credential operation holds the lease")]
    Busy,
    /// The lock file could not be opened.
    #[error("failed to open the GitHub credential lock file")]
    Open(#[source] std::io::Error),
    /// The operating system refused the advisory lock.
    #[error("failed to lock the GitHub credential file")]
    Lock(#[source] std::io::Error),
}

/// Takes the advisory exclusive lock without waiting.
///
/// The appliance is a Linux system service, so the lock is the Unix
/// `flock(2)` operation applied to the capability-rooted file descriptor. Any
/// other platform reports a lock failure rather than silently writing without
/// exclusion.
#[cfg(unix)]
fn take_exclusive_lock(lock: &File) -> Result<(), LeaseError> {
    match rustix::fs::flock(lock, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(()),
        Err(error) if error == rustix::io::Errno::WOULDBLOCK => Err(LeaseError::Busy),
        Err(error) => Err(LeaseError::Lock(error.into())),
    }
}

/// Reports that advisory locking is unavailable on this platform.
#[cfg(not(unix))]
fn take_exclusive_lock(_lock: &File) -> Result<(), LeaseError> {
    Err(LeaseError::Lock(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "advisory file locking requires a Unix platform",
    )))
}

/// Non-secret lifecycle status observed under the exclusive lease.
///
/// This lets diagnostics and tests inspect the durable record without
/// exposing any stored credential through a public store reader.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoredStatus {
    /// No durable record exists.
    Missing,
    /// A legacy bare bearer is stored.
    Legacy,
    /// A versioned record with this lifecycle status is stored.
    Versioned(CredentialStatus),
}

/// A held exclusive lease over one credential store.
pub struct CredentialLease<'a, E> {
    /// Store whose record this lease protects.
    store: &'a EncryptedGitHubTokenStore<E>,
    /// Open lock file; dropping it releases the advisory lock.
    lock: File,
    /// Store-wide in-flight slot shared with the store's active worker.
    in_flight: Arc<AtomicBool>,
}

impl<E> std::fmt::Debug for CredentialLease<'_, E> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CredentialLease")
            .finish_non_exhaustive()
    }
}

impl<'a, E> CredentialLease<'a, E>
where
    E: CredentialEncryptor + Send + Sync + 'static,
{
    /// Opens the stable lock file and takes a non-blocking exclusive lock.
    ///
    /// A timed-out storage worker on this process keeps its in-flight claim
    /// until it returns, so a fresh lease handle for the same store is refused
    /// as `Busy` even while the worker has closed its lock duplicate and
    /// momentarily released the file lock to unwind.
    pub(super) fn acquire(store: &'a EncryptedGitHubTokenStore<E>) -> Result<Self, LeaseError> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        #[cfg(unix)]
        options.mode(0o600);
        let lock = store
            .root
            .open_with(LOCK_FILE, &options)
            .map_err(LeaseError::Open)?;
        let in_flight = store.in_flight.clone();
        if in_flight.load(std::sync::atomic::Ordering::Acquire) {
            return Err(LeaseError::Busy);
        }
        take_exclusive_lock(&lock)?;
        if in_flight.load(std::sync::atomic::Ordering::Acquire) {
            return Err(LeaseError::Busy);
        }
        Ok(Self {
            store,
            lock,
            in_flight,
        })
    }

    /// Takes the store's in-flight slot and duplicates the locked descriptor
    /// so a storage worker keeps exclusion held until its operation finishes,
    /// even after the caller returns. A second call on the same lease while a
    /// worker is still running returns `InFlight`; a fresh lease returns
    /// `Busy` until the worker's claim drops.
    fn worker_guard(&self) -> Result<StorageGuard, TokenStoreError<E::Error>> {
        StorageGuard::duplicate(&self.lock, &self.in_flight).map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                TokenStoreError::InFlight
            } else {
                TokenStoreError::Read(error)
            }
        })
    }

    /// Loads the durable record while the lease is held within `timeout`.
    ///
    /// # Errors
    ///
    /// Returns the store's typed error when the record cannot be read,
    /// decrypted, or decoded.
    pub(crate) fn load_record(
        &self,
        timeout: Duration,
    ) -> Result<LoadedRecord, TokenStoreError<E::Error>> {
        self.store
            .read_record_bounded(self.worker_guard()?, timeout)
    }

    /// Commits a durable record while the lease is held within `timeout`.
    ///
    /// # Errors
    ///
    /// Returns the store's typed error when the record cannot be encoded,
    /// encrypted, or atomically written.
    pub(crate) fn commit_record(
        &self,
        record: &StoredRecord,
        timeout: Duration,
    ) -> Result<(), TokenStoreError<E::Error>> {
        self.store
            .write_record_bounded(self.worker_guard()?, record.clone(), timeout)
    }

    /// Preserves a corrupt record within `timeout` while the lease stays held
    /// until any in-flight preservation worker finishes.
    pub(crate) fn preserve_corrupt(
        &self,
        timeout: Duration,
    ) -> Result<(), TokenStoreError<E::Error>> {
        self.store.preserve_corrupt(self.worker_guard()?, timeout)
    }

    /// Returns the non-secret lifecycle status of the durable record.
    ///
    /// # Errors
    ///
    /// Returns the store's typed error when the record cannot be read,
    /// decrypted, or decoded.
    pub fn record_status(
        &self,
        timeout: Duration,
    ) -> Result<StoredStatus, TokenStoreError<E::Error>> {
        match self.load_record(timeout)? {
            LoadedRecord::Missing => Ok(StoredStatus::Missing),
            LoadedRecord::Legacy(_) => Ok(StoredStatus::Legacy),
            LoadedRecord::Versioned(record) => Ok(StoredStatus::Versioned(record.status)),
        }
    }
}

impl<E> TokenStore for CredentialLease<'_, E>
where
    E: CredentialEncryptor + Send + Sync + 'static,
{
    type Error = TokenStoreError<E::Error>;

    fn store(&self, credential: &ReadyCredential, timeout: Duration) -> Result<(), Self::Error> {
        let issued = &credential.credential;
        if credential.metadata.has_refresh != issued.refresh_token.is_some() {
            return Err(TokenStoreError::RecordInconsistent);
        }
        self.commit_record(
            &StoredRecord {
                status: CredentialStatus::Ready,
                access_token: issued.access_token.clone(),
                refresh_token: issued.refresh_token.clone(),
                metadata: credential.metadata.clone(),
            },
            timeout,
        )
    }
}

/// Crate-private session adapter that lets the lifecycle operation load the
/// production store without exposing a token-returning store reader publicly.
pub(crate) struct LeaseSession<'a, 'store, E> {
    /// Lease whose durable operations this session performs.
    lease: &'a CredentialLease<'store, E>,
}

impl<'a, 'store, E> LeaseSession<'a, 'store, E> {
    /// Wraps a held lease as a lifecycle session.
    pub(crate) const fn new(lease: &'a CredentialLease<'store, E>) -> Self { Self { lease } }
}

impl<E> CredentialSession for LeaseSession<'_, '_, E>
where
    E: CredentialEncryptor + Send + Sync + 'static,
{
    type Error = TokenStoreError<E::Error>;

    fn load(&self, timeout: Duration) -> Result<LoadedCredential, Self::Error> {
        match self.lease.load_record(timeout)? {
            LoadedRecord::Missing => Ok(LoadedCredential::Missing),
            LoadedRecord::Legacy(token) => Ok(LoadedCredential::Legacy(token)),
            LoadedRecord::Versioned(record) => {
                let credential = repovec_core::github_oauth::IssuedCredential {
                    access_token: record.access_token,
                    refresh_token: record.refresh_token,
                    lifetime: record.metadata.lifetime,
                };
                Ok(LoadedCredential::Versioned {
                    status: record.status,
                    credential,
                    metadata: record.metadata,
                })
            }
        }
    }

    fn commit(&self, record: &CommittedCredential, timeout: Duration) -> Result<(), Self::Error> {
        self.lease.commit_record(
            &StoredRecord {
                status: record.status,
                access_token: record.credential.access_token.clone(),
                refresh_token: record.credential.refresh_token.clone(),
                metadata: record.metadata.clone(),
            },
            timeout,
        )
    }

    fn preserve_corrupt(&self, timeout: Duration) -> Result<(), Self::Error> {
        self.lease.preserve_corrupt(timeout)
    }
}
