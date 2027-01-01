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
    time::{Duration, Instant},
};

use cap_std::fs_utf8::File;
use repovec_core::github_oauth::lifecycle::{CredentialStatus, ReadyCredential};
use thiserror::Error;

use super::{
    CredentialEncryptor,
    EncryptedGitHubTokenStore,
    LoadedRecord,
    StorageGuard,
    StorageTimeout,
    StoredRecord,
    TokenStoreError,
    bounded_io::deadline_after,
    lease_acquisition::{open_lock_file, open_lock_file_by, take_exclusive_lock},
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
    /// Opening the lock file did not finish within its deadline.
    #[error("acquiring the GitHub credential lock exceeded its deadline")]
    TimedOut(#[source] StorageTimeout),
}

/// Reports whether a still-running worker blocks a new lease.
fn is_busy(in_flight: &AtomicBool) -> bool { in_flight.load(std::sync::atomic::Ordering::SeqCst) }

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
        let lock = open_lock_file(&store.root)?;
        Self::lock_opened(store, lock)
    }

    /// Opens the stable lock file on a bounded worker and then takes a
    /// non-blocking exclusive lock in the caller, returning
    /// [`LeaseError::TimedOut`] when opening does not finish before
    /// `deadline`.
    ///
    /// Only the potentially blocking open runs on the worker; the
    /// non-blocking `flock` and its in-flight checks run in the caller. A
    /// timeout therefore cannot race a worker, because no worker ever calls
    /// `flock`: an abandoned open worker that resumes after the deadline closes
    /// its descriptor without locking, and in-flight workers are refused as
    /// busy.
    pub(super) fn acquire_by(
        store: &'a EncryptedGitHubTokenStore<E>,
        deadline: Instant,
    ) -> Result<Self, LeaseError> {
        let root = store.root.try_clone().map_err(LeaseError::Open)?;
        let Some(result) = open_lock_file_by(root, deadline, open_lock_file) else {
            return Err(LeaseError::TimedOut(StorageTimeout));
        };
        let lock = result?;
        Self::lock_opened(store, lock)
    }

    /// Locks an already opened lock descriptor for this store.
    fn lock_opened(
        store: &'a EncryptedGitHubTokenStore<E>,
        lock: File,
    ) -> Result<Self, LeaseError> {
        if is_busy(&store.in_flight) {
            return Err(LeaseError::Busy);
        }
        take_exclusive_lock(&lock)?;
        if is_busy(&store.in_flight) {
            return Err(LeaseError::Busy);
        }
        Ok(Self {
            store,
            lock,
            in_flight: store.in_flight.clone(),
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

    /// Provides a worker guard for the test-only bounded read wrapper.
    #[cfg(test)]
    pub(super) fn worker_guard_for_test(&self) -> Result<StorageGuard, TokenStoreError<E::Error>> {
        self.worker_guard()
    }

    /// Loads the durable record while the lease is held before `deadline`.
    ///
    /// # Errors
    ///
    /// Returns the store's typed error when the record cannot be read,
    /// decrypted, or decoded.
    pub(crate) fn load_record_by(
        &self,
        deadline: Instant,
    ) -> Result<LoadedRecord, TokenStoreError<E::Error>> {
        self.store.read_record_by(self.worker_guard()?, deadline)
    }

    /// Commits a durable record while the lease is held before `deadline`.
    ///
    /// # Errors
    ///
    /// Returns the store's typed error when the record cannot be encoded,
    /// encrypted, or atomically written.
    pub(crate) fn commit_record_by(
        &self,
        record: &StoredRecord,
        deadline: Instant,
    ) -> Result<(), TokenStoreError<E::Error>> {
        self.store
            .write_record_by(self.worker_guard()?, record.clone(), deadline)
    }

    /// Preserves a corrupt record before `deadline` while the lease stays held
    /// until any in-flight preservation worker finishes.
    pub(crate) fn preserve_corrupt_by(
        &self,
        deadline: Instant,
    ) -> Result<(), TokenStoreError<E::Error>> {
        self.store
            .preserve_corrupt_by(self.worker_guard()?, deadline)
    }

    /// Returns the non-secret lifecycle status of the durable record within
    /// `timeout`.
    ///
    /// This inspection helper computes an absolute deadline from `timeout` and
    /// the current monotonic instant and applies the same bounded storage read
    /// as the lifecycle path.
    ///
    /// # Errors
    ///
    /// Returns the store's typed error when the record cannot be read,
    /// decrypted, or decoded.
    pub fn record_status(
        &self,
        timeout: Duration,
    ) -> Result<StoredStatus, TokenStoreError<E::Error>> {
        let deadline = deadline_after(Instant::now(), timeout);
        match self.load_record_by(deadline)? {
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

    fn store(&self, credential: &ReadyCredential, deadline: Instant) -> Result<(), Self::Error> {
        let issued = &credential.credential;
        if credential.metadata.has_refresh != issued.refresh_token.is_some() {
            return Err(TokenStoreError::RecordInconsistent);
        }
        self.commit_record_by(
            &StoredRecord {
                status: CredentialStatus::Ready,
                access_token: issued.access_token.clone(),
                refresh_token: issued.refresh_token.clone(),
                metadata: credential.metadata.clone(),
            },
            deadline,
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

    fn load(&self, deadline: Instant) -> Result<LoadedCredential, Self::Error> {
        match self.lease.load_record_by(deadline)? {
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

    fn commit(&self, record: &CommittedCredential, deadline: Instant) -> Result<(), Self::Error> {
        self.lease.commit_record_by(
            &StoredRecord {
                status: record.status,
                access_token: record.credential.access_token.clone(),
                refresh_token: record.credential.refresh_token.clone(),
                metadata: record.metadata.clone(),
            },
            deadline,
        )
    }

    fn preserve_corrupt(&self, deadline: Instant) -> Result<(), Self::Error> {
        self.lease.preserve_corrupt_by(deadline)
    }
}
