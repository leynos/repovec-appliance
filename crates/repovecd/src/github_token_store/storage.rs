//! Bounded storage operations run on lease-holding worker closures.
//!
//! The store hands these operations to a worker thread through the bounded
//! runner. Each request owns a duplicate of the exclusive lease descriptor so
//! the lock stays held until an in-flight read, write, or backup finishes, or
//! is released after a timeout that occurs before any mutation begins.

use std::{
    io::{ErrorKind, Read},
    time::Duration,
};

use cap_std::fs_utf8::Dir;

use super::{
    CredentialEncryptor,
    LoadedRecord,
    StorageGuard,
    TOKEN_CREDENTIAL_FILE,
    TokenStoreError,
    atomic_write::{WritePhase, write_atomically_checked},
    record::{self, MAX_CIPHERTEXT_BYTES},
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
    /// Remaining read deadline passed to the decryptor.
    pub(super) timeout: Duration,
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
    /// Remaining write deadline passed to the encryptor.
    pub(super) timeout: Duration,
}

/// Reads, decrypts, and decodes one durable record within its request timeout.
pub(super) fn read_record<E>(
    request: LoadedRecordCodec<'_, E>,
) -> Result<LoadedRecord, TokenStoreError<E::Error>>
where
    E: CredentialEncryptor,
{
    let LoadedRecordCodec {
        root,
        encryptor,
        lease,
        timeout,
    } = request;
    let _lease = lease;
    match read_ciphertext_bounded(root) {
        Ok(BoundedCiphertext::Read(ciphertext)) => encryptor
            .decrypt(&ciphertext, timeout)
            .map_err(TokenStoreError::Decrypt)
            .and_then(record::decode),
        Ok(BoundedCiphertext::TooLarge) => Err(TokenStoreError::RecordTooLarge),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(LoadedRecord::Missing),
        Err(error) => Err(TokenStoreError::Read(error)),
    }
}

/// Outcome of reading the credential file up to its supported limit.
enum BoundedCiphertext {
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

/// Encodes, encrypts, and atomically writes one durable record within its
/// request timeout.
pub(super) fn write_record<E>(request: WriteRequest<'_, E>) -> Result<(), TokenStoreError<E::Error>>
where
    E: CredentialEncryptor,
{
    let WriteRequest {
        root,
        encryptor,
        lease,
        record,
        timeout,
    } = request;
    let guard = lease;
    let plaintext = record::encode(record)?;
    let ciphertext = encryptor
        .encrypt(&plaintext, timeout)
        .map_err(TokenStoreError::Encrypt)?;
    if ciphertext.len() > MAX_CIPHERTEXT_BYTES {
        return Err(TokenStoreError::RecordTooLarge);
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
