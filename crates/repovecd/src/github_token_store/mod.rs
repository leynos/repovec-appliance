//! Encrypted storage adapter for GitHub OAuth credentials.
//!
//! The adapter owns three things: the versioned plaintext record, the exclusive
//! writer lease, and the `systemd-creds` boundary. A stored credential is
//! written only through a held [`CredentialLease`], so no path can replace the
//! record without excluding other writers. The record is encoded before it is
//! encrypted, and a prefixed record that fails to decode is corrupt: it is
//! never retried as a legacy bare bearer.
//!
//! Consumers obtain credentials through the lifecycle operation
//! (`repovecd::github_token_lifecycle`), never through a store-level token
//! reader. The store exposes only the record codec, the exclusive lease, and
//! the `systemd-creds` encryption boundary.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use camino::{Utf8Path, Utf8PathBuf};
use cap_std::{ambient_authority, fs_utf8::Dir};
use repovec_core::GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE;

mod atomic_write;
mod backup;
mod bounded_io;
mod command_runner;
mod credential_transform;
mod errors;
mod lease;
mod observability;
mod record;
mod redaction;
mod storage;

pub use bounded_io::StorageTimeout;
use bounded_io::{LeaseGuard, run_with_timeout};
pub use command_runner::{
    CommandInvocation,
    CommandOutput,
    CommandRunner,
    StdoutCapture,
    SystemCommandRunner,
};
use credential_transform::{SystemdCredsTransform, run_systemd_creds_file_transform};
pub use errors::{SystemdCredsError, TokenStoreError};
pub(crate) use lease::LeaseSession;
pub use lease::{CredentialLease, LOCK_FILE, LeaseError, StoredStatus};
use observability::{info_token_store_load, info_token_store_write};
pub(crate) use record::{LoadedRecord, StoredRecord};
pub use redaction::LossyStderr;
use storage::{LoadedRecordCodec, WriteRequest, read_record, write_record};

/// Credential identity supplied to both systemd encryption and decryption.
const TOKEN_CREDENTIAL_NAME: &str = "repovec-github-oauth-token";
/// Relative encrypted credential filename shared with the appliance configuration.
const TOKEN_CREDENTIAL_FILE: &str = GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE;
/// Deadline covering one `systemd-creds` invocation, capped by any remaining
/// operation budget by the caller.
pub(crate) const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// Encrypts and decrypts record material before filesystem persistence.
///
/// # Examples
///
/// ```
/// use std::convert::Infallible;
///
/// use repovecd::github_token_store::CredentialEncryptor;
///
/// #[derive(Clone, Debug)]
/// struct PrefixEncryptor;
///
/// impl CredentialEncryptor for PrefixEncryptor {
///     type Error = Infallible;
///
///     fn encrypt(
///         &self,
///         plaintext: &[u8],
///         _timeout: std::time::Duration,
///     ) -> Result<Vec<u8>, Self::Error> {
///         let mut ciphertext = b"encrypted:".to_vec();
///         ciphertext.extend_from_slice(plaintext);
///         Ok(ciphertext)
///     }
///
///     fn decrypt(
///         &self,
///         ciphertext: &[u8],
///         _timeout: std::time::Duration,
///     ) -> Result<Vec<u8>, Self::Error> {
///         Ok(ciphertext
///             .strip_prefix(b"encrypted:")
///             .unwrap_or(ciphertext)
///             .to_vec())
///     }
/// }
/// ```
pub trait CredentialEncryptor {
    /// Error returned by the encryption adapter.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Encrypts plaintext record bytes within `timeout`.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when encryption fails or exceeds `timeout`.
    fn encrypt(&self, plaintext: &[u8], timeout: Duration) -> Result<Vec<u8>, Self::Error>;

    /// Decrypts ciphertext record bytes within `timeout`.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when decryption fails or exceeds `timeout`.
    fn decrypt(&self, ciphertext: &[u8], timeout: Duration) -> Result<Vec<u8>, Self::Error>;
}

/// Encrypted GitHub token store rooted below `/etc/repovec`.
pub struct EncryptedGitHubTokenStore<E> {
    /// Directory capability that roots all encrypted credential file access.
    root: Dir,
    /// Adapter responsible for encrypting writes and decrypting reads.
    encryptor: Arc<E>,
}

impl<E> std::fmt::Debug for EncryptedGitHubTokenStore<E> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EncryptedGitHubTokenStore")
            .finish_non_exhaustive()
    }
}

impl<E> EncryptedGitHubTokenStore<E>
where
    E: CredentialEncryptor + Send + Sync + 'static,
{
    /// Opens a token store rooted at the supplied directory.
    ///
    /// # Errors
    ///
    /// Returns an error if the directory cannot be opened.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use repovecd::github_token_store::{EncryptedGitHubTokenStore, SystemCommandRunner, SystemdCredsEncryptor};
    /// # fn open_store(root: &camino::Utf8Path) -> Result<(), Box<dyn std::error::Error>> {
    /// let encryptor = SystemdCredsEncryptor::new(SystemCommandRunner);
    /// let store = EncryptedGitHubTokenStore::open(root, encryptor)?;
    ///
    /// assert_eq!(
    ///     EncryptedGitHubTokenStore::<SystemdCredsEncryptor<SystemCommandRunner>>::credential_file(),
    ///     "github-oauth-token.cred",
    /// );
    /// # Ok(())
    /// # }
    /// ```
    pub fn open(root: &Utf8Path, encryptor: E) -> Result<Self, TokenStoreError<E::Error>> {
        Dir::open_ambient_dir(root, ambient_authority())
            .map(|opened_root| Self {
                root: opened_root,
                encryptor: Arc::new(encryptor),
            })
            .map_err(TokenStoreError::OpenRoot)
    }

    /// Acquires the exclusive writer lease without waiting.
    ///
    /// # Errors
    ///
    /// Returns [`LeaseError::Busy`] immediately when another operation holds
    /// the lease, and a typed error when the lock file cannot be opened or
    /// locked.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// # use repovecd::github_token_store::{EncryptedGitHubTokenStore, SystemCommandRunner, SystemdCredsEncryptor};
    /// # fn lease(root: &camino::Utf8Path) -> Result<(), Box<dyn std::error::Error>> {
    /// let store =
    ///     EncryptedGitHubTokenStore::open(root, SystemdCredsEncryptor::new(SystemCommandRunner))?;
    /// let lease = store.acquire_lease()?;
    /// drop(lease);
    /// # Ok(())
    /// # }
    /// ```
    pub fn acquire_lease(&self) -> Result<CredentialLease<'_, E>, LeaseError> {
        CredentialLease::acquire(self)
    }

    /// Returns the relative credential filename.
    #[must_use]
    pub const fn credential_file() -> &'static str { TOKEN_CREDENTIAL_FILE }

    /// Runs one storage operation on a worker holding a cloned root, encryptor,
    /// and exclusive lease descriptor for the bounded operation.
    fn run_bounded<F, T>(
        &self,
        map_error: fn(std::io::Error) -> TokenStoreError<E::Error>,
        timeout: Duration,
        operation: F,
    ) -> Result<T, TokenStoreError<E::Error>>
    where
        T: Send + 'static,
        F: FnOnce(Dir, Arc<E>, Duration) -> Result<T, TokenStoreError<E::Error>> + Send + 'static,
    {
        let root = self.root.try_clone().map_err(map_error)?;
        let encryptor = Arc::clone(&self.encryptor);
        run_storage(timeout, move || operation(root, encryptor, timeout))
    }

    /// Runs one bounded storage read, decrypt, and decode on a worker that
    /// keeps the exclusive lease until it finishes.
    pub(crate) fn read_record_bounded(
        &self,
        lock: LeaseGuard,
        timeout: Duration,
    ) -> Result<LoadedRecord, TokenStoreError<E::Error>> {
        let span = tracing::info_span!("github_token_store.load");
        let _entered = span.enter();
        let started_at = Instant::now();
        let result = self.run_bounded(TokenStoreError::Read, timeout, move |root, encryptor, t| {
            read_record(LoadedRecordCodec {
                root: &root,
                encryptor: encryptor.as_ref(),
                lease: lock,
                timeout: t,
            })
        });
        if result.is_ok() {
            info_token_store_load(started_at);
        }
        result
    }

    /// Runs one bounded encode, encrypt, and atomic write on a worker that
    /// keeps the exclusive lease until it finishes.
    pub(crate) fn write_record_bounded(
        &self,
        lock: LeaseGuard,
        record: StoredRecord,
        timeout: Duration,
    ) -> Result<(), TokenStoreError<E::Error>> {
        let span = tracing::info_span!("github_token_store.store");
        let _entered = span.enter();
        let started_at = Instant::now();
        self.run_bounded(
            TokenStoreError::Write,
            timeout,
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
        lock: LeaseGuard,
        timeout: Duration,
    ) -> Result<(), TokenStoreError<E::Error>> {
        let root = self.root.try_clone().map_err(TokenStoreError::Write)?;
        run_storage(timeout, move || backup::preserve_corrupt(&root, lock))
    }
}

/// Runs `operation` on a worker holding `lock` and maps a timeout to a typed
/// storage error.
fn run_storage<T, E, F>(timeout: Duration, operation: F) -> Result<T, TokenStoreError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
    T: Send + 'static,
    F: FnOnce() -> Result<T, TokenStoreError<E>> + Send + 'static,
{
    match run_with_timeout(timeout, operation) {
        Ok(result) => result,
        Err(expired) => Err(TokenStoreError::TimedOut(expired)),
    }
}

/// Runs `systemd-creds` for credential encryption and decryption.
#[derive(Clone, Debug)]
pub struct SystemdCredsEncryptor<R> {
    /// Process boundary used to invoke the credential transformation command.
    runner: R,
    /// Executable path used for both encryption and decryption.
    command: Utf8PathBuf,
}

impl<R> SystemdCredsEncryptor<R>
where
    R: CommandRunner,
{
    /// Creates an encryptor using the supplied command runner.
    #[must_use]
    pub fn new(runner: R) -> Self {
        Self {
            runner,
            command: Utf8PathBuf::from("systemd-creds"),
        }
    }

    /// Creates an encryptor with an explicit `systemd-creds` path.
    #[must_use]
    pub const fn with_command(runner: R, command: Utf8PathBuf) -> Self { Self { runner, command } }
}

impl<R> SystemdCredsEncryptor<R>
where
    R: CommandRunner,
{
    /// Runs one `systemd-creds` transformation over the credential payload
    /// within `timeout`, never exceeding the fixed command limit.
    fn transform(
        &self,
        operation: &'static str,
        input: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, SystemdCredsError<R::Error>> {
        run_systemd_creds_file_transform(&SystemdCredsTransform {
            runner: &self.runner,
            command: &self.command,
            operation,
            name: Some(TOKEN_CREDENTIAL_NAME),
            input,
            timeout: timeout.min(COMMAND_TIMEOUT),
        })
    }
}

impl<R> CredentialEncryptor for SystemdCredsEncryptor<R>
where
    R: CommandRunner + Send + Sync + 'static,
{
    type Error = SystemdCredsError<R::Error>;

    fn encrypt(&self, plaintext: &[u8], timeout: Duration) -> Result<Vec<u8>, Self::Error> {
        self.transform("encrypt", plaintext, timeout)
    }

    fn decrypt(&self, ciphertext: &[u8], timeout: Duration) -> Result<Vec<u8>, Self::Error> {
        self.transform("decrypt", ciphertext, timeout)
    }
}

#[cfg(test)]
#[path = "bounded_storage_tests.rs"]
mod bounded_storage_tests;
#[cfg(test)]
mod encryptor_tests;
#[cfg(test)]
#[path = "lease_tests.rs"]
mod lease_tests;
#[cfg(test)]
mod record_tests;
#[cfg(test)]
#[path = "tests_support.rs"]
mod support;
#[cfg(test)]
#[path = "systemd_creds_tests.rs"]
mod systemd_creds_tests;
#[cfg(test)]
mod tests;
