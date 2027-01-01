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
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

use camino::{Utf8Path, Utf8PathBuf};
use cap_std::{ambient_authority, fs_utf8::Dir};
use repovec_core::GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE;

mod atomic_write;
mod backup;
mod bounded_io;
mod bounded_store;
mod command_runner;
mod credential_transform;
mod encryptor;
mod errors;
mod lease;
mod lease_acquisition;
mod observability;
mod record;
mod redaction;
mod storage;
mod worker_pool;

pub(crate) use bounded_io::AbortCheck;
pub use bounded_io::StorageTimeout;
#[cfg(test)]
use bounded_io::deadline_after;
use bounded_io::{StorageGuard, TimeoutAction, run_with_deadline};
pub use command_runner::{
    CommandInvocation,
    CommandOutput,
    CommandRunner,
    StdoutCapture,
    SystemCommandRunner,
};
pub use encryptor::SystemdCredsEncryptor;
pub use errors::{SystemdCredsError, TokenStoreError};
pub(crate) use lease::LeaseSession;
pub use lease::{CredentialLease, LOCK_FILE, LeaseError, StoredStatus};
use observability::{info_token_store_load, info_token_store_write};
pub(crate) use record::{LoadedRecord, StoredRecord};
pub use redaction::LossyStderr;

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
///         _deadline: std::time::Instant,
///     ) -> Result<Vec<u8>, Self::Error> {
///         let mut ciphertext = b"encrypted:".to_vec();
///         ciphertext.extend_from_slice(plaintext);
///         Ok(ciphertext)
///     }
///
///     fn decrypt(
///         &self,
///         ciphertext: &[u8],
///         _deadline: std::time::Instant,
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

    /// Encrypts plaintext record bytes before `deadline`.
    ///
    /// Implementations must not start a new effect once `deadline` has been
    /// reached and must bound any command or child operation to the time
    /// remaining before it.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when encryption fails or exceeds `deadline`.
    fn encrypt(&self, plaintext: &[u8], deadline: Instant) -> Result<Vec<u8>, Self::Error>;

    /// Decrypts ciphertext record bytes before `deadline`.
    ///
    /// Implementations must not start a new effect once `deadline` has been
    /// reached and must bound any command or child operation to the time
    /// remaining before it.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when decryption fails or exceeds `deadline`.
    fn decrypt(&self, ciphertext: &[u8], deadline: Instant) -> Result<Vec<u8>, Self::Error>;
}

// Thread-local abort check installed for the storage worker's encryptor call.
//
// The public encryptor trait carries only the absolute deadline. A
// command-backed encryptor reads this scoped hook to refuse starting a child
// when its pre-spawn check observes that the caller aborted; a `spawn` already
// in progress cannot be preempted. The hook does not expose the crate-private
// abort type in the public trait.
thread_local! {
    /// Active storage-worker abort check, if any.
    static ACTIVE_ABORT: std::cell::RefCell<Option<AbortCheck>> =
        const { std::cell::RefCell::new(None) };
}

/// Installs `abort` as the current worker's abort check while running `work`,
/// restoring the previous value on all exits.
pub(crate) fn with_abort<T>(abort: AbortCheck, work: impl FnOnce() -> T) -> T {
    struct Restore<'a> {
        /// Previous abort check to restore.
        previous: Option<AbortCheck>,
        /// Marker type tying restore lifetime.
        _marker: std::marker::PhantomData<&'a ()>,
    }
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            ACTIVE_ABORT.with(|slot| {
                *slot.borrow_mut() = self.previous.take();
            });
        }
    }
    let previous = ACTIVE_ABORT.with(|slot| slot.borrow_mut().replace(abort));
    let _restore = Restore {
        previous,
        _marker: std::marker::PhantomData,
    };
    work()
}

/// Returns whether the current worker's active abort check reports abort or an
/// expired deadline.
pub(crate) fn active_abort_cancelled() -> bool {
    ACTIVE_ABORT.with(|slot| slot.borrow().as_ref().is_some_and(AbortCheck::is_cancelled))
}

/// Encrypted GitHub token store rooted below `/etc/repovec`.
pub struct EncryptedGitHubTokenStore<E> {
    /// Directory capability that roots all encrypted credential file access.
    root: Dir,
    /// Adapter responsible for encrypting writes and decrypting reads.
    encryptor: Arc<E>,
    /// Store-wide in-flight slot shared by every lease and worker on this
    /// store, so a timed-out worker keeps later acquisitions busy until it
    /// returns.
    in_flight: Arc<AtomicBool>,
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
            .map(|opened_root| Self::from_root(opened_root, encryptor))
            .map_err(TokenStoreError::OpenRoot)
    }

    /// Opens a token store rooted at `root` before `deadline`.
    ///
    /// Opening the directory can block on a stalled filesystem, so the work
    /// runs on the bounded storage worker. A timeout returns
    /// [`TokenStoreError::TimedOut`] without creating a usable store.
    pub(crate) fn open_by(
        root: Utf8PathBuf,
        encryptor: E,
        deadline: Instant,
    ) -> Result<Self, TokenStoreError<E::Error>> {
        let root_path = root;
        let shared_encryptor = Arc::new(encryptor);
        let worker_encryptor = Arc::clone(&shared_encryptor);
        let outcome = run_with_deadline(
            deadline,
            || TimeoutAction::Release,
            move || {
                Dir::open_ambient_dir(&root_path, ambient_authority())
                    .map(|opened_root| Self::from_root(opened_root, worker_encryptor))
                    .map_err(TokenStoreError::OpenRoot)
            },
        );
        match outcome {
            Ok(Ok(store)) => Ok(store),
            Ok(Err(error)) => Err(error),
            Err(expired) => Err(TokenStoreError::TimedOut(expired)),
        }
    }

    /// Wraps an already opened root capability and encryptor as a store.
    fn from_root(root: Dir, encryptor: impl Into<Arc<E>>) -> Self {
        Self {
            root,
            encryptor: encryptor.into(),
            in_flight: Arc::new(AtomicBool::new(false)),
        }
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

    /// Acquires the exclusive writer lease before `deadline`.
    ///
    /// Only the potentially blocking `open(2)` of the stable lock file runs on
    /// the storage worker. The advisory `flock(2)` call is non-blocking and
    /// runs in the caller after the open completes, so a timeout cannot leave
    /// a worker that later acquires or holds the lock: an abandoned worker
    /// that resumes drops its descriptor without locking. An in-flight claim
    /// from another worker returns [`LeaseError::Busy`], and an open that does
    /// not finish before `deadline` returns [`LeaseError::TimedOut`].
    pub(crate) fn acquire_lease_by(
        &self,
        deadline: Instant,
    ) -> Result<CredentialLease<'_, E>, LeaseError> {
        if self.in_flight.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(LeaseError::Busy);
        }
        CredentialLease::acquire_by(self, deadline)
    }

    /// Convenience wrapper computing a deadline `timeout` from now.
    #[cfg(test)]
    pub(crate) fn acquire_lease_bounded(
        &self,
        timeout: Duration,
    ) -> Result<CredentialLease<'_, E>, LeaseError> {
        self.acquire_lease_by(deadline_after(Instant::now(), timeout))
    }

    /// Reports whether a storage worker still holds this store's in-flight
    /// claim.
    #[cfg(test)]
    pub(crate) fn has_in_flight_worker(&self) -> bool {
        self.in_flight.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Returns the relative credential filename.
    #[must_use]
    pub const fn credential_file() -> &'static str { TOKEN_CREDENTIAL_FILE }
}

impl<E> std::fmt::Debug for EncryptedGitHubTokenStore<E> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EncryptedGitHubTokenStore")
            .finish_non_exhaustive()
    }
}

/// Returns a fresh storage deadline `timeout` from the monotonic clock.
#[cfg(test)]
pub(super) fn test_deadline_after(timeout: Duration) -> Instant {
    deadline_after(Instant::now(), timeout)
}

#[cfg(test)]
#[path = "bounded_io_tests.rs"]
mod bounded_io_tests;
#[cfg(test)]
#[path = "bounded_storage_tests.rs"]
mod bounded_storage_tests;
#[cfg(test)]
mod encryptor_tests;
#[cfg(test)]
#[path = "lease_tests.rs"]
mod lease_tests;
#[cfg(test)]
#[path = "limit_tests.rs"]
mod limit_tests;
#[cfg(test)]
#[path = "read_delay_tests.rs"]
mod read_delay_tests;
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
