//! Shared fixtures for the token-store and record-codec tests.

use std::{cell::RefCell, convert::Infallible, ffi::OsStr, path::PathBuf, rc::Rc, time::Duration};

use cap_std::{ambient_authority, fs_utf8::Dir};
use repovec_core::github_oauth::{
    AccessToken,
    IssuedCredential,
    lifecycle::{
        CredentialGeneration,
        CredentialLifetime,
        CredentialMetadata,
        CredentialStatus,
        ReadyCredential,
        RefreshToken,
        UnixSeconds,
    },
};
use thiserror::Error;

use crate::github_token_store::{
    CommandOutput,
    CommandRunner,
    CredentialEncryptor,
    EncryptedGitHubTokenStore,
    StoredRecord,
    TokenStoreError,
};

/// A reversible test encryptor that provides no cryptographic security.
#[derive(Clone, Copy, Debug)]
pub(super) struct PrefixEncryptor;

impl CredentialEncryptor for PrefixEncryptor {
    type Error = Infallible;

    fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, Self::Error> {
        let mut encrypted = b"encrypted:".to_vec();
        encrypted.extend(plaintext.iter().rev());
        Ok(encrypted)
    }

    fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>, Self::Error> {
        let encrypted = ciphertext.strip_prefix(b"encrypted:").unwrap_or(ciphertext);
        Ok(encrypted.iter().rev().copied().collect())
    }
}

/// The failure returned by the always-failing test decryptor.
#[derive(Clone, Copy, Debug, Eq, thiserror::Error, PartialEq)]
#[error("the test decryptor always fails")]
pub(super) struct DecryptFailure;

/// An encryptor that always fails to decrypt.
#[derive(Clone, Copy, Debug)]
pub(super) struct FailingDecryptor;

impl CredentialEncryptor for FailingDecryptor {
    type Error = DecryptFailure;

    fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, Self::Error> { Ok(plaintext.to_vec()) }

    fn decrypt(&self, _ciphertext: &[u8]) -> Result<Vec<u8>, Self::Error> { Err(DecryptFailure) }
}

/// A store rooted in a temporary directory.
pub(super) struct StoreFixture {
    /// Temporary directory keeping the root alive.
    pub(super) _tempdir: tempfile::TempDir,
    /// UTF-8 root path.
    pub(super) root: camino::Utf8PathBuf,
    /// Store rooted at the temporary directory.
    pub(super) store: EncryptedGitHubTokenStore<PrefixEncryptor>,
}

/// Failure while building a store fixture.
#[derive(Debug, Error)]
pub(super) enum FixtureError {
    /// The temporary directory could not be created.
    #[error("tempdir should be created")]
    TempDir(#[from] std::io::Error),
    /// The temporary path was not UTF-8.
    #[error("temporary path should be UTF-8: {0:?}")]
    NonUtf8Path(PathBuf),
    /// The store could not be opened.
    #[error("token store setup failed")]
    Store(#[from] TokenStoreError<Infallible>),
}

/// Builds a store in a fresh temporary directory.
pub(super) fn open_store() -> Result<StoreFixture, FixtureError> {
    let tempdir = tempfile::tempdir()?;
    let root = camino::Utf8PathBuf::from_path_buf(tempdir.path().to_path_buf())
        .map_err(FixtureError::NonUtf8Path)?;
    let store = EncryptedGitHubTokenStore::open(&root, PrefixEncryptor)?;
    Ok(StoreFixture {
        _tempdir: tempdir,
        root,
        store,
    })
}

/// Reads one file from the store root.
pub(super) fn read_root_file(root: &camino::Utf8Path, name: &str) -> std::io::Result<Vec<u8>> {
    let readable = Dir::open_ambient_dir(root, ambient_authority())?;
    readable.read(name)
}

/// Writes one file directly into the store root for corrupt-record tests.
///
/// # Errors
///
/// Returns an I/O error when the root cannot be opened or the write fails.
pub(super) fn write_root_file(
    root: &camino::Utf8Path,
    name: &str,
    contents: &[u8],
) -> std::io::Result<()> {
    let writable = Dir::open_ambient_dir(root, ambient_authority())?;
    crate::github_token_store::atomic_write::write_atomically(&writable, name, contents)
}

/// Builds an issued credential with one access token and no refresh token.
pub(super) fn issued(secret: &str) -> IssuedCredential {
    IssuedCredential {
        access_token: AccessToken::new(secret, ["repo"]),
        refresh_token: None,
        lifetime: CredentialLifetime {
            access: Some(Duration::from_secs(60)),
            refresh: None,
        },
    }
}

/// Builds issued metadata with the supplied generation and issuance time.
pub(super) fn metadata(generation: u128, issued_at: i64, has_refresh: bool) -> CredentialMetadata {
    CredentialMetadata::new(
        CredentialGeneration::from_u128(generation),
        UnixSeconds::new(issued_at),
        CredentialLifetime {
            access: Some(Duration::from_secs(60)),
            refresh: has_refresh.then(|| Duration::from_secs(600)),
        },
        has_refresh,
    )
}

/// Builds a `Ready` credential for commit tests.
pub(super) fn ready(secret: &str, generation: u128, issued_at: i64) -> ReadyCredential {
    ReadyCredential {
        credential: issued(secret),
        metadata: metadata(generation, issued_at, false),
    }
}

/// Builds a stored record with an explicit status for persistence tests.
pub(super) fn stored(
    status: CredentialStatus,
    secret: &str,
    generation: u128,
    issued_at: i64,
) -> StoredRecord {
    StoredRecord {
        status,
        access_token: AccessToken::new(secret, std::iter::empty::<String>()),
        refresh_token: None,
        metadata: metadata(generation, issued_at, false),
    }
}

/// Builds a committed record with a refresh credential.
pub(super) fn stored_with_refresh(secret: &str, generation: u128) -> StoredRecord {
    StoredRecord {
        status: CredentialStatus::Ready,
        access_token: AccessToken::new(secret, std::iter::empty::<String>()),
        refresh_token: Some(RefreshToken::new("ghr_secret")),
        metadata: metadata(generation, 100, true),
    }
}

/// Records every command invocation and returns fixed output.
#[derive(Clone, Debug)]
pub(super) struct RecordingRunner {
    /// Arguments of each invocation.
    pub(super) calls: Rc<RefCell<Vec<Vec<String>>>>,
    /// Standard input of each invocation.
    pub(super) stdins: Rc<RefCell<Vec<Vec<u8>>>>,
}

impl RecordingRunner {
    /// Creates an empty recorder.
    pub(super) fn new() -> Self {
        Self {
            calls: Rc::new(RefCell::new(Vec::new())),
            stdins: Rc::new(RefCell::new(Vec::new())),
        }
    }

    /// Returns the recorded argument vectors.
    pub(super) fn calls(&self) -> Vec<Vec<String>> { self.calls.borrow().clone() }

    /// Returns the recorded standard-input payloads.
    pub(super) fn stdins(&self) -> Vec<Vec<u8>> { self.stdins.borrow().clone() }
}

impl CommandRunner for RecordingRunner {
    type Error = Infallible;

    fn run<I, S>(
        &self,
        invocation: crate::github_token_store::CommandInvocation<'_, I>,
    ) -> Result<CommandOutput, Self::Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let collected = invocation
            .args
            .into_iter()
            .map(|arg| arg.as_ref().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        self.calls.borrow_mut().push(collected.clone());
        self.stdins.borrow_mut().push(invocation.stdin.to_vec());
        if collected
            .last()
            .is_none_or(|output_path| output_path != "-")
        {
            return Ok(CommandOutput {
                status_code: Some(2),
                stderr: b"missing stdout marker".to_vec(),
                stdout: Vec::new(),
                timed_out: false,
                reaped: true,
                stdout_overflow: false,
            });
        }
        Ok(CommandOutput {
            status_code: Some(0),
            stderr: Vec::new(),
            stdout: b"ciphertext".to_vec(),
            timed_out: false,
            reaped: true,
            stdout_overflow: false,
        })
    }
}
