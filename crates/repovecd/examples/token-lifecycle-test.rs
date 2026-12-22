//! Local demonstrator for the GitHub token lifecycle.
//!
//! The example runs the real lifecycle operation over the real encrypted store
//! and scripted in-memory HTTP and device-flow adapters. It never reaches
//! GitHub. Two scenarios are available:
//!
//! - `journal` commits a refresh success and a fallback device authorization, emitting the
//!   lifecycle events through `tracing`. Run it under `systemd-run` so the events reach the
//!   journal.
//! - `corrupt-recovery` preserves a corrupt credential and runs one explicit recovery login.
//!
//! This is a diagnostics example and library demonstration, not a supported
//! production administration command.

use std::{
    error::Error,
    time::{Duration, Instant},
};

use cap_std::{ambient_authority, fs_utf8::Dir};
use repovec_core::github_oauth::{
    AccessToken,
    ClientId,
    DeviceAuthorization,
    DeviceCode,
    IssuedCredential,
    TokenPollOutcome,
    UserCode,
    lifecycle::{
        ClockError,
        CredentialGeneration,
        CredentialLifetime,
        CredentialMetadata,
        GenerationError,
        GenerationSource,
        ReadyCredential,
        RefreshToken,
        UnixSeconds,
        WallClock,
    },
};
use repovecd::{
    github_device_flow::{DeviceFlowApi, DeviceLoginPrompt, MonotonicClock, Sleeper, TokenStore},
    github_token_lifecycle::{
        CredentialHttp,
        EnsureMode,
        HttpError,
        LifecycleRequest,
        LifecycleRuntime,
        NeverCancelled,
        RefreshOutcome,
        SystemWallClock,
        ValidationOutcome,
        WitnessRegistry,
        recover_credential,
        run_credential_lifecycle,
    },
    github_token_store::EncryptedGitHubTokenStore,
};

/// OAuth client identifier used by the local scenarios.
const CLIENT_ID: &str = "repovec-lifecycle-test";
/// Access secret sentinel; no event may contain it.
const ACCESS_SENTINEL: &str = "gho_lifecycle_sentinel";
/// Refresh secret sentinel; no event may contain it.
const REFRESH_SENTINEL: &str = "ghr_lifecycle_sentinel";
/// Device-code sentinel; no event may contain it.
const DEVICE_SENTINEL: &str = "device-lifecycle-sentinel";
/// User-code sentinel; no event may contain it.
const USER_SENTINEL: &str = "USER-LIFECYCLE-SENTINEL";

/// Reversible example transform; provides no cryptographic security.
#[derive(Clone, Copy, Debug)]
struct ExampleEncryptor;

impl repovecd::github_token_store::CredentialEncryptor for ExampleEncryptor {
    type Error = std::io::Error;

    fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, Self::Error> {
        let mut ciphertext = b"example-encrypted:".to_vec();
        ciphertext.extend(plaintext.iter().rev());
        Ok(ciphertext)
    }

    fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>, Self::Error> {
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

/// A wall clock fixed at one instant.
struct FixedWallClock(UnixSeconds);

impl WallClock for FixedWallClock {
    fn now(&self) -> Result<UnixSeconds, ClockError> { Ok(self.0) }
}

/// A generation source returning successive values.
struct CountingGenerations(std::cell::Cell<u128>);

impl GenerationSource for CountingGenerations {
    fn next_generation(&self) -> Result<CredentialGeneration, GenerationError> {
        let value = self.0.get();
        self.0.set(value.saturating_add(1));
        Ok(CredentialGeneration::from_u128(value))
    }
}

/// A monotonic clock fixed at one instant.
struct FixedMonotonicClock(Instant);

impl MonotonicClock for FixedMonotonicClock {
    fn now(&self) -> Instant { self.0 }
}

/// A sleeper that returns immediately.
struct NoSleep;

impl Sleeper for NoSleep {
    fn sleep(&self, _duration: Duration) {}
}

/// A refresh boundary that always returns the supplied replacement.
struct ScriptedHttp {
    /// Replacement pair returned by a refresh.
    replacement: IssuedCredential,
}

impl CredentialHttp for ScriptedHttp {
    fn refresh(
        &self,
        _client_id: &ClientId,
        _refresh_token: &RefreshToken,
        _timeout: Duration,
    ) -> Result<RefreshOutcome, HttpError> {
        Ok(RefreshOutcome::Refreshed(self.replacement.clone()))
    }

    fn validate(
        &self,
        _token: &AccessToken,
        _timeout: Duration,
    ) -> Result<ValidationOutcome, HttpError> {
        Ok(ValidationOutcome::Rejected)
    }
}

/// A device-flow adapter that approves after one poll.
struct ScriptedDeviceApi {
    /// Credential returned on approval.
    issued: IssuedCredential,
}

impl DeviceFlowApi for ScriptedDeviceApi {
    type Error = LifecycleDeviceError;

    fn request_device_code(
        &self,
        _client_id: &ClientId,
        _scopes: &[String],
        _timeout: Duration,
    ) -> Result<DeviceAuthorization, Self::Error> {
        Ok(DeviceAuthorization {
            device_code: DeviceCode::new(DEVICE_SENTINEL),
            user_code: UserCode::new(USER_SENTINEL),
            verification_uri: "https://github.com/login/device".to_owned(),
            expires_in: Duration::from_mins(15),
            interval: Duration::from_secs(0),
        })
    }

    fn poll_token(
        &self,
        _client_id: &ClientId,
        _authorization: &DeviceAuthorization,
        _timeout: Duration,
    ) -> Result<TokenPollOutcome, Self::Error> {
        Ok(TokenPollOutcome::Authorized(self.issued.clone()))
    }
}

/// Failure returned by the scripted device-flow adapter.
#[derive(Debug, thiserror::Error)]
#[error("the scripted device flow failed")]
struct LifecycleDeviceError;

/// Builds the replacement pair a scripted refresh returns.
fn replacement() -> IssuedCredential {
    IssuedCredential {
        access_token: AccessToken::new("gho_replacement", ["repo"]),
        refresh_token: Some(RefreshToken::new("ghr_replacement")),
        lifetime: CredentialLifetime {
            access: Some(Duration::from_secs(3_600)),
            refresh: Some(Duration::from_hours(720)),
        },
    }
}

/// Commits an expired ready record directly through the lease.
fn commit_expired_record(
    store: &EncryptedGitHubTokenStore<ExampleEncryptor>,
    refresh: bool,
    issued_at: UnixSeconds,
) -> Result<(), Box<dyn Error>> {
    let lifetime = CredentialLifetime {
        access: Some(Duration::from_secs(60)),
        refresh: refresh.then(|| Duration::from_secs(600)),
    };
    let credential = IssuedCredential {
        access_token: AccessToken::new(ACCESS_SENTINEL, ["repo"]),
        refresh_token: refresh.then(|| RefreshToken::new(REFRESH_SENTINEL)),
        lifetime,
    };
    let metadata = CredentialMetadata::new(
        CredentialGeneration::from_u128(1),
        issued_at,
        lifetime,
        refresh,
    );
    let lease = store.acquire_lease()?;
    lease.store(&ReadyCredential {
        credential,
        metadata,
    })?;
    Ok(())
}

/// Opens a fresh store in a temporary directory.
fn fresh_store(
    directory: &tempfile::TempDir,
) -> Result<EncryptedGitHubTokenStore<ExampleEncryptor>, Box<dyn Error>> {
    let root = camino::Utf8Path::from_path(directory.path())
        .ok_or_else(|| std::io::Error::other("temporary path was not UTF-8"))?;
    Ok(EncryptedGitHubTokenStore::open(root, ExampleEncryptor)?)
}

/// Runs the refresh-success and fallback scenarios, emitting lifecycle events.
fn journal_scenario() -> Result<(), Box<dyn Error>> {
    let clock = FixedMonotonicClock(Instant::now());
    let wall_now = SystemWallClock.now()?;
    let witnesses = WitnessRegistry::new();
    let cancellation = NeverCancelled;
    let sleeper = NoSleep;
    let generations = CountingGenerations(std::cell::Cell::new(100));
    let replacement_credential = replacement();
    let http = ScriptedHttp {
        replacement: replacement_credential,
    };
    let device = ScriptedDeviceApi {
        issued: replacement(),
    };
    let request = LifecycleRequest {
        client_id: Some(ClientId::new(CLIENT_ID)),
        scopes: vec!["repo".to_owned()],
    };

    // Committed refresh: the stored pair is expired and carries a refresh
    // credential, so the operation refreshes and commits the replacement.
    let refresh_directory = tempfile::tempdir()?;
    let refresh_store = fresh_store(&refresh_directory)?;
    let issued_at = UnixSeconds::new(wall_now.get().saturating_sub(120));
    commit_expired_record(&refresh_store, true, issued_at)?;
    let refresh_lease = refresh_store.acquire_lease()?;
    let wall = FixedWallClock(wall_now);
    let runtime = LifecycleRuntime {
        http: &http,
        device_api: &device,
        sleeper: &sleeper,
        clock: &clock,
        wall: &wall,
        generations: &generations,
        witnesses: &witnesses,
        cancellation: &cancellation,
    };
    let refreshed = run_credential_lifecycle(
        &runtime,
        &refresh_lease,
        &request,
        &EnsureMode::NonInteractive,
    )?;
    if refreshed.token.secret() != "gho_replacement" {
        return Err(std::io::Error::other("refresh did not release the replacement").into());
    }
    drop(refresh_lease);

    // Fallback: an expired credential with no refresh capability starts one
    // device authorization and commits the approved credential.
    let fallback_directory = tempfile::tempdir()?;
    let fallback_store = fresh_store(&fallback_directory)?;
    commit_expired_record(&fallback_store, false, issued_at)?;
    let fallback_lease = fallback_store.acquire_lease()?;
    let prompts = std::cell::Cell::new(0_u32);
    let present = |_prompt: &DeviceLoginPrompt| prompts.set(prompts.get().saturating_add(1));
    let approved = run_credential_lifecycle(
        &runtime,
        &fallback_lease,
        &request,
        &EnsureMode::Interactive(&present),
    )?;
    if approved.token.secret() != "gho_replacement" || prompts.get() != 1 {
        return Err(std::io::Error::other("fallback did not complete one prompt").into());
    }
    Ok(())
}

/// Preserves a corrupt record and runs one explicit recovery login.
fn corrupt_recovery_scenario() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let root = camino::Utf8Path::from_path(directory.path())
        .ok_or_else(|| std::io::Error::other("temporary path was not UTF-8"))?;
    let store = EncryptedGitHubTokenStore::open(root, ExampleEncryptor)?;
    let writable = Dir::open_ambient_dir(root, ambient_authority())?;
    writable.write("github-oauth-token.cred", b"corrupt-record")?;
    let clock = FixedMonotonicClock(Instant::now());
    let wall_now = SystemWallClock.now()?;
    let witnesses = WitnessRegistry::new();
    let cancellation = NeverCancelled;
    let sleeper = NoSleep;
    let generations = CountingGenerations(std::cell::Cell::new(200));
    let http = ScriptedHttp {
        replacement: replacement(),
    };
    let device = ScriptedDeviceApi {
        issued: replacement(),
    };
    let wall = FixedWallClock(wall_now);
    let runtime = LifecycleRuntime {
        http: &http,
        device_api: &device,
        sleeper: &sleeper,
        clock: &clock,
        wall: &wall,
        generations: &generations,
        witnesses: &witnesses,
        cancellation: &cancellation,
    };
    let lease = store.acquire_lease()?;
    let request = LifecycleRequest {
        client_id: Some(ClientId::new(CLIENT_ID)),
        scopes: vec!["repo".to_owned()],
    };
    let recovered = recover_credential(&runtime, &lease, &request, &|_prompt| {})?;
    if recovered.token.secret() != "gho_replacement" {
        return Err(std::io::Error::other("recovery did not commit a credential").into());
    }
    drop(lease);
    let backup = writable.metadata("github-oauth-token.cred.corrupt");
    if backup.is_err() {
        return Err(std::io::Error::other("the corrupt record was not preserved").into());
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let _ignored = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_target(false)
        .try_init();
    let mut arguments = std::env::args().skip(1);
    let scenario = match arguments.next().as_deref() {
        Some("--scenario") => arguments.next().unwrap_or_else(|| "journal".to_owned()),
        Some(scenario) => scenario.to_owned(),
        None => "journal".to_owned(),
    };
    match scenario.as_str() {
        "journal" => journal_scenario(),
        "corrupt-recovery" => corrupt_recovery_scenario(),
        other => Err(std::io::Error::other(format!(
            "unknown scenario {other:?}; expected journal or corrupt-recovery"
        ))
        .into()),
    }
}
