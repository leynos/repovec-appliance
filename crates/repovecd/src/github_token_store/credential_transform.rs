//! Execute systemd credential transforms and interpret command failures.
//!
//! Arguments keep credentials on standard input and stdout; failures are typed.

use std::time::Instant;

use camino::Utf8Path;

use super::{CommandInvocation, CommandRunner, LossyStderr, StdoutCapture, SystemdCredsError};

/// Borrows all inputs needed for one systemd credential transformation.
pub(super) struct SystemdCredsTransform<'a, R>
where
    R: CommandRunner,
{
    /// Runner used to execute the command and capture its output.
    pub(super) runner: &'a R,
    /// Path of the systemd credential transformation executable.
    pub(super) command: &'a Utf8Path,
    /// Transformation verb, such as `encrypt` or `decrypt`.
    pub(super) operation: &'static str,
    /// Optional credential identity passed through the command name argument.
    pub(super) name: Option<&'a str>,
    /// Credential bytes supplied through standard input rather than command arguments.
    pub(super) input: &'a [u8],
    /// Absolute deadline covering spawn, input, output, and exit.
    pub(super) deadline: Instant,
    /// Optional cancellation predicate consulted again immediately before the
    /// command runner is invoked. A pre-run check that observes cancellation
    /// or a reached deadline returns [`SystemdCredsError::Timeout`] with
    /// `reaped = false` because no child was spawned. A spawn already in
    /// progress cannot be preempted; the runner terminates its child when
    /// spawn returns.
    pub(super) cancelled: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
}

/// Reports a timeout without spawning a child when `cancelled` reports an
/// abort or `deadline` has passed.
fn ensure_live<E>(
    operation: &'static str,
    deadline: Instant,
    cancelled: Option<&(dyn Fn() -> bool + Send + Sync)>,
) -> Result<(), SystemdCredsError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
{
    let aborted = cancelled.is_some_and(|check| check());
    if aborted || Instant::now() >= deadline {
        return Err(SystemdCredsError::Timeout {
            operation,
            reaped: false,
        });
    }
    Ok(())
}

/// Runs a credential transformation before `transform.deadline` and returns
/// stdout only on a zero exit status.
///
/// The deadline and cancellation predicate are checked again immediately
/// before the runner is invoked, and the runner receives the same absolute
/// deadline and predicate so it can recheck both before spawning, terminate a
/// child whose spawn returns at or after the deadline, and interrupt the wait
/// when the deadline is reached. A child whose spawn returns late is
/// terminated; reaping it then follows the runner's bounded allowance, which
/// reports `reaped = false` and detaches the wait if the child cannot be
/// reaped in time. The blocking `spawn` call itself cannot be preempted in
/// safe Rust, so a spawn that blocks past the deadline is observed when it
/// returns and its child is then terminated. For example, `encrypt` passes
/// bytes through stdin; a failed process returns its error.
pub(super) fn run_systemd_creds_file_transform<R>(
    transform: &SystemdCredsTransform<'_, R>,
) -> Result<Vec<u8>, SystemdCredsError<R::Error>>
where
    R: CommandRunner,
{
    ensure_live::<R::Error>(transform.operation, transform.deadline, transform.cancelled)?;
    let cancelled = transform.cancelled;
    let deadline = transform.deadline;
    let mut args = vec![transform.operation.to_owned()];
    if let Some(credential_name) = transform.name {
        args.push(format!("--name={credential_name}"));
    }
    args.push("-".to_owned());
    args.push("-".to_owned());

    let output = transform
        .runner
        .run(CommandInvocation {
            command: transform.command,
            args,
            stdin: transform.input,
            deadline,
            cancelled,
        })
        .map_err(SystemdCredsError::Run)?;
    if output.timed_out {
        return Err(SystemdCredsError::Timeout {
            operation: transform.operation,
            reaped: output.reaped,
        });
    }
    match output.stdout_capture {
        StdoutCapture::Complete => {}
        StdoutCapture::Overflow => {
            return Err(SystemdCredsError::OutputTooLarge {
                operation: transform.operation,
                reaped: output.reaped,
            });
        }
        StdoutCapture::Incomplete => {
            return Err(SystemdCredsError::CaptureIncomplete {
                operation: transform.operation,
                reaped: output.reaped,
            });
        }
    }
    if output.status_code != Some(0) {
        return Err(SystemdCredsError::CommandFailed {
            operation: transform.operation,
            status: output.status_code,
            stderr: LossyStderr(String::from_utf8_lossy(&output.stderr).into_owned()),
        });
    }

    Ok(output.stdout)
}
