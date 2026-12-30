//! Atomic filesystem writes for encrypted credential material.

use std::{
    io::{ErrorKind, Write},
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(unix)]
use cap_std::fs_utf8::OpenOptionsExt;
use cap_std::fs_utf8::{Dir, OpenOptions};

/// Bounds retries when temporary credential filenames collide.
const CREATE_RETRIES: u8 = 8;

/// Allocates process-local suffixes without requiring cross-thread ordering.
static NEXT_TEMP_FILE_ID: AtomicU64 = AtomicU64::new(0);

/// Phase boundary the caller controls around the atomic rename.
pub(super) trait WritePhase {
    /// Runs the atomic rename when the caller has not aborted the worker.
    /// Returns `None` without renaming once the worker is aborted.
    fn run_mutation<T>(&mut self, mutation: impl FnOnce() -> T) -> Option<T>;
    /// Releases the writer lease after the rename returns.
    fn finish_mutation(&mut self);
}

/// A phase that always permits the write and has no caller state to update.
#[cfg(test)]
struct AlwaysCommit;

#[cfg(test)]
impl WritePhase for AlwaysCommit {
    fn run_mutation<T>(&mut self, mutation: impl FnOnce() -> T) -> Option<T> { Some(mutation()) }

    fn finish_mutation(&mut self) {}
}

/// Replaces a credential only after its encrypted bytes are flushed and synced.
/// For example, writing ciphertext to an existing name atomically replaces that file.
#[cfg(test)]
pub(super) fn write_atomically(root: &Dir, filename: &str, contents: &[u8]) -> std::io::Result<()> {
    write_atomically_checked(root, filename, contents, &mut AlwaysCommit).map(|_committed| ())
}

/// Writes and syncs a temporary credential before asking `phase` to run the
/// atomic rename into place.
///
/// Returns `Ok(false)` without touching the credential when `phase` refuses
/// the mutation because the worker was aborted. For example, a storage worker
/// aborted at its deadline prepares its temporary file while the lock can
/// still be released, and only asks the phase to run the rename once it is
/// ready. `finish_mutation` is called as soon as the rename syscall returns,
/// before the directory sync, so the writer lease is not held across an
/// uninterruptible sync. The temporary file is removed when the rename is
/// refused or fails.
pub(super) fn write_atomically_checked(
    root: &Dir,
    filename: &str,
    contents: &[u8],
    phase: &mut impl WritePhase,
) -> std::io::Result<bool> {
    let (temp_name, mut temp_file) = create_temp_file(root, filename)?;
    let prepared = temp_file
        .write_all(contents)
        .and_then(|()| temp_file.flush())
        .and_then(|()| temp_file.sync_all());
    drop(temp_file);
    if let Err(error) = prepared {
        remove_temp(root, &temp_name);
        return Err(error);
    }
    let Some(renamed) = phase.run_mutation(|| root.rename(&temp_name, root, filename)) else {
        remove_temp(root, &temp_name);
        return Ok(false);
    };
    phase.finish_mutation();
    if let Err(error) = renamed {
        remove_temp(root, &temp_name);
        return Err(error);
    }
    root.open(".")?.sync_all()?;
    Ok(true)
}

/// Removes an unpublished temporary file, ignoring cleanup errors so the
/// original write failure is preserved.
fn remove_temp(root: &Dir, temp_name: &str) { let _ignored = root.remove_file(temp_name); }

/// Creates a new temporary credential file within the supplied directory.
/// For example, a name collision retries; Unix files receive mode `0o600`.
fn create_temp_file(
    root: &Dir,
    filename: &str,
) -> std::io::Result<(String, cap_std::fs_utf8::File)> {
    for _ in 0..CREATE_RETRIES {
        let temp_name = next_temp_name(filename);
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        options.mode(0o600);
        match root.open_with(&temp_name, &options) {
            Ok(file) => return Ok((temp_name, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "could not create a unique atomic-write temporary file",
    ))
}

/// Combines the credential name, process ID and counter into a temporary name.
/// For example, `token.cred` becomes `.token.cred.<pid>.<counter>.tmp`.
fn next_temp_name(filename: &str) -> String {
    let id = NEXT_TEMP_FILE_ID.fetch_add(1, Ordering::Relaxed);
    format!(".{filename}.{}.{id}.tmp", std::process::id())
}
