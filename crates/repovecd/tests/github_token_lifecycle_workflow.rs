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

#[path = "common/github_token_workflow_probe.rs"]
mod probe;

use std::error::Error;

use camino::Utf8Path;
use cap_std::{ambient_authority, fs_utf8::Dir};
use probe::{
    Label,
    Origin,
    Outcome,
    ReleaseExpectation,
    Report,
    Status,
    Step,
    require_released,
    run_probe,
};
use repovec_core::GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE;
use repovec_test_helpers::{
    github_token_workflow::{
        require,
        require_ciphertext_has_no_plaintext,
        require_requests,
        scripted_responses,
    },
    recording_http::RecordingServer,
};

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

/// Named phases of the scripted lifecycle workflow.
#[derive(Clone, Copy)]
enum Phase {
    /// Interactive first login.
    Login,
    /// Silent refresh after access expiry.
    Refresh,
    /// Live validation after a restart.
    Restart,
    /// Rejected refresh that requires reauthentication.
    RejectedRefresh,
    /// Interactive reauthentication after retirement.
    Reauthentication,
    /// Final validation of the reauthenticated credential.
    FinalValidation,
}

impl Phase {
    /// Returns the wall-clock observation for this phase.
    const fn now(self) -> i64 {
        match self {
            Self::Login => START_SECONDS,
            Self::Refresh => START_SECONDS + LOGIN_TO_REFRESH,
            Self::Restart => START_SECONDS + LOGIN_TO_REFRESH + REFRESH_TO_RESTART,
            Self::RejectedRefresh | Self::Reauthentication => {
                START_SECONDS + LOGIN_TO_REFRESH + REFRESH_TO_RESTART + RESTART_TO_REJECTION
            }
            Self::FinalValidation => {
                START_SECONDS
                    + LOGIN_TO_REFRESH
                    + REFRESH_TO_RESTART
                    + RESTART_TO_REJECTION
                    + REAUTH_TO_VALIDATION
            }
        }
    }

    /// Returns whether this phase may present a device-login prompt.
    const fn is_interactive(self) -> bool { matches!(self, Self::Login | Self::Reauthentication) }

    /// Returns the access-token sentinel this phase expects to release.
    const fn expected_secret(self) -> Option<&'static str> {
        match self {
            Self::Login => Some("gho_login_access"),
            Self::Refresh | Self::Restart => Some("gho_refresh_access"),
            Self::RejectedRefresh => None,
            Self::Reauthentication | Self::FinalValidation => Some("gho_reauth_access"),
        }
    }

    /// Returns the step label used in assertion diagnostics.
    const fn label(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Refresh => "refresh",
            Self::Restart => "restart",
            Self::RejectedRefresh => "rejected refresh",
            Self::Reauthentication => "reauthentication",
            Self::FinalValidation => "post-reauthentication validation",
        }
    }
}

/// Runs one workflow phase and returns its secret-free report.
fn run_phase(root: &Utf8Path, origin: Origin<'_>, phase: Phase) -> Result<Report, Box<dyn Error>> {
    run_probe(
        root,
        origin,
        &Step {
            now: phase.now(),
            is_interactive: phase.is_interactive(),
            expected_secret: phase.expected_secret(),
        },
    )
}

/// Expected properties of one credential replacement step.
struct ReplacementExpectation<'a> {
    /// Phase being checked.
    phase: Phase,
    /// Previous generation the replacement must not reuse, if any.
    previous_generation: Option<&'a str>,
    /// Expected number of device-login prompts.
    expected_prompts: u32,
    /// Refresh-token sentinel the ciphertext must not expose.
    refresh_secret: &'a str,
}

/// Requires a released phase with the expected prompt count and ciphertext opacity.
fn require_replacement(
    root: &Utf8Path,
    report: &Report,
    expectation: &ReplacementExpectation<'_>,
) -> Result<String, Box<dyn Error>> {
    let phase = expectation.phase;
    let generation = require_released(
        report,
        &ReleaseExpectation {
            label: Label::new(phase.label()),
            status: Status::Ready,
            expected_generation: None,
        },
    )?;
    if let Some(previous) = expectation.previous_generation {
        require(
            generation != previous,
            &format!("{}: must commit a new generation", phase.label()),
        )?;
    }
    require(
        report.prompts == expectation.expected_prompts,
        &format!(
            "{}: expected {} prompt(s), got {}",
            phase.label(),
            expectation.expected_prompts,
            report.prompts
        ),
    )?;
    if let Some(secret) = phase.expected_secret() {
        require_opaque(root, &[secret, expectation.refresh_secret], phase.label())?;
    }
    Ok(generation)
}

/// Requires a validation phase to keep the same generation without prompting.
fn require_validation(
    report: &Report,
    phase: Phase,
    expected_generation: &str,
) -> Result<(), Box<dyn Error>> {
    require_released(
        report,
        &ReleaseExpectation {
            label: Label::new(phase.label()),
            status: Status::Ready,
            expected_generation: Some(expected_generation),
        },
    )?;
    require(
        report.prompts == 0,
        &format!("{} must not prompt", phase.label()),
    )
}

/// Requires a rejected-refresh phase to retire the stored record.
fn require_rejection(report: &Report) -> Result<(), Box<dyn Error>> {
    require(
        report.outcome == Outcome::Error,
        "a rejected refresh must not release a token",
    )?;
    require(
        report.category.as_deref() == Some("reauthentication_required"),
        "a rejected refresh must report reauthentication_required",
    )?;
    require(
        report.status == Status::NeedsDeviceFlow,
        "a rejected refresh must retire the stored record",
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

    let login = run_phase(root, Origin::new(&origin), Phase::Login)?;
    let login_generation = require_replacement(
        root,
        &login,
        &ReplacementExpectation {
            phase: Phase::Login,
            previous_generation: None,
            expected_prompts: 1,
            refresh_secret: "ghr_login_refresh",
        },
    )?;
    let refresh = run_phase(root, Origin::new(&origin), Phase::Refresh)?;
    let refresh_generation = require_replacement(
        root,
        &refresh,
        &ReplacementExpectation {
            phase: Phase::Refresh,
            previous_generation: Some(&login_generation),
            expected_prompts: 0,
            refresh_secret: "ghr_refresh_refresh",
        },
    )?;
    let restart = run_phase(root, Origin::new(&origin), Phase::Restart)?;
    require_validation(&restart, Phase::Restart, &refresh_generation)?;
    let rejected = run_phase(root, Origin::new(&origin), Phase::RejectedRefresh)?;
    require_rejection(&rejected)?;
    let reauthentication = run_phase(root, Origin::new(&origin), Phase::Reauthentication)?;
    let reauth_generation = require_replacement(
        root,
        &reauthentication,
        &ReplacementExpectation {
            phase: Phase::Reauthentication,
            previous_generation: Some(&refresh_generation),
            expected_prompts: 1,
            refresh_secret: "ghr_reauth_refresh",
        },
    )?;
    let validation = run_phase(root, Origin::new(&origin), Phase::FinalValidation)?;
    require_validation(&validation, Phase::FinalValidation, &reauth_generation)?;

    let requests = server.requests();
    require_requests(&requests)?;
    Ok(())
}
