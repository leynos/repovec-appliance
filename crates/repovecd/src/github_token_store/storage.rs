//! Bounded storage operations run on lease-holding worker closures.
//!
//! The store hands these operations to a worker thread through the bounded
//! runner. Each request owns a duplicate of the exclusive lease descriptor so
//! the lock stays held until an in-flight read, write, or backup finishes.

use std::time::Duration;

use cap_std::fs_utf8::Dir;

use super::{
    CredentialEncryptor,
    LeaseGuard,
    LoadedRecord,
    TOKEN_CREDENTIAL_FILE,
    TokenStoreError,
    atomic_write::write_atomically,
    record::{self, MAX_RECORD_BYTES},
};

/// Overhead allowance added to the plaintext record limit for ciphertext.
const CIPHERTEXT_OVERHEAD: usize = 1024;

/// Inputs for one bounded durable-record read.
pub(crate) struct LoadedRecordCodec<'a, E> {
    /// Directory capability rooted at the store.
    pub(super) root: &'a Dir,
    /// Encryptor applied to the ciphertext.
    pub(super) encryptor: &'a E,
    /// Duplicated lease descriptor held until the read finishes.
    pub(super) lease: LeaseGuard,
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
    pub(super) lease: LeaseGuard,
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
    match root.read(TOKEN_CREDENTIAL_FILE) {
        Ok(ciphertext) => {
            if ciphertext.len() > MAX_RECORD_BYTES + CIPHERTEXT_OVERHEAD {
                return Err(TokenStoreError::RecordTooLarge);
            }
            encryptor
                .decrypt(&ciphertext, timeout)
                .map_err(TokenStoreError::Decrypt)
                .and_then(record::decode)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(LoadedRecord::Missing),
        Err(error) => Err(TokenStoreError::Read(error)),
    }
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
    let _lease = lease;
    let plaintext = record::encode(record)?;
    let ciphertext = encryptor
        .encrypt(&plaintext, timeout)
        .map_err(TokenStoreError::Encrypt)?;
    write_atomically(root, TOKEN_CREDENTIAL_FILE, &ciphertext).map_err(TokenStoreError::Write)
}
