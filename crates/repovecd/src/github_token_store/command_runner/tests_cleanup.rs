//! Boundary tests for pipe closure and escaped descendants of commands.
//!
//! Each case keeps the descendant's process identifier under a pidfd guard so
//! a failed assertion still terminates the test process cleanly.

use std::{
    ffi::OsStr,
    io,
    os::fd::AsFd,
    thread,
    time::{Duration, Instant},
};

use camino::Utf8Path;

use super::run_shell;
use crate::github_token_store::{
    CommandInvocation,
    CommandOutput,
    CommandRunner,
    StdoutCapture,
    SystemdCredsError,
};

/// Sends `SIGKILL` through a pidfd when dropped, avoiding PID-reuse races.
struct ProcessGuard {
    /// Open pidfd for the escaped descendant, when it was still alive.
    pidfd: Option<rustix::fd::OwnedFd>,
}

impl ProcessGuard {
    /// Opens a pidfd for `pid`, or stores nothing when it already exited.
    fn for_pid(pid: i32) -> Self {
        let pidfd = rustix::process::Pid::from_raw(pid).and_then(|process| {
            rustix::process::pidfd_open(process, rustix::process::PidfdFlags::empty()).ok()
        });
        Self { pidfd }
    }
}

impl Drop for ProcessGuard {
    fn drop(&mut self) {
        if let Some(pidfd) = self.pidfd.as_ref() {
            let _ignored =
                rustix::process::pidfd_send_signal(pidfd.as_fd(), rustix::process::Signal::KILL);
        }
    }
}

/// Parses the descendant pid a script printed on an output stream.
fn parse_pid(output: &[u8]) -> Option<i32> { String::from_utf8_lossy(output).trim().parse().ok() }

/// Quotes one shell word by wrapping it in single quotes.
fn shell_quote(value: &str) -> String { format!("'{}'", value.replace('\'', "'\\''")) }

/// Reports whether the marker file exists below the temporary directory.
fn marker_exists(directory: &tempfile::TempDir, name: &str) -> bool {
    cap_std::fs::Dir::open_ambient_dir(directory.path(), cap_std::ambient_authority())
        .is_ok_and(|root| root.exists(name))
}

/// Polls for a marker file until `timeout` expires.
fn wait_for_marker(directory: &tempfile::TempDir, name: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if marker_exists(directory, name) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_timed_out_command_with_an_escaped_output_holder_closes_its_pipes() {
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let marker = shell_quote(&directory.path().join("late-marker").to_string_lossy());
    let script = format!(
        "setsid sh -c 'sleep 0.8; printf late; printf done > \"$1\"' sh {marker} &\necho \
         $!\nsleep 30"
    );
    let (elapsed, outcome) = run_shell(&script, b"", Duration::from_millis(300));

    let output = outcome.expect("the runner itself should not fail");
    let pid = parse_pid(&output.stdout).expect("the script must print its descendant pid");
    let _guard = ProcessGuard::for_pid(pid);

    assert!(
        output.timed_out,
        "the parent must be killed at its deadline"
    );
    assert_eq!(
        output.stdout_capture,
        StdoutCapture::Incomplete,
        "a timed-out tree whose escaped descendant holds stdout must not be complete"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "timeout with an escaped holder must return promptly, took {elapsed:?}"
    );
    thread::sleep(Duration::from_millis(1000));
    assert!(
        !marker_exists(&directory, "late-marker"),
        "closing the stdout reader must make the escaped write fail with SIGPIPE"
    );
}

#[test]
fn an_escaped_pipe_holder_does_not_leave_stdout_complete() {
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let marker = shell_quote(&directory.path().join("holder-marker").to_string_lossy());
    let script = format!(
        "setsid sh -c 'sleep 0.8; printf late; printf done > \"$1\"' sh {marker} &\necho $!\nexit \
         0"
    );
    let (elapsed, outcome) = run_shell(&script, b"", Duration::from_secs(10));

    let output = outcome.expect("the runner itself should not fail");
    let pid = parse_pid(&output.stdout).expect("the script must print its descendant pid");
    let _guard = ProcessGuard::for_pid(pid);

    assert_eq!(
        output.status_code,
        Some(0),
        "the direct child must exit successfully"
    );
    assert!(
        !output.timed_out,
        "a child that exits within its deadline must not report a timeout"
    );
    assert_eq!(
        output.stdout_capture,
        StdoutCapture::Incomplete,
        "an escaped descendant holding stdout open must not look complete"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "the grace wait must stay bounded, took {elapsed:?}"
    );
    thread::sleep(Duration::from_millis(1000));
    assert!(
        !marker_exists(&directory, "holder-marker"),
        "the reader must close its pipe so the escaped holder cannot write later"
    );
}

#[test]
fn a_descendant_holding_only_stdin_sees_eof_after_the_runner_returns() {
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let marker = shell_quote(&directory.path().join("stdin-marker").to_string_lossy());
    // Non-interactive shells redirect an asynchronous command's stdin from
    // /dev/null unless it is redirected explicitly, so duplicate the pipe onto
    // descriptor 3 and hand that to the escaped descendant.
    let script = format!(
        "exec 3<&0\nsetsid sh -c 'sleep 0.3; cat >/dev/null; printf done > \"$1\"' sh {marker} \
         >/dev/null 2>&1 0<&3 &\necho $!\nsleep 0.1\nexit 0"
    );
    let payload = vec![b'x'; 256 * 1024];
    let (elapsed, outcome) = run_shell(&script, &payload, Duration::from_secs(10));

    let output = outcome.expect("the runner itself should not fail");
    let pid = parse_pid(&output.stdout).expect("the script must print its descendant pid");
    let _guard = ProcessGuard::for_pid(pid);

    assert_eq!(
        output.status_code,
        Some(0),
        "the direct child must exit successfully"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "an ignored input pipe must not delay the runner, took {elapsed:?}"
    );
    assert!(
        wait_for_marker(&directory, "stdin-marker", Duration::from_secs(2)),
        "the descendant must see EOF once the runner drops its stdin writer"
    );
}

/// A command runner that returns one pre-recorded output.
struct FixedRunner {
    /// Output returned for every invocation.
    output: CommandOutput,
}

impl CommandRunner for FixedRunner {
    type Error = io::Error;

    fn run<I, S>(&self, _invocation: CommandInvocation<'_, I>) -> Result<CommandOutput, Self::Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        Ok(self.output.clone())
    }
}

#[test]
fn a_zero_exit_with_a_held_stdout_suffix_is_incomplete_and_fails_the_transform() {
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let marker = shell_quote(&directory.path().join("suffix-marker").to_string_lossy());
    let script = format!(
        "setsid sh -c 'sleep 0.8; printf suffix; printf done > \"$1\"' sh {marker} 2>/dev/null \
         &\nchild=$!\nprintf prefix\nprintf '%s\\n' \"$child\" >&2\nexit 0"
    );
    let (_, outcome) = run_shell(&script, b"", Duration::from_secs(10));

    let output = outcome.expect("the runner itself should not fail");
    let pid = parse_pid(&output.stderr).expect("the script must print its descendant pid");
    let _guard = ProcessGuard::for_pid(pid);

    assert_eq!(
        output.status_code,
        Some(0),
        "the direct child must report a zero exit status"
    );
    assert!(
        !output.timed_out,
        "a zero-exit child must not report a timeout"
    );
    assert_eq!(
        output.stdout_capture,
        StdoutCapture::Incomplete,
        "a prefix held open by a descendant must not be accepted as complete"
    );
    assert!(
        output.stdout.starts_with(b"prefix"),
        "the captured prefix should still be present for diagnostics"
    );
    thread::sleep(Duration::from_millis(1000));
    assert!(
        !marker_exists(&directory, "suffix-marker"),
        "the escaped suffix writer must be interrupted by the closed pipe"
    );

    let runner = FixedRunner {
        output: output.clone(),
    };
    let transform = super::super::super::credential_transform::SystemdCredsTransform {
        runner: &runner,
        command: Utf8Path::new("/bin/sh"),
        operation: "encrypt",
        name: None,
        input: b"secret",
        timeout: Duration::from_secs(1),
    };
    let result =
        super::super::super::credential_transform::run_systemd_creds_file_transform(&transform);

    assert!(
        matches!(
            &result,
            Err(SystemdCredsError::CaptureIncomplete { reaped: true, .. })
        ),
        "a partial prefix must become a typed incomplete-capture failure, got {result:?}"
    );
}
