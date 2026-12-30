//! Process-level local-server workflow for the GitHub token lifecycle.
//!
//! Each workflow step spawns the `repovecd-token-lifecycle-probe` binary in a
//! fresh operating-system process against one scripted loopback server and a
//! shared encrypted store. The binary contains no lifecycle logic of its own:
//! it opens the real store and lease, builds the real OAuth and identity HTTP
//! adapters, and calls the real lifecycle operation. The test therefore covers
//! interactive login, access expiry with refresh, restart with live identity
//! validation, rejected-refresh retirement, interactive reauthentication, and
//! final validation across process boundaries.

use std::{
    error::Error,
    io::Write,
    process::{Command, Stdio},
};

use camino::Utf8Path;
use cap_std::{ambient_authority, fs_utf8::Dir};
use repovec_core::GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE;
use repovec_test_helpers::{
    github_token_workflow::{
        CLIENT_ID,
        require,
        require_ciphertext_has_no_plaintext,
        require_requests,
        scripted_responses,
    },
    recording_http::RecordingServer,
};
use serde_json::Value;

/// Initial wall-clock observation shared by every probe process.
const START_SECONDS: i64 = 1_700_000_000;
/// Seconds after login before the login access token expires.
const LOGIN_TO_REFRESH: i64 = 120;
/// Seconds between refresh and the restart validation.
const REFRESH_TO_RESTART: i64 = 10;
/// Seconds after restart before the refreshed access token expires.
const RESTART_TO_REJECTION: i64 = 3_670;
/// Seconds between reauthentication and the final validation.
const REAUTH_TO_VALIDATION: i64 = 10;
/// Path of the probe binary built for this package.
const PROBE: &str = env!("CARGO_BIN_EXE_repovecd-token-lifecycle-probe");

/// One probe step's input parameters.
struct Step<'a> {
    /// Wall-clock observation in Unix seconds.
    now: i64,
    /// Whether the invocation may present the device-login prompt.
    is_interactive: bool,
    /// Access-token sentinel the step expects to release, if any.
    expected_secret: Option<&'a str>,
}

/// Parsed secret-free report from one probe process.
struct Report {
    /// Outcome kind: `released` or `error`.
    outcome: String,
    /// Stable failure category for an error outcome.
    category: Option<String>,
    /// Released credential generation, if any.
    generation: Option<String>,
    /// Number of device-login prompts presented.
    prompts: u32,
    /// Whether the released token matched the expected sentinel.
    secret_matched: Option<bool>,
    /// Stored credential status after the invocation.
    status: String,
}

impl Report {
    /// Parses the probe's standard-output JSON report.
    fn parse(bytes: &[u8]) -> Result<Self, Box<dyn Error>> {
        let value: Value = serde_json::from_slice(bytes)?;
        Ok(Self {
            outcome: string_field(&value, "outcome")?,
            category: optional_string_field(&value, "category")?,
            generation: optional_string_field(&value, "generation")?,
            prompts: value
                .get("prompts")
                .and_then(Value::as_u64)
                .and_then(|count| u32::try_from(count).ok())
                .ok_or("probe report missing prompts count")?,
            secret_matched: value.get("secret_matched").and_then(Value::as_bool),
            status: string_field(&value, "status")?,
        })
    }
}

/// Reads a required string field from a probe report.
fn string_field(value: &Value, name: &str) -> Result<String, Box<dyn Error>> {
    optional_string_field(value, name)?.ok_or_else(|| format!("probe report missing {name}").into())
}

/// Reads an optional string field from a probe report.
fn optional_string_field(value: &Value, name: &str) -> Result<Option<String>, Box<dyn Error>> {
    match value.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("probe report field {name} is not a string").into()),
    }
}

/// Runs one probe process against the store and loopback origin.
fn run_probe(root: &Utf8Path, origin: &str, step: &Step<'_>) -> Result<Report, Box<dyn Error>> {
    let mut command = Command::new(PROBE);
    command
        .arg("--root")
        .arg(root.as_str())
        .arg("--origin")
        .arg(origin)
        .arg("--now")
        .arg(step.now.to_string())
        .arg("--client-id")
        .arg(CLIENT_ID)
        .arg("--scope")
        .arg("repo")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if step.is_interactive {
        command.arg("--interactive");
    }
    if let Some(secret) = step.expected_secret {
        command.arg("--expect-secret").arg(secret);
    }
    let mut child = command.spawn()?;
    let stdin = child.stdin.take();
    drop(stdin);
    let mut output = child.wait_with_output()?;
    if !output.status.success() {
        writeln!(
            std::io::stderr().lock(),
            "probe stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )?;
        return Err(format!("probe exited with {}", output.status).into());
    }
    let trailing = output.stdout.last().copied();
    if trailing == Some(b'\n') {
        output.stdout.pop();
    }
    Report::parse(&output.stdout)
}

/// Requires a released report with the expected status, generation, and token.
fn require_released(
    report: &Report,
    status: &str,
    label: &str,
    expected_generation: Option<&str>,
) -> Result<String, Box<dyn Error>> {
    require(
        report.outcome == "released",
        &format!("{label}: expected a release"),
    )?;
    require(
        report.status == status,
        &format!("{label}: expected status {status}, got {}", report.status),
    )?;
    require(
        report.secret_matched == Some(true),
        &format!("{label}: released token did not match the expected sentinel"),
    )?;
    let generation = report
        .generation
        .as_deref()
        .ok_or_else(|| format!("{label}: release did not report a generation"))?;
    if let Some(expected) = expected_generation {
        require(
            generation == expected,
            &format!("{label}: expected generation {expected}, got {generation}"),
        )?;
    }
    Ok(generation.to_owned())
}

/// Reads the stored credential ciphertext from the shared root.
fn read_ciphertext(root: &Utf8Path) -> Result<Vec<u8>, Box<dyn Error>> {
    let directory = Dir::open_ambient_dir(root, ambient_authority())?;
    Ok(directory.read(GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE)?)
}

/// Requires the stored ciphertext to remain opaque for the given secrets.
fn require_opaque(root: &Utf8Path, secrets: &[&str], label: &str) -> Result<(), Box<dyn Error>> {
    let ciphertext = read_ciphertext(root)?;
    require_ciphertext_has_no_plaintext(&ciphertext, secrets)
        .map_err(|error| format!("{label}: {error}").into())
}

/// Runs the login step and checks its generation and ciphertext opacity.
fn run_login(root: &Utf8Path, origin: &str) -> Result<String, Box<dyn Error>> {
    let login = run_probe(
        root,
        origin,
        &Step {
            now: START_SECONDS,
            is_interactive: true,
            expected_secret: Some("gho_login_access"),
        },
    )?;
    let generation = require_released(&login, "ready", "login", None)?;
    require(login.prompts == 1, "login must present exactly one prompt")?;
    require_opaque(root, &["gho_login_access", "ghr_login_refresh"], "login")?;
    Ok(generation)
}

/// Runs the refresh step and checks that it commits a new generation.
fn run_refresh(
    root: &Utf8Path,
    origin: &str,
    login_generation: &str,
) -> Result<String, Box<dyn Error>> {
    let refresh = run_probe(
        root,
        origin,
        &Step {
            now: START_SECONDS + LOGIN_TO_REFRESH,
            is_interactive: false,
            expected_secret: Some("gho_refresh_access"),
        },
    )?;
    let generation = require_released(&refresh, "ready", "refresh", None)?;
    require(
        generation != login_generation,
        "refresh must commit a new generation",
    )?;
    require(refresh.prompts == 0, "refresh must not prompt")?;
    require_opaque(
        root,
        &["gho_refresh_access", "ghr_refresh_refresh"],
        "refresh",
    )?;
    Ok(generation)
}

/// Runs the restart validation step using the refreshed credential.
fn run_restart(
    root: &Utf8Path,
    origin: &str,
    refresh_generation: &str,
) -> Result<(), Box<dyn Error>> {
    let restart = run_probe(
        root,
        origin,
        &Step {
            now: START_SECONDS + LOGIN_TO_REFRESH + REFRESH_TO_RESTART,
            is_interactive: false,
            expected_secret: Some("gho_refresh_access"),
        },
    )?;
    require_released(&restart, "ready", "restart", Some(refresh_generation))?;
    require(restart.prompts == 0, "restart validation must not prompt")?;
    Ok(())
}

/// Runs the rejected refresh step and checks it retires the record.
fn run_rejected_refresh(root: &Utf8Path, origin: &str) -> Result<(), Box<dyn Error>> {
    let rejected = run_probe(
        root,
        origin,
        &Step {
            now: START_SECONDS + LOGIN_TO_REFRESH + REFRESH_TO_RESTART + RESTART_TO_REJECTION,
            is_interactive: false,
            expected_secret: None,
        },
    )?;
    require(
        rejected.outcome == "error",
        "a rejected refresh must not release a token",
    )?;
    require(
        rejected.category.as_deref() == Some("reauthentication_required"),
        "a rejected refresh must report reauthentication_required",
    )?;
    require(
        rejected.status == "needs_device_flow",
        "a rejected refresh must retire the stored record",
    )?;
    Ok(())
}

/// Runs interactive reauthentication and checks its new generation.
fn run_reauthentication(
    root: &Utf8Path,
    origin: &str,
    refresh_generation: &str,
) -> Result<String, Box<dyn Error>> {
    let reauthenticated = run_probe(
        root,
        origin,
        &Step {
            now: START_SECONDS + LOGIN_TO_REFRESH + REFRESH_TO_RESTART + RESTART_TO_REJECTION,
            is_interactive: true,
            expected_secret: Some("gho_reauth_access"),
        },
    )?;
    let generation = require_released(&reauthenticated, "ready", "reauthentication", None)?;
    require(
        generation != refresh_generation,
        "reauthentication must commit a new generation",
    )?;
    require(
        reauthenticated.prompts == 1,
        "reauthentication must present exactly one prompt",
    )?;
    require_opaque(
        root,
        &["gho_reauth_access", "ghr_reauth_refresh"],
        "reauthentication",
    )?;
    Ok(generation)
}

/// Runs the final validation step using the reauthenticated credential.
fn run_final_validation(
    root: &Utf8Path,
    origin: &str,
    reauth_generation: &str,
) -> Result<(), Box<dyn Error>> {
    let validated = run_probe(
        root,
        origin,
        &Step {
            now: START_SECONDS
                + LOGIN_TO_REFRESH
                + REFRESH_TO_RESTART
                + RESTART_TO_REJECTION
                + REAUTH_TO_VALIDATION,
            is_interactive: false,
            expected_secret: Some("gho_reauth_access"),
        },
    )?;
    require_released(
        &validated,
        "ready",
        "post-reauthentication validation",
        Some(reauth_generation),
    )?;
    require(
        validated.prompts == 0,
        "post-reauthentication validation must not prompt",
    )?;
    Ok(())
}

/// Runs the complete process-level lifecycle workflow.
#[test]
fn login_expiry_refresh_restart_and_reauthentication_workflow() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let root = Utf8Path::from_path(directory.path()).ok_or("temporary store root was not UTF-8")?;
    let server = RecordingServer::start(scripted_responses())?;
    let origin = server.origin();

    let login_generation = run_login(root, &origin)?;
    let refresh_generation = run_refresh(root, &origin, &login_generation)?;
    run_restart(root, &origin, &refresh_generation)?;
    run_rejected_refresh(root, &origin)?;
    let reauth_generation = run_reauthentication(root, &origin, &refresh_generation)?;
    run_final_validation(root, &origin, &reauth_generation)?;

    let requests = server.requests();
    require_requests(&requests)?;
    Ok(())
}
