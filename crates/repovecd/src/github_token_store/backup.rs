//! Preserve a corrupt credential record before an explicit recovery login.
//!
//! Recovery renames the encrypted credential to an exclusively chosen sibling
//! backup and syncs the directory, so the evidence survives and is never
//! overwritten. If no backup name is free, recovery fails closed rather than
//! destroy the corrupt record.

use std::io::ErrorKind;

use repovec_core::GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE;

use super::{CredentialEncryptor, EncryptedGitHubTokenStore, TokenStoreError};

/// Numbered backups attempted before recovery gives up.
const MAX_BACKUPS: u32 = 100;

/// Renames the credential file to the first free backup name and syncs the
/// directory.
///
/// # Errors
///
/// Returns a typed storage error when the file cannot be inspected, renamed,
/// or synced, and [`TokenStoreError::BackupUnavailable`] when every backup name
/// is taken.
pub(super) fn preserve_corrupt<E>(
    store: &EncryptedGitHubTokenStore<E>,
) -> Result<(), TokenStoreError<E::Error>>
where
    E: CredentialEncryptor,
{
    match store.root.metadata(GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(TokenStoreError::Write(error)),
    }
    for index in 0..MAX_BACKUPS {
        let name = backup_name(index);
        match store.root.metadata(&name) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {
                store
                    .root
                    .rename(GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE, &store.root, &name)
                    .map_err(TokenStoreError::Write)?;
                store
                    .root
                    .open(".")
                    .map_err(TokenStoreError::Write)?
                    .sync_all()
                    .map_err(TokenStoreError::Write)?;
                return Ok(());
            }
            Err(error) => return Err(TokenStoreError::Write(error)),
        }
    }
    Err(TokenStoreError::BackupUnavailable)
}

/// Returns the backup name for an index.
fn backup_name(index: u32) -> String {
    if index == 0 {
        format!("{GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE}.corrupt")
    } else {
        format!("{GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE}.corrupt.{index}")
    }
}
