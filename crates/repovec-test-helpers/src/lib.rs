//! Shared test utilities for repovec workspace crates.
//!
//! This crate provides a log-capture harness and assertion helpers for
//! testing daemon startup validation paths that use
//! [`repovec_core::appliance::systemd_units::run_startup_validation`].
//! It is consumed as a `[dev-dependencies]` entry in `repovec-core`,
//! `repovecd`, and `repovec-mcpd`.
//!
//! ## Log capture
//!
//! [`capture_logs`] installs a temporary `tracing` subscriber that records
//! all formatted log output into an in-memory buffer, runs the supplied
//! closure with that subscriber active, and returns the closure's result
//! alongside the captured text. The unit-test suite for the startup
//! adapter inside `repovec-core` shares this helper, as do the
//! `assert_startup_*` wrappers in this crate.
//!
//! ## Assertion helpers
//!
//! The `assert_startup_*` functions are thin wrappers intended to be called
//! directly from test bodies in daemon crates. Each helper encapsulates one
//! observable startup behaviour (success, success logging, real-validator
//! invocation, exit-code mapping, structured failure diagnostics) and
//! returns `Result<(), String>` so the test body can use the `?` operator.
//!
//! Low-level helpers [`ensure`] and [`ensure_log_line_contains`] are also
//! exposed so that other crates' tests can compose their own log-driven
//! assertions on top of [`capture_logs`].

use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
};

use repovec_core::appliance::systemd_units::{
    SystemdUnitError,
    run_startup_validation,
    validate_and_trace_checked_in_units,
};
use tracing_subscriber::fmt::MakeWriter;

pub mod github_token_workflow;
mod interest;
pub mod recording_http;
pub mod repository_listing;
pub mod repository_listing_wire;

pub use interest::anchor_interest_cache;

/// Captures all `tracing` output emitted while `action` runs.
///
/// Installs a temporary, plain-text `tracing` subscriber that writes every
/// event into an in-memory buffer, executes `action`, and returns the
/// closure's result paired with the formatted log output. The subscriber is
/// scoped to this call only, so it does not interfere with any process-wide
/// subscriber installed elsewhere.
///
/// # Errors
///
/// Returns an error string if the captured log buffer cannot be read as
/// UTF-8, or if the buffer's mutex is poisoned.
pub fn capture_logs<T, F>(action: F) -> Result<(T, String), String>
where
    F: FnOnce() -> T,
{
    anchor_interest_cache();
    let logs = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .with_max_level(tracing::Level::TRACE)
        .with_writer(logs.clone())
        .finish();
    let result = tracing::subscriber::with_default(subscriber, action);
    Ok((result, logs.content()?))
}

/// Returns `Ok(())` when `condition` holds, otherwise an error with `message`.
///
/// Designed for test bodies that return `Result<(), String>` and use the `?`
/// operator to bubble assertion failures up to the test runner.
///
/// # Errors
///
/// Returns `Err(message.to_owned())` when `condition` is `false`.
pub fn ensure(condition: bool, message: &str) -> Result<(), String> {
    if condition {
        Ok(())
    } else {
        Err(message.to_owned())
    }
}

/// Asserts that some log line contains both the given `level` token and
/// `needle` substring.
///
/// On failure the returned error includes `message` and the full captured
/// log buffer to make diagnosing missing or misformatted events easier.
///
/// # Errors
///
/// Returns an error string when no line in `logs` contains both `level` and
/// `needle` as substrings.
pub fn ensure_log_line_contains(
    logs: &str,
    level: &str,
    needle: &str,
    message: &str,
) -> Result<(), String> {
    let found = logs
        .lines()
        .any(|line| line.contains(level) && line.contains(needle));
    ensure(found, &format!("{message}: {logs}"))
}

/// Runs startup validation with a temporary subscriber and returns its logs.
///
/// For example, a passing validator yields `Ok((Ok(()), captured_text))`; log
/// decoding or buffer-lock failures are returned as the outer `Err`.
fn startup_with_captured_logs<F>(validator: F) -> Result<(Result<(), i32>, String), String>
where
    F: FnOnce() -> Result<(), SystemdUnitError>,
{
    capture_logs(|| run_startup_validation(validator))
}

/// Verifies that startup validation succeeds for an injected passing validator.
///
/// # Errors
///
/// Returns an error when startup validation unexpectedly fails.
pub fn assert_startup_succeeds_when_validation_passes() -> Result<(), String> {
    let result = run_startup_validation(|| Ok(()));
    ensure(
        result.is_ok(),
        "startup should return Ok when validation passes",
    )
}

/// Verifies that successful startup validation emits an operator-visible log.
///
/// # Errors
///
/// Returns an error when startup validation fails or the expected log entry is
/// missing.
pub fn assert_startup_logs_successful_validation() -> Result<(), String> {
    let (result, logs) = startup_with_captured_logs(|| Ok(()))?;

    ensure(
        result.is_ok(),
        "startup should return Ok when validation passes",
    )?;
    ensure_log_line_contains(
        &logs,
        "DEBUG",
        "systemd unit contract validated at daemon startup",
        "startup should log validation success",
    )
}

/// Verifies daemon startup log output for a successful validation matches the
/// committed snapshot.
///
/// # Errors
///
/// Returns an error when startup validation fails or the captured log output
/// differs from the snapshot.
#[cfg(feature = "snapshots")]
pub fn assert_startup_success_log_snapshot() -> Result<(), String> {
    let (result, logs) = startup_with_captured_logs(validate_and_trace_checked_in_units)?;
    ensure(
        result.is_ok(),
        "startup should return Ok when validation passes",
    )?;
    insta::assert_snapshot!("startup_success_log", logs);
    Ok(())
}

/// Verifies daemon startup log output for a validation failure matches the
/// committed snapshot.
///
/// # Errors
///
/// Returns an error when startup validation does not fail as expected or the
/// captured log output differs from the snapshot.
#[cfg(feature = "snapshots")]
pub fn assert_startup_failure_log_snapshot(unit: &'static str) -> Result<(), String> {
    let (result, logs) = startup_with_captured_logs(|| missing_section_error(unit))?;
    ensure(
        result == Err(1),
        "startup should return Err(1) on validation failure",
    )?;
    insta::assert_snapshot!(
        format!("startup_failure_log_{}", unit.replace('.', "_")),
        logs
    );
    Ok(())
}

/// Verifies daemon startup invokes the real checked-in unit validator.
///
/// # Errors
///
/// Returns an error when the real validator fails or its trace/debug logs are
/// missing.
pub fn assert_startup_runs_real_checked_in_validation() -> Result<(), String> {
    let (result, logs) = startup_with_captured_logs(validate_and_trace_checked_in_units)?;

    ensure(
        result.is_ok(),
        "checked-in units should pass daemon startup validation",
    )?;
    ensure_log_line_contains(
        &logs,
        "TRACE",
        "systemd unit contract validated",
        "real validator should log successful validation",
    )?;
    ensure_log_line_contains(
        &logs,
        "DEBUG",
        "systemd unit contract validated at daemon startup",
        "startup should log successful validation at the daemon boundary",
    )
}

/// Verifies a daemon startup entrypoint is wired to the real checked-in validator.
///
/// # Errors
///
/// Returns an error when the startup entrypoint fails or omits the expected
/// real-validator trace and daemon-boundary debug events.
pub fn assert_startup_entrypoint_runs_real_checked_in_validation<F>(
    startup: F,
) -> Result<(), String>
where
    F: FnOnce() -> Result<(), i32>,
{
    let (result, logs) = capture_logs(startup)?;

    ensure(
        result.is_ok(),
        "checked-in units should pass daemon startup validation",
    )?;
    ensure_log_line_contains(
        &logs,
        "TRACE",
        "systemd unit contract validated",
        "daemon startup entrypoint should call the real checked-in validator",
    )?;
    ensure_log_line_contains(
        &logs,
        "DEBUG",
        "systemd unit contract validated at daemon startup",
        "daemon startup entrypoint should use the shared startup adapter",
    )
}

/// Verifies startup validation maps validation failures to exit code 1.
///
/// # Errors
///
/// Returns an error when startup validation does not return `Err(1)`.
pub fn assert_startup_returns_exit_code_1_when_validation_fails(
    unit: &'static str,
) -> Result<(), String> {
    let result = run_startup_validation(|| missing_section_error(unit));
    ensure(
        result == Err(1),
        "startup should return Err(1) on validation failure",
    )
}

/// Verifies startup validation emits structured failure diagnostics.
///
/// # Errors
///
/// Returns an error when startup validation does not fail as expected or the
/// expected structured log fields are missing.
pub fn assert_startup_logs_structured_validation_failure(unit: &'static str) -> Result<(), String> {
    let (result, logs) = startup_with_captured_logs(|| missing_section_error(unit))?;

    ensure(
        result == Err(1),
        "startup should return Err(1) on validation failure",
    )?;
    let unit_needle = format!("unit={unit}");
    ensure_log_line_contains(
        &logs,
        "ERROR",
        &unit_needle,
        "startup should log the failing unit as a structured field on the ERROR line",
    )?;
    let error_needle = format!("error={unit} is missing [Service]");
    ensure_log_line_contains(
        &logs,
        "ERROR",
        &error_needle,
        "startup should log the validation error as a structured field on the ERROR line",
    )?;
    ensure_log_line_contains(
        &logs,
        "ERROR",
        "systemd unit contract violation",
        "startup should log the fatal startup diagnostic",
    )
}

/// Shared handle for the formatted events produced by a temporary subscriber.
#[derive(Clone, Default)]
struct CapturedLogs {
    /// Shared bytes written by each subscriber writer instance.
    buffer: Arc<Mutex<Vec<u8>>>,
}

impl CapturedLogs {
    /// Decodes the captured bytes after the subscriber finishes writing.
    ///
    /// For example, buffered UTF-8 log lines become a `String`; invalid UTF-8
    /// or a poisoned lock returns an explanatory `Err`.
    fn content(&self) -> Result<String, String> {
        let buffer = self
            .buffer
            .lock()
            .map_err(|_| "captured log buffer should not be poisoned".to_owned())?;
        std::str::from_utf8(&buffer)
            .map(ToOwned::to_owned)
            .map_err(|error| error.to_string())
    }
}

/// Appends formatted tracing events to the shared in-memory capture buffer.
struct CapturedLogWriter {
    /// Buffer shared with the subscriber's `CapturedLogs` handle.
    buffer: Arc<Mutex<Vec<u8>>>,
}

impl Write for CapturedLogWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut buffer = self
            .buffer
            .lock()
            .map_err(|_| io::Error::other("captured log buffer poisoned"))?;
        buffer.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

impl<'writer> MakeWriter<'writer> for CapturedLogs {
    type Writer = CapturedLogWriter;

    fn make_writer(&'writer self) -> Self::Writer {
        CapturedLogWriter {
            buffer: Arc::clone(&self.buffer),
        }
    }
}

/// Builds the validation error used to exercise a missing service section.
///
/// For example, `"repovec.service"` returns `Err(MissingSection { section:
/// "Service", .. })` for startup logging and exit-code assertions.
const fn missing_section_error(unit: &'static str) -> Result<(), SystemdUnitError> {
    Err(SystemdUnitError::MissingSection {
        unit,
        section: "Service",
    })
}
