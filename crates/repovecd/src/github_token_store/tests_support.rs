//! Shared fixtures for the token-store and record-codec tests.
//!
//! They provide capability-rooted stores, recording runners, and record builders.

use std::{
    convert::Infallible,
    ffi::OsStr,
    sync::{Arc, Mutex},
    time::Duration,
};
#[cfg(target_os = "linux")]
use std::{
    error::Error,
    io::{BufRead, BufReader},
    process::{Child, ChildStdin, Command, Stdio},
};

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

#[cfg(target_os = "linux")]
use crate::github_token_store::LOCK_FILE;
use crate::github_token_store::{
    CommandOutput,
    CommandRunner,
    CredentialEncryptor,
    EncryptedGitHubTokenStore,
    StdoutCapture,
    StoredRecord,
    TokenStoreError,
};

/// Timeout used by store tests that do not exercise deadline expiry.
pub(super) const TEST_TIMEOUT: Duration = Duration::from_secs(5);

/// Returns a fresh storage deadline `TEST_TIMEOUT` from the monotonic clock.
pub(super) fn test_deadline() -> std::time::Instant {
    crate::github_token_store::test_deadline_after(TEST_TIMEOUT)
}

/// A reversible test encryptor that provides no cryptographic security.
#[derive(Clone, Copy, Debug)]
pub(super) struct PrefixEncryptor;

impl CredentialEncryptor for PrefixEncryptor {
    type Error = Infallible;

    fn encrypt(
        &self,
        plaintext: &[u8],
        _deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
        let mut encrypted = b"encrypted:".to_vec();
        encrypted.extend(plaintext.iter().rev());
        Ok(encrypted)
    }

    fn decrypt(
        &self,
        ciphertext: &[u8],
        _deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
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

    fn encrypt(
        &self,
        plaintext: &[u8],
        _deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
        Ok(plaintext.to_vec())
    }

    fn decrypt(
        &self,
        _ciphertext: &[u8],
        _deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
        Err(DecryptFailure)
    }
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
    #[error("temporary path should be UTF-8")]
    NonUtf8Path(#[source] camino::FromPathBufError),
    /// The store could not be opened.
    #[error("token store setup failed")]
    Store(#[from] TokenStoreError<Infallible>),
}

/// Builds a store in a fresh temporary directory.
pub(super) fn open_store() -> Result<StoreFixture, FixtureError> {
    let tempdir = tempfile::tempdir()?;
    let root = camino::Utf8PathBuf::try_from(tempdir.path().to_path_buf())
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

/// The shared shape of a fixture credential: its identity and lifetime.
#[derive(Clone, Copy, Debug)]
pub(super) struct RecordShape<'a> {
    /// Access secret the fixture stores.
    pub(super) secret: &'a str,
    /// Credential generation the fixture labels.
    pub(super) generation: u128,
    /// Issuance time the fixture records.
    pub(super) issued_at: i64,
    /// Whether the credential carries a refresh token.
    pub(super) has_refresh: bool,
}

impl<'a> RecordShape<'a> {
    /// A shape with no refresh credential, issued at `issued_at`.
    pub(super) const fn plain(secret: &'a str, generation: u128, issued_at: i64) -> Self {
        Self {
            secret,
            generation,
            issued_at,
            has_refresh: false,
        }
    }

    /// Returns the fixture's advertised lifetimes.
    fn lifetime(&self) -> CredentialLifetime {
        CredentialLifetime {
            access: Some(Duration::from_secs(60)),
            refresh: self.has_refresh.then(|| Duration::from_secs(600)),
        }
    }

    /// Returns the fixture's metadata.
    fn metadata(&self) -> CredentialMetadata {
        CredentialMetadata::new(
            CredentialGeneration::from_u128(self.generation),
            UnixSeconds::new(self.issued_at),
            self.lifetime(),
            self.has_refresh,
        )
    }

    /// Returns the fixture's issued credential.
    fn credential(&self) -> IssuedCredential {
        IssuedCredential {
            access_token: AccessToken::new(self.secret, ["repo"]),
            refresh_token: self.has_refresh.then(|| RefreshToken::new("ghr_secret")),
            lifetime: self.lifetime(),
        }
    }
}

/// Builds a `Ready` credential for commit tests.
pub(super) fn ready(secret: &str, generation: u128, issued_at: i64) -> ReadyCredential {
    let shape = RecordShape::plain(secret, generation, issued_at);
    ReadyCredential {
        credential: shape.credential(),
        metadata: shape.metadata(),
    }
}

/// Builds a stored record with an explicit status for persistence tests.
pub(super) fn stored(status: CredentialStatus, shape: RecordShape<'_>) -> StoredRecord {
    StoredRecord {
        status,
        access_token: AccessToken::new(shape.secret, std::iter::empty::<String>()),
        refresh_token: shape.has_refresh.then(|| RefreshToken::new("ghr_secret")),
        metadata: shape.metadata(),
    }
}

/// Builds a committed record with a refresh credential.
pub(super) fn stored_with_refresh(secret: &str, generation: u128) -> StoredRecord {
    let shape = RecordShape {
        secret,
        generation,
        issued_at: 100,
        has_refresh: true,
    };
    stored(CredentialStatus::Ready, shape)
}

/// Records every command invocation and returns fixed output.
#[derive(Clone, Debug)]
pub(super) struct RecordingRunner {
    /// Arguments of each invocation.
    pub(super) calls: Arc<Mutex<Vec<Vec<String>>>>,
    /// Standard input of each invocation.
    pub(super) stdins: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl RecordingRunner {
    /// Creates an empty recorder.
    pub(super) fn new() -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            stdins: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Returns the recorded argument vectors.
    pub(super) fn calls(&self) -> Vec<Vec<String>> {
        self.calls
            .lock()
            .map_or_else(|poison| poison.into_inner().clone(), |calls| calls.clone())
    }

    /// Returns the recorded standard-input payloads.
    pub(super) fn stdins(&self) -> Vec<Vec<u8>> {
        self.stdins.lock().map_or_else(
            |poison| poison.into_inner().clone(),
            |stdins| stdins.clone(),
        )
    }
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
        if let Ok(mut calls) = self.calls.lock() {
            calls.push(collected.clone());
        }
        if let Ok(mut stdins) = self.stdins.lock() {
            stdins.push(invocation.stdin.to_vec());
        }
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
                stdout_capture: StdoutCapture::Complete,
            });
        }
        Ok(CommandOutput {
            status_code: Some(0),
            stderr: Vec::new(),
            stdout: b"ciphertext".to_vec(),
            timed_out: false,
            reaped: true,
            stdout_capture: StdoutCapture::Complete,
        })
    }
}

/// A child process holding the credential lock whose cleanup is guaranteed.
#[cfg(target_os = "linux")]
pub(super) struct HolderProcess {
    /// Spawned shell process.
    child: Option<Child>,
    /// Standard input used as the release signal.
    stdin: Option<ChildStdin>,
}

#[cfg(target_os = "linux")]
impl HolderProcess {
    /// Spawns a lock holder that waits for a newline on standard input.
    pub(super) fn spawn(root: &camino::Utf8Path) -> Result<Self, Box<dyn Error>> {
        let child = Command::new("sh")
            .arg("-c")
            .arg("exec 9>\"$1\"; flock -n 9 || exit 9; printf 'ready\\n'; read line; exit 0")
            .arg("sh")
            .arg(LOCK_FILE)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut spawned = child;
        let stdin = spawned.stdin.take();
        Ok(Self {
            child: Some(spawned),
            stdin,
        })
    }

    /// Waits for the holder's readiness line.
    pub(super) fn wait_ready(&mut self) -> Result<bool, Box<dyn Error>> {
        let Some(child) = self.child.as_mut() else {
            return Ok(false);
        };
        let Some(stdout) = child.stdout.take() else {
            return Ok(false);
        };
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _read = reader.read_line(&mut line)?;
        Ok(line.trim() == "ready")
    }

    /// Signals the holder to release and waits for it to exit.
    pub(super) fn release(&mut self) -> Result<(), Box<dyn Error>> {
        drop(self.stdin.take());
        if let Some(mut child) = self.child.take() {
            let status = child.wait()?;
            if !status.success() {
                return Err(format!("the holder process exited with {status}").into());
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
impl Drop for HolderProcess {
    fn drop(&mut self) {
        drop(self.stdin.take());
        if let Some(mut child) = self.child.take() {
            let _kill = child.kill();
            let _reap = child.wait();
        }
    }
}
