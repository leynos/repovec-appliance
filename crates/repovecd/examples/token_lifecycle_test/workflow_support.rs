//! Scripted clocks, responses, and assertions for the local-server workflow.
//!
//! The workflow driver advances these clocks explicitly so expiry and
//! reauthentication are deterministic. The scripted responses and request
//! assertions keep the loopback server contract visible without coupling the
//! driver to a live GitHub account.

use std::{
    error::Error,
    sync::atomic::{AtomicI64, AtomicU64, Ordering},
    time::{Duration, Instant},
};

use camino::Utf8Path;
use cap_std::{ambient_authority, fs_utf8::Dir};
use monotony::MonotonicClock;
use repovec_core::github_oauth::lifecycle::{ClockError, UnixSeconds, WallClock};
use repovec_test_helpers::recording_http::{RecordedRequest, ScriptedResponse};
use repovecd::{github_device_flow::Sleeper, github_token_store::CredentialEncryptor};

/// OAuth client identifier used by the local workflow.
pub(super) const CLIENT_ID: &str = "repovec-lifecycle-test";
/// Credential filename read back to confirm the stored ciphertext is opaque.
const CREDENTIAL_FILE: &str = "github-oauth-token.cred";
/// Initial wall-clock observation for the workflow.
const START_SECONDS: i64 = 1_700_000_000;

/// Reversible example transform; provides no cryptographic security.
#[derive(Clone, Copy, Debug)]
pub struct ExampleEncryptor;

impl CredentialEncryptor for ExampleEncryptor {
    type Error = std::io::Error;

    fn encrypt(&self, plaintext: &[u8], _timeout: Duration) -> Result<Vec<u8>, Self::Error> {
        let mut ciphertext = b"example-encrypted:".to_vec();
        ciphertext.extend(plaintext.iter().rev());
        Ok(ciphertext)
    }

    fn decrypt(&self, ciphertext: &[u8], _timeout: Duration) -> Result<Vec<u8>, Self::Error> {
        let encrypted = ciphertext
            .strip_prefix(b"example-encrypted:")
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "missing example encryption prefix",
                )
            })?;
        Ok(encrypted.iter().rev().copied().collect())
    }
}

/// A wall clock advanced explicitly between workflow invocations.
pub(super) struct ScriptedWall {
    /// Current wall-clock observation.
    now: AtomicI64,
}

impl ScriptedWall {
    /// Creates a wall clock at the initial workflow observation.
    pub(super) const fn new() -> Self {
        Self {
            now: AtomicI64::new(START_SECONDS),
        }
    }
}

impl WallClock for ScriptedWall {
    fn now(&self) -> Result<UnixSeconds, ClockError> {
        Ok(UnixSeconds::new(self.now.load(Ordering::SeqCst)))
    }
}

/// A monotonic clock advanced explicitly between workflow invocations.
pub(super) struct ScriptedClock {
    /// Instant from which elapsed time is measured.
    base: Instant,
    /// Whole elapsed seconds added to the base.
    elapsed_seconds: AtomicU64,
}

impl ScriptedClock {
    /// Creates a monotonic clock at the monotonic base.
    pub(super) fn new() -> Self {
        Self {
            base: Instant::now(),
            elapsed_seconds: AtomicU64::new(0),
        }
    }
}

impl MonotonicClock for ScriptedClock {
    fn now(&self) -> Instant {
        self.base + Duration::from_secs(self.elapsed_seconds.load(Ordering::SeqCst))
    }
}

/// A sleeper that returns immediately so poll intervals never delay the run.
pub(super) struct NoSleep;

impl Sleeper for NoSleep {
    fn sleep(&self, _duration: Duration) {}
}

/// Advances both workflow clocks by `by`.
pub(super) fn advance(
    clock: &ScriptedClock,
    wall: &ScriptedWall,
    by: Duration,
) -> Result<(), Box<dyn Error>> {
    let seconds = i64::try_from(by.as_secs())
        .map_err(|_| std::io::Error::other("workflow advance exceeds i64 seconds"))?;
    clock
        .elapsed_seconds
        .fetch_add(by.as_secs(), Ordering::SeqCst);
    wall.now.fetch_add(seconds, Ordering::SeqCst);
    Ok(())
}

/// Returns an error with `message` when `condition` is false.
pub(super) fn require(condition: bool, message: &str) -> Result<(), Box<dyn Error>> {
    if condition {
        Ok(())
    } else {
        Err(std::io::Error::other(message.to_owned()).into())
    }
}

/// Builds the scripted responses for every workflow step.
pub(super) fn scripted_responses() -> Vec<ScriptedResponse> {
    vec![
        ScriptedResponse::new(200).with_body(concat!(
            r#"{"device_code":"device-login","user_code":"USER-LOGIN","#,
            r#""verification_uri":"https://github.com/login/device","#,
            r#""expires_in":900,"interval":0}"#
        )),
        ScriptedResponse::new(200).with_body(concat!(
            r#"{"access_token":"gho_login_access","token_type":"bearer","#,
            r#""scope":"repo","refresh_token":"ghr_login_refresh","#,
            r#""expires_in":60,"refresh_token_expires_in":7200}"#
        )),
        ScriptedResponse::new(200).with_body(concat!(
            r#"{"access_token":"gho_refresh_access","token_type":"bearer","#,
            r#""scope":"repo","refresh_token":"ghr_refresh_refresh","#,
            r#""expires_in":3600,"refresh_token_expires_in":7200}"#
        )),
        ScriptedResponse::new(200).with_body(r#"{"login":"octocat"}"#),
        ScriptedResponse::new(200).with_body(r#"{"error":"bad_refresh_token"}"#),
    ]
}

/// Verifies the encrypted file does not contain either plaintext sentinel.
pub(super) fn require_ciphertext_opaque(
    root: &Utf8Path,
    secrets: &[&str],
) -> Result<(), Box<dyn Error>> {
    let directory = Dir::open_ambient_dir(root, ambient_authority())?;
    let ciphertext = directory.read(CREDENTIAL_FILE)?;
    for secret in secrets {
        let needle = secret.as_bytes();
        let leaked = ciphertext
            .windows(needle.len())
            .any(|window| window == needle);
        require(
            !leaked,
            &format!("the stored ciphertext must not contain plaintext {secret:?}"),
        )?;
    }
    Ok(())
}

/// Returns the scripted request at `index` or names the missing step.
fn request_at(
    requests: &[RecordedRequest],
    index: usize,
) -> Result<&RecordedRequest, Box<dyn Error>> {
    requests
        .get(index)
        .ok_or_else(|| std::io::Error::other(format!("missing scripted request {index}")).into())
}

/// Verifies every scripted request's method, path, and secret-free target.
pub(super) fn require_requests(requests: &[RecordedRequest]) -> Result<(), Box<dyn Error>> {
    let paths: Vec<&str> = requests.iter().map(RecordedRequest::path).collect();
    require(
        paths
            == [
                "/login/device/code",
                "/login/oauth/access_token",
                "/login/oauth/access_token",
                "/user",
                "/login/oauth/access_token",
            ],
        &format!("unexpected request paths: {paths:?}"),
    )?;
    for request in requests {
        require(
            !request.target.contains("gho_")
                && !request.target.contains("ghr_")
                && !request.target.contains("device-login"),
            &format!(
                "a credential or device code appeared in a URL: {}",
                request.target
            ),
        )?;
    }
    let login_scope = request_at(requests, 0)?.body_text();
    require(
        login_scope.contains("client_id=repovec-lifecycle-test")
            && login_scope.contains("scope=repo"),
        &format!("the device-code body must carry client and scope: {login_scope}"),
    )?;
    let poll = request_at(requests, 1)?.body_text();
    require(
        poll.contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code")
            && poll.contains("device_code=device-login"),
        &format!("the poll body must carry the device grant: {poll}"),
    )?;
    let first_refresh = request_at(requests, 2)?.body_text();
    require(
        first_refresh.contains("grant_type=refresh_token")
            && first_refresh.contains("refresh_token=ghr_login_refresh"),
        &format!("the refresh must submit the login refresh token: {first_refresh}"),
    )?;
    let validation = request_at(requests, 3)?;
    require(
        validation.method == "GET"
            && validation.header("authorization") == Some("Bearer gho_refresh_access"),
        "the restart validation must send the refreshed access token to GET /user",
    )?;
    let rejected_refresh = request_at(requests, 4)?.body_text();
    require(
        rejected_refresh.contains("refresh_token=ghr_refresh_refresh"),
        &format!("the final refresh must submit the rotated token: {rejected_refresh}"),
    )?;
    Ok(())
}
