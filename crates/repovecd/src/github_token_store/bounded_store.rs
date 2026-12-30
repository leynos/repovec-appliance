//! Bounded storage operations that run through the exclusive lease workers.
//!
//! The methods in this module run record reads, writes, and corrupt-record
//! preservation on a worker thread within the caller's operation deadline. A
//! worker holds a duplicated lease descriptor and an in-flight claim until it
//! finishes; a timeout before any filesystem mutation aborts the worker and
//! releases that duplicate safely. Keeping this adapter code separate keeps the
//! store root module focused on the small public API.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use cap_std::fs_utf8::Dir;

use super::{
    ClaimedGuard,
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

/// Inputs shared by one bounded storage worker call.
struct BoundedCall<E>
where
    E: CredentialEncryptor + Send + Sync + 'static,
{
    /// Maps a root-clone failure to the operation's typed error.
    map_error: fn(std::io::Error) -> TokenStoreError<E::Error>,
    /// Operation deadline.
    timeout: Duration,
    /// Guard that aborts or retains the duplicate on timeout.
    abort_guard: StorageGuard,
}

impl<E> EncryptedGitHubTokenStore<E>
where
    E: CredentialEncryptor + Send + Sync + 'static,
{
    /// Runs one storage operation on a worker holding a cloned root, encryptor,
    /// in-flight claim, and exclusive lease descriptor for the bounded
    /// operation.
    fn run_bounded<F, T>(
        &self,
        call: BoundedCall<E>,
        operation: F,
    ) -> Result<T, TokenStoreError<E::Error>>
    where
        T: Send + 'static,
        F: FnOnce(Dir, Arc<E>, Duration) -> Result<T, TokenStoreError<E::Error>> + Send + 'static,
    {
        let BoundedCall {
            map_error,
            timeout,
            abort_guard,
        } = call;
        let root = self.root.try_clone().map_err(map_error)?;
        let encryptor = Arc::clone(&self.encryptor);
        run_storage(
            timeout,
            move || operation(root, encryptor, timeout),
            move || abort_guard.abort_on_timeout(),
        )
    }

    /// Runs one bounded storage read, decrypt, and decode on a worker that
    /// keeps the exclusive lease until it finishes or is safely aborted.
    pub(crate) fn read_record_bounded(
        &self,
        lock: ClaimedGuard,
        timeout: Duration,
    ) -> Result<LoadedRecord, TokenStoreError<E::Error>> {
        let span = tracing::info_span!("github_token_store.load");
        let _entered = span.enter();
        let started_at = Instant::now();
        let abort_guard = lock.guard_clone();
        let result = self.run_bounded(
            BoundedCall {
                map_error: TokenStoreError::Read,
                timeout,
                abort_guard,
            },
            move |root, encryptor, t| {
                read_record(LoadedRecordCodec {
                    root: &root,
                    encryptor: encryptor.as_ref(),
                    lease: lock,
                    timeout: t,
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
        lock: ClaimedGuard,
        record: StoredRecord,
        timeout: Duration,
    ) -> Result<(), TokenStoreError<E::Error>> {
        let span = tracing::info_span!("github_token_store.store");
        let _entered = span.enter();
        let started_at = Instant::now();
        let abort_guard = lock.guard_clone();
        self.run_bounded(
            BoundedCall {
                map_error: TokenStoreError::Write,
                timeout,
                abort_guard,
            },
            move |root, encryptor, t| {
                write_record(WriteRequest {
                    root: &root,
                    encryptor: encryptor.as_ref(),
                    lease: lock,
                    record: &record,
                    timeout: t,
                })
            },
        )?;
        info_token_store_write(started_at);
        Ok(())
    }
}

/// Runs `operation` on a worker holding `lock` and maps a timeout to a typed
/// storage error.
fn run_storage<T, E, F, A>(
    timeout: Duration,
    operation: F,
    abort_on_timeout: A,
) -> Result<T, TokenStoreError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
    T: Send + 'static,
    F: FnOnce() -> Result<T, TokenStoreError<E>> + Send + 'static,
    A: FnOnce() -> TimeoutAction,
{
    match run_with_timeout(timeout, abort_on_timeout, operation) {
        Ok(result) => result,
        Err(expired) => Err(TokenStoreError::TimedOut(expired)),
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
        lock: ClaimedGuard,
        timeout: Duration,
    ) -> Result<(), TokenStoreError<E::Error>> {
        let root = self.root.try_clone().map_err(TokenStoreError::Write)?;
        let abort_guard = lock.guard_clone();
        run_storage(
            timeout,
            move || backup::preserve_corrupt(&root, lock),
            move || abort_guard.abort_on_timeout(),
        )
    }
}
