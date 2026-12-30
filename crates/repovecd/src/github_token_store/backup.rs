//! Preserve a corrupt credential record before an explicit recovery login.
//!
//! Recovery renames the encrypted credential to an exclusively chosen sibling
//! backup and syncs the directory, so the evidence survives and is never
//! overwritten. If no backup name is free, recovery fails closed rather than
//! destroy the corrupt record.

use std::io::ErrorKind;

use cap_std::fs_utf8::Dir;
use repovec_core::GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE;

use super::{ClaimedGuard, TokenStoreError};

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
pub(super) fn preserve_corrupt<E>(root: &Dir, lease: ClaimedGuard) -> Result<(), TokenStoreError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
{
    let guard = lease;
    match root.metadata(GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(TokenStoreError::Write(error)),
    }
    if !guard.begin_write() {
        return Err(TokenStoreError::OperationAborted);
    }
    for index in 0..MAX_BACKUPS {
        let name = backup_name(index);
        match rename_noreplace(root, GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE, &name) {
            Ok(()) => {
                guard.finish_mutation();
                return sync_directory(root);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => {
                guard.finish_mutation();
                return Err(TokenStoreError::Write(error));
            }
        }
    }
    guard.finish_mutation();
    Err(TokenStoreError::BackupUnavailable)
}

/// Syncs the store directory after a committed rename.
fn sync_directory<E>(root: &Dir) -> Result<(), TokenStoreError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
{
    root.open(".")
        .map_err(TokenStoreError::Write)?
        .sync_all()
        .map_err(TokenStoreError::Write)
}

/// Renames `from` to `to`, failing with `AlreadyExists` rather than replacing
/// an existing destination.
///
/// The Linux `renameat2(2)` no-replace flag makes the destination check atomic,
/// so two concurrent recoveries cannot overwrite each other's backup.
#[cfg(target_os = "linux")]
pub(super) fn rename_noreplace(root: &Dir, from: &str, to: &str) -> std::io::Result<()> {
    rustix::fs::renameat_with(root, from, root, to, rustix::fs::RenameFlags::NOREPLACE)
        .map_err(std::io::Error::from)
}

/// Reports that atomic no-replace renames require Linux.
#[cfg(not(target_os = "linux"))]
pub(super) fn rename_noreplace(_root: &Dir, _from: &str, _to: &str) -> std::io::Result<()> {
    Err(std::io::Error::new(
        ErrorKind::Unsupported,
        "atomic no-replace rename requires Linux",
    ))
}

/// Returns the backup name for an index.
fn backup_name(index: u32) -> String {
    if index == 0 {
        format!("{GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE}.corrupt")
    } else {
        format!("{GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE}.corrupt.{index}")
    }
}
