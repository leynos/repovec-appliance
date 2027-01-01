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

/// Phase boundary the caller controls around the atomic write mutation.
pub(super) trait WritePhase {
    /// Runs the complete filesystem mutation when the caller has not aborted
    /// the worker. Returns `None` without touching files once aborted.
    fn run_mutation<T>(&mut self, mutation: impl FnOnce() -> T) -> Option<T>;
    /// Releases the writer lease after the mutation returns.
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

/// Writes, syncs, renames, and syncs the directory for one credential under
/// a single claimed `phase` mutation.
///
/// The whole filesystem sequence runs inside `phase.run_mutation`, so a
/// timeout either observes no mutation claim and refuses before creating any
/// temporary file, or retains the writer lease until the complete sequence
/// returns. Every create, write, flush, sync, rename, cleanup, and directory
/// sync therefore happens while the lease is held, and no mutation is in
/// flight after `phase.finish_mutation`. Returns `Ok(false)` when the phase
/// declines the mutation because the worker was aborted before touching
/// files.
pub(super) fn write_atomically_checked(
    root: &Dir,
    filename: &str,
    contents: &[u8],
    phase: &mut impl WritePhase,
) -> std::io::Result<bool> {
    let Some(prepared) = phase.run_mutation(|| write_and_sync(root, filename, contents)) else {
        return Ok(false);
    };
    phase.finish_mutation();
    prepared
}

/// Performs the complete temporary-write, rename, and directory-sync sequence.
///
/// Any failed temporary write or rename removes the unpublished temporary
/// file before this closure returns; the caller then releases the lease
/// descriptor. A failed directory sync leaves the completely renamed record in
/// place and returns the sync error after cleanup is no longer applicable.
fn write_and_sync(root: &Dir, filename: &str, contents: &[u8]) -> std::io::Result<bool> {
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
    if let Err(error) = root.rename(&temp_name, root, filename) {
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
