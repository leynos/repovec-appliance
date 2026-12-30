//! Preserve a corrupt credential record before an explicit recovery login.
//!
//! Recovery renames the encrypted credential to an exclusively chosen sibling
//! backup and syncs the directory, so the evidence survives and is never
//! overwritten. If no backup name is free, recovery fails closed rather than
//! destroy the corrupt record.

use std::io::ErrorKind;

use cap_std::fs_utf8::Dir;
use repovec_core::GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE;

use super::{StorageGuard, TokenStoreError};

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
pub(super) fn preserve_corrupt<E>(root: &Dir, lease: StorageGuard) -> Result<(), TokenStoreError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
{
    let guard = lease;
    match root.metadata(GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(TokenStoreError::Write(error)),
    }
    let outcome = prepare_rename_attempts(&guard, |index| {
        let name = backup_name(index);
        rename_noreplace(root, GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE, &name)
    });
    guard.finish_mutation();
    outcome.map_err(|failure| match failure {
        RenameAttempts::Exhausted => TokenStoreError::BackupUnavailable,
        RenameAttempts::Aborted => TokenStoreError::OperationAborted,
        RenameAttempts::Io(io_error) => TokenStoreError::Write(io_error),
    })?;
    sync_directory(root)
}

/// Failure while attempting numbered backup renames.
#[derive(Debug)]
enum RenameAttempts {
    /// Every numbered backup name was already taken.
    Exhausted,
    /// A timeout aborted the worker between attempts.
    Aborted,
    /// A rename failed for a reason other than a name collision.
    Io(std::io::Error),
}

/// Attempts numbered backup renames until one succeeds, the namespace is
/// exhausted, or a timeout aborts the worker.
fn prepare_rename_attempts(
    guard: &StorageGuard,
    mut rename: impl FnMut(u32) -> std::io::Result<()>,
) -> Result<(), RenameAttempts> {
    for index in 0..MAX_BACKUPS {
        if rename_once(guard, &mut rename, index)? {
            return Ok(());
        }
    }
    Err(RenameAttempts::Exhausted)
}

/// Performs one numbered rename attempt, reporting whether it succeeded.
///
/// Returns `Ok(false)` for a name collision so the caller may try the next
/// index; an aborted guard or other I/O error ends the loop immediately.
fn rename_once(
    guard: &StorageGuard,
    rename: &mut impl FnMut(u32) -> std::io::Result<()>,
    index: u32,
) -> Result<bool, RenameAttempts> {
    let Some(renamed) = guard.run_mutation(|| rename(index)) else {
        return Err(RenameAttempts::Aborted);
    };
    match renamed {
        Ok(()) => Ok(true),
        Err(failure) if failure.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(failure) => Err(RenameAttempts::Io(failure)),
    }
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

#[cfg(test)]
mod tests {
    //! Tests for backup preservation retry behaviour.

    use std::sync::{Arc, atomic::AtomicBool};

    use cap_std::{ambient_authority, fs_utf8::Dir};

    use super::*;
    use crate::github_token_store::bounded_io::{StorageGuard, TimeoutAction};

    /// Opens a temporary directory with a lock descriptor and a guard.
    fn lock_fixture(tempdir: &tempfile::TempDir) -> (Dir, StorageGuard) {
        let root = camino::Utf8PathBuf::try_from(tempdir.path().to_path_buf())
            .expect("temporary path must be UTF-8");
        let cap_root = Dir::open_ambient_dir(&root, ambient_authority()).expect("open root");
        let _created = cap_root.write("lock", b"");
        let cap_lock = cap_root.open("lock").expect("open cap lock");
        let guard = StorageGuard::duplicate(&cap_lock, &Arc::new(AtomicBool::new(false)))
            .expect("duplicate guard");
        (cap_root, guard)
    }

    #[test]
    fn a_timeout_during_a_colliding_rename_retains_and_stops_retries() {
        let tempdir = tempfile::tempdir().expect("tempdir");
        let (_root, guard) = lock_fixture(&tempdir);
        let mut attempts = 0_u32;
        let outcome = prepare_rename_attempts(&guard, |_index| {
            attempts += 1;
            // The caller's deadline fires during the first colliding rename.
            assert_eq!(
                guard.abort_on_timeout(),
                TimeoutAction::Retain,
                "a worker inside a colliding rename must retain its lease on timeout"
            );
            Err(std::io::Error::new(ErrorKind::AlreadyExists, "collision"))
        });
        assert!(
            matches!(outcome, Err(RenameAttempts::Aborted)),
            "an aborted worker must stop retrying after a collision"
        );
        assert_eq!(
            attempts, 1,
            "no second rename attempt may follow the timeout"
        );
    }

    #[test]
    fn an_abort_after_a_colliding_rename_prevents_the_next_attempt() {
        let tempdir = tempfile::tempdir().expect("tempdir");
        let (root, guard) = lock_fixture(&tempdir);
        let mut attempts = 0_u32;
        let first = rename_once(
            &guard,
            &mut |index| {
                attempts += 1;
                assert_eq!(index, 0, "the first attempt must use the first backup name");
                Err(std::io::Error::new(ErrorKind::AlreadyExists, "collision"))
            },
            0,
        );
        assert!(
            matches!(first, Ok(false)),
            "the colliding rename must report a name collision, got {first:?}"
        );
        assert_eq!(
            guard.abort_on_timeout(),
            TimeoutAction::Release,
            "a timeout between rename attempts observes no mutation in flight"
        );
        let second = rename_once(
            &guard,
            &mut |_index| {
                attempts += 1;
                Ok(())
            },
            1,
        );
        assert!(
            matches!(second, Err(RenameAttempts::Aborted)),
            "the next attempt must observe the abort instead of renaming, got {second:?}"
        );
        assert_eq!(
            attempts, 1,
            "an abort after the first attempt must prevent the next rename"
        );
        assert!(
            root.metadata(GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE).is_err(),
            "no rename may run after the timeout between attempts"
        );
    }
}
