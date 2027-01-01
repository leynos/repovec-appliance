//! Boundary tests for pipe closure and escaped descendants of commands.
//!
//! Each case keeps the descendant's process identifier under a pidfd guard so
//! a failed assertion still terminates the test process cleanly. Gated
//! descendants wait until after the runner returns, then attempt one write or
//! read and record the outcome before the test asserts it.

use std::{
    ffi::OsStr,
    io::{self, Read},
    os::fd::AsFd,
    thread,
    time::{Duration, Instant},
};

use camino::Utf8Path;

use super::{MAX_STDOUT_BYTES, run_shell};
use crate::github_token_store::{
    CommandInvocation,
    CommandOutput,
    CommandRunner,
    StdoutCapture,
    SystemdCredsError,
};

/// Sends `SIGKILL` through a pidfd when dropped, avoiding PID-reuse races.
pub(super) struct ProcessGuard {
    /// Open pidfd for the escaped descendant, when it was still alive.
    pidfd: Option<rustix::fd::OwnedFd>,
}

impl ProcessGuard {
    /// Opens a pidfd for `pid`, or stores nothing when it already exited.
    pub(super) fn for_pid(pid: i32) -> Self {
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
pub(super) fn parse_pid(output: &[u8]) -> Option<i32> {
    String::from_utf8_lossy(output).trim().parse().ok()
}

/// Quotes one shell word by wrapping it in single quotes.
fn shell_quote(value: &str) -> String { format!("'{}'", value.replace('\'', "'\\''")) }

/// Builds a quoted path below the temporary directory.
fn path_word(directory: &tempfile::TempDir, name: &str) -> String {
    shell_quote(&directory.path().join(name).to_string_lossy())
}

/// Reports whether the marker file exists below the temporary directory.
fn marker_exists(directory: &tempfile::TempDir, name: &str) -> bool {
    cap_std::fs::Dir::open_ambient_dir(directory.path(), cap_std::ambient_authority())
        .is_ok_and(|root| root.exists(name))
}

/// Creates an empty marker file below the temporary directory.
fn create_marker(directory: &tempfile::TempDir, name: &str) -> bool {
    cap_std::fs::Dir::open_ambient_dir(directory.path(), cap_std::ambient_authority())
        .and_then(|root| root.write(name, b""))
        .is_ok()
}

/// Polls `condition` until it holds or `timeout` expires.
fn wait_until(mut condition: impl FnMut() -> bool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Polls for a marker file until `timeout` expires.
fn wait_for_marker(directory: &tempfile::TempDir, name: &str, timeout: Duration) -> bool {
    wait_until(|| marker_exists(directory, name), timeout)
}

/// Reads a marker file below the temporary directory as UTF-8 text.
fn read_marker(directory: &tempfile::TempDir, name: &str) -> Option<String> {
    let root =
        cap_std::fs::Dir::open_ambient_dir(directory.path(), cap_std::ambient_authority()).ok()?;
    let bytes = root.read(name).ok()?;
    String::from_utf8(bytes).ok()
}

/// Reports whether `pid` is still running rather than exited or zombie.
fn process_is_running(pid: i32) -> bool {
    let Some(process) = rustix::process::Pid::from_raw(pid) else {
        return false;
    };
    if rustix::process::test_kill_process(process).is_err() {
        return false;
    }
    let Ok(proc_root) = cap_std::fs::Dir::open_ambient_dir("/proc", cap_std::ambient_authority())
    else {
        return false;
    };
    let Ok(mut stat_file) = proc_root.open(format!("{pid}/stat")) else {
        return false;
    };
    let mut stat = String::new();
    if stat_file.read_to_string(&mut stat).is_err() {
        return false;
    }
    stat.rsplit(')')
        .next()
        .is_some_and(|rest| !rest.trim_start().starts_with('Z'))
}

/// Waits up to `timeout` for `pid` to stop running.
pub(super) fn wait_for_process_exit(pid: i32, timeout: Duration) -> bool {
    wait_until(|| !process_is_running(pid), timeout)
}

/// Builds an escaped subshell that waits for `gate`, attempts one stdout
/// write, and records `ok` or `failed` in `write-outcome` before exiting.
fn gated_writer(directory: &tempfile::TempDir) -> String {
    let gate = path_word(directory, "gate");
    let outcome = path_word(directory, "write-outcome");
    format!(
        "setsid sh -c 'while [ ! -e \"$1\" ]; do sleep 0.01; done; exec 4>&1; if (printf late \
         >&4) 2>/dev/null; then printf ok; else printf failed; fi > \"$2\"' sh {gate} {outcome}"
    )
}

/// Releases `gated_writer` and asserts its late stdout write failed.
fn assert_late_write_failed(directory: &tempfile::TempDir) {
    assert!(
        create_marker(directory, "gate"),
        "the gate marker must be released after the runner returns"
    );
    assert!(
        wait_until(
            || matches!(
                read_marker(directory, "write-outcome").as_deref(),
                Some("ok" | "failed")
            ),
            Duration::from_secs(2),
        ),
        "the descendant must report its attempted write"
    );
    assert_eq!(
        read_marker(directory, "write-outcome").as_deref(),
        Some("failed"),
        "a closed stdout reader must make the late write fail"
    );
}

#[test]
fn a_timed_out_command_with_an_escaped_output_holder_closes_its_pipes() {
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let script = format!("{} &\necho $!\nsleep 30", gated_writer(&directory));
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
    assert_late_write_failed(&directory);
    assert!(
        wait_for_process_exit(pid, Duration::from_secs(1)),
        "the escaped holder must exit after its failed write"
    );
}

#[test]
fn an_escaped_pipe_holder_does_not_leave_stdout_complete() {
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let script = format!("{} &\necho $!\nexit 0", gated_writer(&directory));
    let (elapsed, outcome) = run_shell(&script, b"", Duration::from_secs(10));

    let output = outcome.expect("the runner itself should not fail");
    let pid = parse_pid(&output.stdout).expect("the script must print its descendant pid");
    let _guard = ProcessGuard::for_pid(pid);

    assert_eq!(
        (output.status_code, output.timed_out),
        (Some(0), false),
        "a child that exits within its deadline must report a zero exit without timeout"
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
    assert_late_write_failed(&directory);
    assert!(
        wait_for_process_exit(pid, Duration::from_secs(1)),
        "the escaped holder must exit after its failed write"
    );
}

#[test]
fn a_descendant_holding_only_stdin_receives_partial_input_before_eof() {
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let gate = path_word(&directory, "gate");
    let received = path_word(&directory, "received");
    let done = path_word(&directory, "done");
    // Non-interactive shells redirect an asynchronous command's stdin from
    // /dev/null unless it is redirected explicitly, so duplicate the pipe onto
    // descriptor 3 and hand that to the escaped descendant. The descendant
    // consumes nothing until released after the runner returns.
    let script = format!(
        "exec 3<&0\nsetsid sh -c 'while [ ! -e \"$1\" ]; do sleep 0.01; done; cat <&3 > \"$2\"; \
         printf done > \"$3\"' sh {gate} {received} {done} >/dev/null 2>&1 0<&3 &\necho $!\nsleep \
         0.1\nexit 0"
    );
    // Four mebibytes exceeds Linux's one-mebibyte pipe capacity ceiling.
    let payload = vec![b'x'; 4 * 1024 * 1024];
    let (elapsed, outcome) = run_shell(&script, &payload, Duration::from_secs(10));

    let output = outcome.expect("the runner itself should not fail");
    let pid = parse_pid(&output.stdout).expect("the script must print its descendant pid");
    let _guard = ProcessGuard::for_pid(pid);

    assert_eq!(
        (output.status_code, output.timed_out),
        (Some(0), false),
        "the direct child must exit successfully within its deadline"
    );
    assert_eq!(
        output.stdout_capture,
        StdoutCapture::Complete,
        "only the direct child's output pipes were inherited"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "an ignored input pipe must not delay the runner, took {elapsed:?}"
    );
    assert!(
        create_marker(&directory, "gate"),
        "the descendant gate must be released after the runner returns"
    );
    assert!(
        wait_for_marker(&directory, "done", Duration::from_secs(2)),
        "the descendant must see EOF once the runner drops its stdin writer"
    );
    let received_bytes = read_marker(&directory, "received")
        .expect("the descendant must record the bytes it received");
    assert!(
        !received_bytes.is_empty() && received_bytes.len() < payload.len(),
        "the descendant must receive a partial payload before EOF, got {} of {} bytes",
        received_bytes.len(),
        payload.len()
    );
    assert!(
        wait_for_process_exit(pid, Duration::from_secs(1)),
        "the descendant must exit after observing EOF"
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
    let script = format!(
        "{} 2>/dev/null &\nchild=$!\nprintf prefix\nprintf '%s\\n' \"$child\" >&2\nexit 0",
        gated_writer(&directory)
    );
    let (_, outcome) = run_shell(&script, b"", Duration::from_secs(10));

    let output = outcome.expect("the runner itself should not fail");
    let pid = parse_pid(&output.stderr).expect("the script must print its descendant pid");
    let _guard = ProcessGuard::for_pid(pid);

    assert_eq!(
        (output.status_code, output.timed_out),
        (Some(0), false),
        "the direct child must report a zero exit status without timeout"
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
    assert_late_write_failed(&directory);
    assert!(
        wait_for_process_exit(pid, Duration::from_secs(1)),
        "the escaped suffix writer must exit after its failed write"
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
        deadline: Instant::now() + Duration::from_secs(1),
        cancelled: None,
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

#[test]
fn overflow_terminates_a_same_group_descendant_with_redirected_outputs() {
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let pid_file = path_word(&directory, "overflow-descendant.pid");
    let overflow = MAX_STDOUT_BYTES.saturating_add(1);
    let script = format!(
        "sleep 30 >/dev/null 2>&1 &\necho $! > {pid_file}\nexec head -c {overflow} /dev/zero \
         2>/dev/null"
    );
    let (elapsed, outcome) = run_shell(&script, b"", Duration::from_secs(10));

    let output = outcome.expect("the runner itself should not fail");
    assert_eq!(
        output.stdout_capture,
        StdoutCapture::Overflow,
        "the direct child must exceed the standard-output cap"
    );
    assert!(
        output.reaped,
        "the overflowing child must be reaped within the allowance"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "overflow cleanup must stay bounded, took {elapsed:?}"
    );
    let pid = read_marker(&directory, "overflow-descendant.pid")
        .and_then(|text| text.trim().parse::<i32>().ok())
        .expect("the script must record its descendant pid");
    let _guard = ProcessGuard::for_pid(pid);
    assert!(
        wait_for_process_exit(pid, Duration::from_secs(1)),
        "overflow must terminate a same-group descendant even when it redirects both outputs"
    );
}
