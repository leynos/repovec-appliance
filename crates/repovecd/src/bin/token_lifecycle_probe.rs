//! Test-only probe that runs one lifecycle invocation in a fresh process.
//!
//! The process-level workflow test spawns this binary once per step, so each
//! step opens the real encrypted store, takes the lease, builds the real HTTP
//! adapters, and runs the lifecycle operation in a separate operating-system
//! process. It is built only with the `test-support` feature and is never part
//! of the shipped daemon.

use std::{cell::Cell, error::Error, io::Write, time::Duration};

use camino::Utf8PathBuf;
use repovec_core::github_oauth::{
    ClientId,
    lifecycle::{ClockError, CredentialStatus, UnixSeconds, WallClock},
};
use repovecd::{
    github_device_flow::{DeviceLoginPrompt, StdMonotonicClock, ThreadSleeper},
    github_oauth_client::{DeviceFlowEndpoints, GitHubOAuthClient},
    github_repository_client::GitHubApiEndpoint,
    github_token_lifecycle::{
        EnsureMode,
        GitHubCredentialHttp,
        GitHubIdentityClient,
        IssuedUserToken,
        LifecycleRequest,
        LifecycleRuntime,
        NeverCancelled,
        OsGenerationSource,
        WitnessRegistry,
        run_stored_credential_lifecycle,
    },
    github_token_store::{EncryptedGitHubTokenStore, StoredStatus},
    test_support::ExampleEncryptor,
};
use serde_json::{Value, json};

/// Status read timeout for the post-step inspection.
const STATUS_TIMEOUT: Duration = Duration::from_secs(30);

/// A wall clock fixed at the invocation's observation.
struct FixedWall {
    /// Wall-clock observation supplied by the parent test.
    now: UnixSeconds,
}

impl WallClock for FixedWall {
    fn now(&self) -> Result<UnixSeconds, ClockError> { Ok(self.now) }
}

/// Command-line arguments for one probe invocation.
struct Arguments {
    /// Store root opened by this process.
    root: Utf8PathBuf,
    /// Loopback origin serving the scripted GitHub responses.
    origin: String,
    /// Wall-clock observation in Unix seconds.
    now: i64,
    /// OAuth client identifier used by the lifecycle request.
    client_id: String,
    /// Requested OAuth scopes.
    scopes: Vec<String>,
    /// Whether the invocation may present the device-login prompt.
    is_interactive: bool,
    /// Access-token sentinel the step is expected to release, if any.
    expected_secret: Option<String>,
}

/// Parses `--flag value` pairs into a probe configuration.
fn parse_arguments(args: impl Iterator<Item = String>) -> Result<Arguments, Box<dyn Error>> {
    let mut root = None;
    let mut origin = None;
    let mut now = None;
    let mut client_id = None;
    let mut scopes = Vec::new();
    let mut is_interactive = false;
    let mut expected_secret = None;
    let mut arguments = args;
    while let Some(flag) = arguments.next() {
        match flag.as_str() {
            "--interactive" => is_interactive = true,
            "--root" => {
                root = Some(Utf8PathBuf::from(next_value(
                    &mut arguments,
                    flag.as_str(),
                )?));
            }
            "--origin" => origin = Some(next_value(&mut arguments, flag.as_str())?),
            "--now" => now = Some(next_value(&mut arguments, flag.as_str())?.parse()?),
            "--client-id" => client_id = Some(next_value(&mut arguments, flag.as_str())?),
            "--scope" => scopes.push(next_value(&mut arguments, flag.as_str())?),
            "--expect-secret" => expected_secret = Some(next_value(&mut arguments, flag.as_str())?),
            other => return Err(format!("unknown probe argument {other:?}").into()),
        }
    }
    if scopes.is_empty() {
        scopes.push("repo".to_owned());
    }
    Ok(Arguments {
        root: root.ok_or("probe requires --root")?,
        origin: origin.ok_or("probe requires --origin")?,
        now: now.ok_or("probe requires --now")?,
        client_id: client_id.ok_or("probe requires --client-id")?,
        scopes,
        is_interactive,
        expected_secret,
    })
}

/// Reads the value following a `--flag` argument.
fn next_value(
    arguments: &mut impl Iterator<Item = String>,
    flag: &str,
) -> Result<String, Box<dyn Error>> {
    arguments
        .next()
        .ok_or_else(|| format!("probe flag {flag} requires a value").into())
}

/// Runs one lifecycle invocation and builds its secret-free report.
fn run(args: &Arguments) -> Result<Value, Box<dyn Error>> {
    let endpoints = DeviceFlowEndpoints::new(
        format!("{}/login/device/code", args.origin),
        format!("{}/login/oauth/access_token", args.origin),
    );
    let oauth = GitHubOAuthClient::new(endpoints.clone())?;
    let device_api = GitHubOAuthClient::new(endpoints)?;
    let identity = GitHubIdentityClient::new(GitHubApiEndpoint::new(args.origin.as_str())?)?;
    let http = GitHubCredentialHttp::new(oauth, identity);
    let store = EncryptedGitHubTokenStore::open(&args.root, ExampleEncryptor)?;
    let lease = store.acquire_lease()?;
    let witnesses = WitnessRegistry::new();
    let sleeper = ThreadSleeper;
    let clock = StdMonotonicClock;
    let wall = FixedWall {
        now: UnixSeconds::new(args.now),
    };
    let generations = OsGenerationSource;
    let cancellation = NeverCancelled;
    let runtime = LifecycleRuntime {
        http: &http,
        device_api: &device_api,
        sleeper: &sleeper,
        clock: &clock,
        wall: &wall,
        generations: &generations,
        witnesses: &witnesses,
        cancellation: &cancellation,
    };
    let request = LifecycleRequest {
        client_id: Some(ClientId::new(args.client_id.clone())),
        scopes: args.scopes.clone(),
    };
    let prompts = Cell::new(0_u32);
    let present = |_prompt: &DeviceLoginPrompt| {
        prompts.set(prompts.get().saturating_add(1));
    };
    let mode = if args.is_interactive {
        EnsureMode::Interactive(&present)
    } else {
        EnsureMode::NonInteractive
    };
    let outcome = run_stored_credential_lifecycle(&runtime, &lease, &request, &mode);
    let status = lease.record_status(STATUS_TIMEOUT)?;
    match outcome {
        Ok(issued) => Ok(released_report(&issued, status, prompts.get(), args)),
        Err(failure) => Ok(json!({
            "outcome": "error",
            "category": failure.category().as_str(),
            "prompts": prompts.get(),
            "status": status_label(status),
        })),
    }
}

/// Builds the report for an invocation that released a token.
fn released_report(
    issued: &IssuedUserToken,
    status: StoredStatus,
    prompts: u32,
    args: &Arguments,
) -> Value {
    let secret_matched = args
        .expected_secret
        .as_deref()
        .map(|expected| expected == issued.token.secret());
    json!({
        "outcome": "released",
        "generation": issued.generation.to_string(),
        "prompts": prompts,
        "secret_matched": secret_matched,
        "status": status_label(status),
    })
}

/// Returns the stable JSON label for one stored status.
const fn status_label(status: StoredStatus) -> &'static str {
    match status {
        StoredStatus::Missing => "missing",
        StoredStatus::Legacy => "legacy",
        StoredStatus::Versioned(CredentialStatus::Ready) => "ready",
        StoredStatus::Versioned(CredentialStatus::Refreshing) => "refreshing",
        StoredStatus::Versioned(CredentialStatus::NeedsDeviceFlow) => "needs_device_flow",
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = parse_arguments(std::env::args().skip(1))?;
    let report = run(&args)?;
    writeln!(std::io::stdout().lock(), "{report}")?;
    Ok(())
}
