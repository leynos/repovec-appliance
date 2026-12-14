//! One-shot example: list the GitHub repositories one principal can see.
//!
//! This is the operator-observable acceptance surface for roadmap item 2.2.1.
//! It supplies only the process boundary — the argument vector, the process
//! streams, and the production credential loader — to
//! `repovecd::repository_listing_command::cli`, which owns the argument
//! parsing, the usage text, and the exit-code mapping. The run acquires one
//! credential through the mode named on the command line, drives one complete
//! listing traversal with fixed documented budgets, and prints one
//! `owner/name` line per observation only after the traversal succeeded. It is
//! a diagnostics example and library demonstration, not a new `repovectl`
//! command.
//!
//! # Examples
//!
//! ```text
//! cargo run -p repovecd --example list_github_repositories -- --help
//! cargo run -p repovecd --example list_github_repositories -- \
//!     --user-store /etc/repovec
//! ```

use std::{ffi::OsString, io, process::ExitCode};

use camino::Utf8Path;
use repovec_core::github_oauth::{ClientId, lifecycle::CredentialGeneration};
use repovecd::{
    github_device_flow::{StdMonotonicClock, ThreadSleeper},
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
        SystemWallClock,
        WitnessRegistry,
        ensure_usable_token,
        report_rejection_for_store,
    },
    github_token_store::{EncryptedGitHubTokenStore, SystemCommandRunner, SystemdCredsEncryptor},
    repository_listing_command::{
        CredentialError,
        UserCredentialSource,
        cli::{CliRun, run},
    },
};

/// Obtains the user credential through the lifecycle operation.
struct EncryptedUserTokens {
    /// In-process witnesses for this run.
    witnesses: WitnessRegistry,
    /// OAuth client identifier, when the operator configured one.
    client_id: Option<ClientId>,
}

impl UserCredentialSource for EncryptedUserTokens {
    fn acquire(&self, root: &Utf8Path) -> Result<IssuedUserToken, CredentialError> {
        let encryptor = SystemdCredsEncryptor::new(SystemCommandRunner);
        let store = EncryptedGitHubTokenStore::open(root, encryptor)
            .map_err(|error| user_store(error.to_string()))?;
        let lease = store
            .acquire_lease()
            .map_err(|error| user_store(error.to_string()))?;
        let oauth = GitHubOAuthClient::new(DeviceFlowEndpoints::github())
            .map_err(|error| user_store(error.to_string()))?;
        let device_api = GitHubOAuthClient::new(DeviceFlowEndpoints::github())
            .map_err(|error| user_store(error.to_string()))?;
        let identity = GitHubIdentityClient::new(GitHubApiEndpoint::github()).map_err(issue)?;
        let http = GitHubCredentialHttp::new(oauth, identity);
        let clock = StdMonotonicClock;
        let wall = SystemWallClock;
        let generations = OsGenerationSource;
        let sleeper = ThreadSleeper;
        let cancellation = NeverCancelled;
        let runtime = LifecycleRuntime {
            http: &http,
            device_api: &device_api,
            sleeper: &sleeper,
            clock: &clock,
            wall: &wall,
            generations: &generations,
            witnesses: &self.witnesses,
            cancellation: &cancellation,
        };
        let request = LifecycleRequest {
            client_id: self.client_id.clone(),
            scopes: Vec::new(),
        };
        ensure_usable_token(&runtime, &lease, &request, &EnsureMode::NonInteractive).map_err(
            |error| CredentialError::UserStore {
                reason: error.to_string(),
            },
        )
    }

    fn report_rejection(&self, root: &Utf8Path, generation: CredentialGeneration) {
        let encryptor = SystemdCredsEncryptor::new(SystemCommandRunner);
        if let Ok(store) = EncryptedGitHubTokenStore::open(root, encryptor) {
            let _ignored = report_rejection_for_store(&store, &self.witnesses, generation);
        }
    }
}

/// Maps a failure message onto the sanitized credential reason.
const fn user_store(reason: String) -> CredentialError { CredentialError::UserStore { reason } }

/// Maps an identity-client construction failure onto the credential reason.
fn issue(error: repovecd::github_token_lifecycle::HttpError) -> CredentialError {
    CredentialError::UserStore {
        reason: error.to_string(),
    }
}

/// Reads the optional OAuth client identifier at this composition root.
///
/// The listing command never reads the environment itself. Without an
/// identifier the stored credential is still validated, but an expired
/// credential reports reauthentication required instead of refreshing.
#[expect(
    clippy::disallowed_methods,
    reason = "composition root: the only read of REPOVEC_GITHUB_CLIENT_ID"
)]
fn configured_client_id() -> Option<ClientId> {
    std::env::var("REPOVEC_GITHUB_CLIENT_ID")
        .ok()
        .filter(|value| !value.is_empty())
        .map(ClientId::new)
}

/// Installs the subscriber the run's structured events are reported through.
///
/// Events go to standard error, leaving standard output for `owner/name`
/// lines. The level is `INFO`, the level the composition's own events use; a
/// process that already configured a subscriber keeps it.
fn install_event_subscriber() {
    let _ignored = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_target(false)
        .with_writer(io::stderr)
        .try_init();
}

fn main() -> ExitCode {
    install_event_subscriber();
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let process_stdin = io::stdin();
    let mut stdin = process_stdin.lock();
    let process_stdout = io::stdout();
    let mut stdout = process_stdout.lock();
    let process_stderr = io::stderr();
    let mut stderr = process_stderr.lock();
    let source = EncryptedUserTokens {
        witnesses: WitnessRegistry::new(),
        client_id: configured_client_id(),
    };
    let mut command_line = CliRun {
        arguments: &arguments,
        stdin: &mut stdin,
        stdout: &mut stdout,
        stderr: &mut stderr,
        credential_source: &source,
    };

    ExitCode::from(run(&mut command_line))
}
