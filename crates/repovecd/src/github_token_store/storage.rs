//! Bounded storage operations run on lease-holding worker closures.
//!
//! The store hands these operations to a worker thread through the bounded
//! runner. Each request owns a duplicate of the exclusive lease descriptor so
//! the lock stays held until an in-flight read, write, or backup finishes, or
//! is released after a timeout that occurs before any mutation begins.

use std::{
    io::{ErrorKind, Read},
    sync::Arc,
    time::Instant,
};

use cap_std::fs_utf8::Dir;

use super::{
    AbortCheck,
    CredentialEncryptor,
    LoadedRecord,
    StorageGuard,
    TOKEN_CREDENTIAL_FILE,
    TokenStoreError,
    atomic_write::{WritePhase, write_atomically_checked},
    record::{self, MAX_CIPHERTEXT_BYTES},
    with_abort,
};

/// Adapts a claimed worker guard to the atomic-write phase boundary.
struct LeasePhase<'a>(&'a StorageGuard);

impl WritePhase for LeasePhase<'_> {
    fn run_mutation<T>(&mut self, mutation: impl FnOnce() -> T) -> Option<T> {
        self.0.run_mutation(mutation)
    }

    fn finish_mutation(&mut self) { self.0.finish_mutation(); }
}

/// Inputs for one bounded durable-record read.
pub(crate) struct LoadedRecordCodec<'a, E> {
    /// Directory capability rooted at the store.
    pub(super) root: &'a Dir,
    /// Encryptor applied to the ciphertext.
    pub(super) encryptor: &'a E,
    /// Duplicated lease descriptor held until the read finishes.
    pub(super) lease: StorageGuard,
    /// Absolute deadline shared by the file read and decrypt.
    pub(super) deadline: Instant,
    /// Source of the bounded ciphertext bytes.
    pub(super) source: Arc<dyn CiphertextSource + Send + Sync>,
}

/// Reads the bounded credential ciphertext from storage.
///
/// The source is a narrow seam so tests can deterministically delay the file
/// read across the storage deadline without relying on a real stalled
/// filesystem.
pub(crate) trait CiphertextSource: Send + Sync {
    /// Reads the credential ciphertext up to the supported limit.
    ///
    /// # Errors
    ///
    /// Returns the underlying storage error, or `NotFound` when the record
    /// does not exist.
    fn read_ciphertext(&self, root: &Dir) -> std::io::Result<BoundedCiphertext>;
}

/// Directory-backed ciphertext reader used by production storage.
pub(crate) struct DirectoryCiphertext;

impl CiphertextSource for DirectoryCiphertext {
    fn read_ciphertext(&self, root: &Dir) -> std::io::Result<BoundedCiphertext> {
        read_ciphertext_bounded(root)
    }
}

/// Inputs for one bounded durable-record write.
pub(crate) struct WriteRequest<'a, E> {
    /// Directory capability rooted at the store.
    pub(super) root: &'a Dir,
    /// Encryptor applied to the encoded record.
    pub(super) encryptor: &'a E,
    /// Duplicated lease descriptor held until the write finishes.
    pub(super) lease: StorageGuard,
    /// Record to encode and persist.
    pub(super) record: &'a record::StoredRecord,
    /// Absolute deadline shared by encrypt and the atomic write.
    pub(super) deadline: Instant,
}

/// Reads, decrypts, and decodes one durable record before its deadline.
///
/// The absolute deadline is checked after the bounded file read and again
/// immediately before decryption, so a worker that resumes after its caller
/// timed out, or after the deadline, returns a typed timeout before starting
/// the credential command. A decrypt that does start receives the deadline and
/// a cancellation predicate; the command runner rechecks both immediately
/// before spawning, and a child whose blocking `spawn` returns after the
/// deadline is terminated when spawn returns.
pub(super) fn read_record<E>(
    request: LoadedRecordCodec<'_, E>,
) -> Result<LoadedRecord, TokenStoreError<E::Error>>
where
    E: CredentialEncryptor + 'static,
{
    let LoadedRecordCodec {
        root,
        encryptor,
        lease,
        deadline,
        source,
    } = request;
    let guard = lease;
    let abort = guard.cancellation_checker(deadline);
    match source.read_ciphertext(root) {
        Ok(BoundedCiphertext::Read(ciphertext)) => {
            if abort.is_cancelled() {
                return Err(TokenStoreError::TimedOut(super::StorageTimeout));
            }
            decrypt_with_abort(encryptor, &ciphertext, deadline, &abort)
                .map_err(TokenStoreError::Decrypt)
                .and_then(record::decode)
        }
        Ok(BoundedCiphertext::TooLarge) => Err(TokenStoreError::RecordTooLarge),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(LoadedRecord::Missing),
        Err(error) => Err(TokenStoreError::Read(error)),
    }
}

/// Outcome of reading the credential file up to its supported limit.
pub(crate) enum BoundedCiphertext {
    /// The file fits within the supported limit.
    Read(Vec<u8>),
    /// The file contains at least one byte past the supported limit.
    TooLarge,
}

/// Reads the credential ciphertext one byte past its supported limit and
/// reports anything larger without allocating beyond that sentinel.
fn read_ciphertext_bounded(root: &Dir) -> std::io::Result<BoundedCiphertext> {
    let file = root.open(TOKEN_CREDENTIAL_FILE)?;
    let mut ciphertext = Vec::with_capacity(MAX_CIPHERTEXT_BYTES.min(8 * 1024));
    let limit = u64::try_from(MAX_CIPHERTEXT_BYTES)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    file.take(limit).read_to_end(&mut ciphertext)?;
    if ciphertext.len() > MAX_CIPHERTEXT_BYTES {
        return Ok(BoundedCiphertext::TooLarge);
    }
    Ok(BoundedCiphertext::Read(ciphertext))
}

/// Encrypts record plaintext with the storage worker abort check installed on
/// the current worker for command-backed adapters.
fn encrypt_with_abort<E: CredentialEncryptor + 'static>(
    encryptor: &E,
    plaintext: &[u8],
    deadline: Instant,
    abort: &AbortCheck,
) -> Result<Vec<u8>, E::Error> {
    with_abort(abort.clone(), || encryptor.encrypt(plaintext, deadline))
}

/// Decrypts record ciphertext with the storage worker abort check installed on
/// the current worker for command-backed adapters.
fn decrypt_with_abort<E: CredentialEncryptor + 'static>(
    encryptor: &E,
    ciphertext: &[u8],
    deadline: Instant,
    abort: &AbortCheck,
) -> Result<Vec<u8>, E::Error> {
    with_abort(abort.clone(), || encryptor.decrypt(ciphertext, deadline))
}

/// Encodes, encrypts, and atomically writes one durable record before its
/// deadline.
///
/// The deadline is checked before encryption starts and again before the
/// atomic write begins, so a worker that resumes after the caller timed out
/// does not start encryption or a filesystem mutation. The encryption command's
/// blocking `spawn` cannot be preempted, so a child whose spawn returns after
/// the deadline is terminated when spawn returns. The complete atomic write
/// remains one claimed mutation closure.
pub(super) fn write_record<E>(request: WriteRequest<'_, E>) -> Result<(), TokenStoreError<E::Error>>
where
    E: CredentialEncryptor + 'static,
{
    let WriteRequest {
        root,
        encryptor,
        lease,
        record,
        deadline,
    } = request;
    let guard = lease;
    let plaintext = record::encode(record)?;
    let abort = guard.cancellation_checker(deadline);
    if abort.is_cancelled() {
        return Err(TokenStoreError::TimedOut(super::StorageTimeout));
    }
    let ciphertext = encrypt_with_abort(encryptor, &plaintext, deadline, &abort)
        .map_err(TokenStoreError::Encrypt)?;
    if ciphertext.len() > MAX_CIPHERTEXT_BYTES {
        return Err(TokenStoreError::RecordTooLarge);
    }
    if abort.is_cancelled() {
        return Err(TokenStoreError::TimedOut(super::StorageTimeout));
    }
    let mut phase = LeasePhase(&guard);
    let committed = write_atomically_checked(root, TOKEN_CREDENTIAL_FILE, &ciphertext, &mut phase)
        .map_err(TokenStoreError::Write)?;
    if committed {
        Ok(())
    } else {
        Err(TokenStoreError::OperationAborted)
    }
}
