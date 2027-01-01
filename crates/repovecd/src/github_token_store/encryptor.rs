//! `systemd-creds` command-backed credential encryption and decryption.
//!
//! The encryptor caps every command by the 30-second command timeout and by
//! the caller's absolute deadline. It checks the deadline and the storage
//! worker's abort state immediately before spawning a child, so a worker
//! already past its deadline at that check returns a timeout without starting
//! a credential command. The check is not atomic with the blocking `spawn`
//! call: a child whose spawn returns after the deadline is terminated when
//! spawn returns. The encryptor passes the absolute deadline and cancellation
//! predicate to the command runner rather than restarting the timeout.

use std::time::Instant;

use camino::Utf8PathBuf;

use super::{
    COMMAND_TIMEOUT,
    CommandRunner,
    CredentialEncryptor,
    SystemdCredsError,
    TOKEN_CREDENTIAL_NAME,
    credential_transform::{SystemdCredsTransform, run_systemd_creds_file_transform},
};

/// Runs `systemd-creds` for credential encryption and decryption.
#[derive(Clone, Debug)]
pub struct SystemdCredsEncryptor<R> {
    /// Process boundary used to invoke the credential transformation command.
    runner: R,
    /// Executable path used for both encryption and decryption.
    command: Utf8PathBuf,
}

impl<R> SystemdCredsEncryptor<R>
where
    R: CommandRunner,
{
    /// Creates an encryptor using the supplied command runner.
    #[must_use]
    pub fn new(runner: R) -> Self {
        Self {
            runner,
            command: Utf8PathBuf::from("systemd-creds"),
        }
    }

    /// Creates an encryptor with an explicit `systemd-creds` path.
    #[must_use]
    pub const fn with_command(runner: R, command: Utf8PathBuf) -> Self { Self { runner, command } }
}

impl<R> SystemdCredsEncryptor<R>
where
    R: CommandRunner,
{
    /// Runs one `systemd-creds` transformation over the credential payload
    /// before `deadline`, never exceeding the fixed command limit.
    ///
    /// The runner receives the absolute deadline capped at the fixed command
    /// limit, and a cancellation predicate that reports the active storage
    /// worker's abort state and the deadline. The deadline and predicate are
    /// checked immediately before the runner is invoked; the runner terminates
    /// a child whose spawn returns after the deadline.
    fn transform(
        &self,
        operation: &'static str,
        input: &[u8],
        deadline: Instant,
    ) -> Result<Vec<u8>, SystemdCredsError<R::Error>> {
        let capped_deadline = Instant::now()
            .checked_add(COMMAND_TIMEOUT)
            .unwrap_or(deadline)
            .min(deadline);
        let check = super::active_abort_cancelled;
        run_systemd_creds_file_transform(&SystemdCredsTransform {
            runner: &self.runner,
            command: &self.command,
            operation,
            name: Some(TOKEN_CREDENTIAL_NAME),
            input,
            deadline: capped_deadline,
            cancelled: Some(&check),
        })
    }
}

impl<R> CredentialEncryptor for SystemdCredsEncryptor<R>
where
    R: CommandRunner + Send + Sync + 'static,
{
    type Error = SystemdCredsError<R::Error>;

    fn encrypt(&self, plaintext: &[u8], deadline: Instant) -> Result<Vec<u8>, Self::Error> {
        self.transform("encrypt", plaintext, deadline)
    }

    fn decrypt(&self, ciphertext: &[u8], deadline: Instant) -> Result<Vec<u8>, Self::Error> {
        self.transform("decrypt", ciphertext, deadline)
    }
}
