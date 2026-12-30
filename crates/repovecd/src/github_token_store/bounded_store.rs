//! Bounded storage operations that run through the exclusive lease workers.
//!
//! The methods in this module run record reads, writes, and corrupt-record
//! preservation on a worker thread within the caller's operation deadline. A
//! worker holds a duplicated lease descriptor and an in-flight claim until it
//! finishes; a timeout aborts the worker, releasing that duplicate only when
//! no mutation closure is in flight. Keeping this adapter code separate keeps
//! the store root module focused on the small public API.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use super::{
    CredentialEncryptor,
    EncryptedGitHubTokenStore,
    LoadedRecord,
    StorageGuard,
    StoredRecord,
    TimeoutAction,
    TokenStoreError,
    backup,
    info_token_store_load,
    info_token_store_write,
    run_with_timeout,
    storage::{LoadedRecordCodec, WriteRequest, read_record, write_record},
};

/// Runs `operation` on a bounded worker and aborts its lease duplicate on
/// timeout only when the timeout occurred after mutation could have begun.
fn spawn_bounded<T, E, F, A>(
    timeout: Duration,
    abort_on_timeout: A,
    operation: F,
) -> Result<T, TokenStoreError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
    T: Send + 'static,
    F: FnOnce() -> Result<T, TokenStoreError<E>> + Send + 'static,
    A: FnOnce() -> TimeoutAction + Send + 'static,
{
    match run_with_timeout(timeout, abort_on_timeout, operation) {
        Ok(result) => result,
        Err(expired) => Err(TokenStoreError::TimedOut(expired)),
    }
}

impl<E> EncryptedGitHubTokenStore<E>
where
    E: CredentialEncryptor + Send + Sync + 'static,
{
    /// Runs one bounded storage read, decrypt, and decode on a worker that
    /// keeps the exclusive lease until it finishes or is safely aborted.
    pub(crate) fn read_record_bounded(
        &self,
        lock: StorageGuard,
        timeout: Duration,
    ) -> Result<LoadedRecord, TokenStoreError<E::Error>> {
        let span = tracing::info_span!("github_token_store.load");
        let _entered = span.enter();
        let started_at = Instant::now();
        let abort_guard = lock.clone();
        let root = self.root.try_clone().map_err(TokenStoreError::Read)?;
        let encryptor = Arc::clone(&self.encryptor);
        let result = spawn_bounded(
            timeout,
            move || abort_guard.abort_on_timeout(),
            move || {
                read_record(LoadedRecordCodec {
                    root: &root,
                    encryptor: encryptor.as_ref(),
                    lease: lock,
                    timeout,
                })
            },
        );
        if result.is_ok() {
            info_token_store_load(started_at);
        }
        result
    }

    /// Runs one bounded encode, encrypt, and atomic write on a worker that
    /// keeps the exclusive lease until it finishes or is safely aborted.
    pub(crate) fn write_record_bounded(
        &self,
        lock: StorageGuard,
        record: StoredRecord,
        timeout: Duration,
    ) -> Result<(), TokenStoreError<E::Error>> {
        let span = tracing::info_span!("github_token_store.store");
        let _entered = span.enter();
        let started_at = Instant::now();
        let abort_guard = lock.clone();
        let root = self.root.try_clone().map_err(TokenStoreError::Write)?;
        let encryptor = Arc::clone(&self.encryptor);
        spawn_bounded(
            timeout,
            move || abort_guard.abort_on_timeout(),
            move || {
                write_record(WriteRequest {
                    root: &root,
                    encryptor: encryptor.as_ref(),
                    lease: lock,
                    record: &record,
                    timeout,
                })
            },
        )?;
        info_token_store_write(started_at);
        Ok(())
    }
}

impl<E> EncryptedGitHubTokenStore<E>
where
    E: CredentialEncryptor,
{
    /// Renames a corrupt record to an exclusive sibling backup and syncs the
    /// directory within `timeout`.
    ///
    /// # Errors
    ///
    /// Returns a typed storage error when the record cannot be preserved.
    pub(crate) fn preserve_corrupt(
        &self,
        lock: StorageGuard,
        timeout: Duration,
    ) -> Result<(), TokenStoreError<E::Error>> {
        let root = self.root.try_clone().map_err(TokenStoreError::Write)?;
        let abort_guard = lock.clone();
        spawn_bounded(
            timeout,
            move || abort_guard.abort_on_timeout(),
            move || backup::preserve_corrupt(&root, lock),
        )
    }
}
