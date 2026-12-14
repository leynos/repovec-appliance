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
//! finishes. There is no queue, lease expiry, or stealing.

#[cfg(unix)]
use cap_std::fs_utf8::OpenOptionsExt;
use cap_std::fs_utf8::{File, OpenOptions};
use repovec_core::github_oauth::lifecycle::{CredentialStatus, ReadyCredential};
use thiserror::Error;

use super::{
    CredentialEncryptor,
    EncryptedGitHubTokenStore,
    LoadedRecord,
    StoredRecord,
    TokenStoreError,
};
use crate::github_device_flow::TokenStore;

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

/// A held exclusive lease over one credential store.
pub struct CredentialLease<'a, E> {
    /// Store whose record this lease protects.
    store: &'a EncryptedGitHubTokenStore<E>,
    /// Open lock file; dropping it releases the advisory lock.
    _lock: File,
}

impl<'a, E> CredentialLease<'a, E>
where
    E: CredentialEncryptor,
{
    /// Opens the stable lock file and takes a non-blocking exclusive lock.
    pub(super) fn acquire(store: &'a EncryptedGitHubTokenStore<E>) -> Result<Self, LeaseError> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        #[cfg(unix)]
        options.mode(0o600);
        let lock = store
            .root
            .open_with(LOCK_FILE, &options)
            .map_err(LeaseError::Open)?;
        take_exclusive_lock(&lock)?;
        Ok(Self { store, _lock: lock })
    }

    /// Loads the durable record while the lease is held.
    ///
    /// # Errors
    ///
    /// Returns the store's typed error when the record cannot be read,
    /// decrypted, or decoded.
    pub(crate) fn load_record(&self) -> Result<LoadedRecord, TokenStoreError<E::Error>> {
        self.store.read_record()
    }

    /// Commits a durable record while the lease is held.
    ///
    /// # Errors
    ///
    /// Returns the store's typed error when the record cannot be encoded,
    /// encrypted, or atomically written.
    pub(crate) fn commit_record(
        &self,
        record: &StoredRecord,
    ) -> Result<(), TokenStoreError<E::Error>> {
        self.store.write_record(record)
    }
}

impl<E> TokenStore for CredentialLease<'_, E>
where
    E: CredentialEncryptor,
{
    type Error = TokenStoreError<E::Error>;

    fn store(&self, credential: &ReadyCredential) -> Result<(), Self::Error> {
        let issued = &credential.credential;
        if credential.metadata.has_refresh != issued.refresh_token.is_some() {
            return Err(TokenStoreError::RecordInconsistent);
        }
        self.commit_record(&StoredRecord {
            status: CredentialStatus::Ready,
            access_token: issued.access_token.clone(),
            refresh_token: issued.refresh_token.clone(),
            metadata: credential.metadata.clone(),
        })
    }
}

impl<E> crate::github_token_lifecycle::CredentialSession for CredentialLease<'_, E>
where
    E: CredentialEncryptor,
{
    type Error = TokenStoreError<E::Error>;

    fn load(&self) -> Result<crate::github_token_lifecycle::LoadedCredential, Self::Error> {
        match self.load_record()? {
            LoadedRecord::Missing => Ok(crate::github_token_lifecycle::LoadedCredential::Missing),
            LoadedRecord::Legacy(token) => Ok(
                crate::github_token_lifecycle::LoadedCredential::Legacy(token),
            ),
            LoadedRecord::Versioned(record) => {
                let credential = repovec_core::github_oauth::IssuedCredential {
                    access_token: record.access_token,
                    refresh_token: record.refresh_token,
                    lifetime: record.metadata.lifetime,
                };
                Ok(crate::github_token_lifecycle::LoadedCredential::Versioned {
                    status: record.status,
                    credential,
                    metadata: record.metadata,
                })
            }
        }
    }

    fn commit(
        &self,
        record: &crate::github_token_lifecycle::CommittedCredential,
    ) -> Result<(), Self::Error> {
        self.commit_record(&StoredRecord {
            status: record.status,
            access_token: record.credential.access_token.clone(),
            refresh_token: record.credential.refresh_token.clone(),
            metadata: record.metadata.clone(),
        })
    }

    fn preserve_corrupt(&self) -> Result<(), Self::Error> { self.store.preserve_corrupt() }
}
