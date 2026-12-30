//! In-process local-server workflow for the GitHub token lifecycle.
//!
//! Each step opens the real encrypted store, acquires the lease, builds the
//! real OAuth and identity HTTP adapters, and calls the real lifecycle
//! operation against one scripted loopback server, modelling a restart by
//! rebuilding those adapters in the same process. The sequence covers
//! interactive login, access expiry with refresh, restart with live identity
//! validation, and interactive reauthentication after a rejected refresh. The
//! separate process-level integration test drives the same steps through the
//! `repovecd-token-lifecycle-probe` binary.

use std::{cell::Cell, error::Error, time::Duration};

use camino::Utf8Path;
use repovec_core::github_oauth::{
    ClientId,
    lifecycle::{CredentialGeneration, CredentialStatus},
};
use repovec_test_helpers::recording_http::RecordingServer;
use repovecd::{
    github_device_flow::DeviceLoginPrompt,
    github_oauth_client::{DeviceFlowEndpoints, GitHubOAuthClient, OAuthClientError},
    github_repository_client::GitHubApiEndpoint,
    github_token_lifecycle::{
        EnsureMode,
        GitHubCredentialHttp,
        GitHubIdentityClient,
        IssuedUserToken,
        LifecycleFailure,
        LifecycleRequest,
        LifecycleRuntime,
        NeverCancelled,
        OsGenerationSource,
        WitnessRegistry,
        run_stored_credential_lifecycle,
    },
    github_token_store::{
        CredentialEncryptor,
        EncryptedGitHubTokenStore,
        StoredStatus,
        TokenStoreError,
    },
};

#[path = "workflow_support.rs"]
mod support;

pub use support::ExampleEncryptor;
use support::{
    CLIENT_ID,
    NoSleep,
    ScriptedClock,
    ScriptedWall,
    advance,
    require,
    require_ciphertext_opaque,
    require_requests,
    scripted_responses,
};

/// Expected token and generation relation for one workflow step.
#[derive(Clone, Copy)]
enum StepExpectation {
    /// Expired access refreshes to a new generation.
    Refresh {
        /// Generation before the refresh.
        previous: CredentialGeneration,
    },
    /// Interactive reauthentication replaces the retired pair.
    Reauthenticate {
        /// Generation before reauthentication.
        previous: CredentialGeneration,
    },
    /// A fresh process validates and keeps the same generation.
    Restart {
        /// Generation before the restart.
        expected: CredentialGeneration,
        /// Token the validation must release.
        secret: &'static str,
        /// Label used in assertions and status checks.
        label: &'static str,
    },
}

impl StepExpectation {
    /// Returns the step label used in assertions and status checks.
    const fn label(&self) -> &'static str {
        match self {
            Self::Refresh { .. } => "refresh",
            Self::Reauthenticate { .. } => "reauthentication",
            Self::Restart { label, .. } => label,
        }
    }

    /// Checks the token secret and generation relation for this step.
    fn check(&self, issued: &IssuedUserToken) -> bool {
        let secret = issued.token.secret();
        let generation = issued.generation;
        match self {
            Self::Refresh { previous } => secret == "gho_refresh_access" && generation != *previous,
            Self::Reauthenticate { previous } => {
                secret == "gho_reauth_access" && generation != *previous
            }
            Self::Restart {
                expected,
                secret: expected_secret,
                ..
            } => *expected_secret == issued.token.secret() && generation == *expected,
        }
    }
}

/// Shared local-server and clock fixture for the workflow invocations.
struct Workflow<'a, E> {
    /// Temporary store root reused across process-like invocations.
    root: &'a Utf8Path,
    /// Encryptor applied to every stored record.
    encryptor: &'a E,
    /// Scripted loopback server.
    server: &'a RecordingServer,
    /// Monotonic clock advanced across invocations.
    clock: &'a ScriptedClock,
    /// Wall clock advanced across invocations.
    wall: &'a ScriptedWall,
    /// Lifecycle request used by every invocation.
    request: &'a LifecycleRequest,
}

impl<E> Workflow<'_, E>
where
    E: CredentialEncryptor + Clone + Send + Sync + 'static,
{
    /// Runs one invocation with fresh store, lease, adapters, and witnesses.
    fn invoke(
        &self,
        prompt: Option<&dyn Fn(&DeviceLoginPrompt)>,
    ) -> Result<IssuedUserToken, Box<dyn Error>> {
        let origin = self.server.origin();
        let endpoints = DeviceFlowEndpoints::new(
            format!("{origin}/login/device/code"),
            format!("{origin}/login/oauth/access_token"),
        );
        let oauth = GitHubOAuthClient::new(endpoints.clone())?;
        let device_api = GitHubOAuthClient::new(endpoints)?;
        let identity = GitHubIdentityClient::new(GitHubApiEndpoint::new(origin)?)?;
        let http = GitHubCredentialHttp::new(oauth, identity);
        let store = EncryptedGitHubTokenStore::open(self.root, self.encryptor.clone())?;
        let lease = store.acquire_lease()?;
        let witnesses = WitnessRegistry::new();
        let sleeper = NoSleep;
        let generations = OsGenerationSource;
        let cancellation = NeverCancelled;
        let runtime = LifecycleRuntime {
            http: &http,
            device_api: &device_api,
            sleeper: &sleeper,
            clock: self.clock,
            wall: self.wall,
            generations: &generations,
            witnesses: &witnesses,
            cancellation: &cancellation,
        };
        let mode = prompt.map_or(EnsureMode::NonInteractive, |callback| {
            EnsureMode::Interactive(callback)
        });
        run_stored_credential_lifecycle(&runtime, &lease, self.request, &mode).map_err(Into::into)
    }

    /// Verifies the stored record has the expected status.
    fn require_status(&self, expected: StoredStatus, step: &str) -> Result<(), Box<dyn Error>> {
        let store = EncryptedGitHubTokenStore::open(self.root, self.encryptor.clone())?;
        let lease = store.acquire_lease()?;
        let actual = lease.record_status(Duration::from_secs(30))?;
        require(
            actual == expected,
            &format!("{step}: expected stored status {expected:?}, got {actual:?}"),
        )
    }

    /// Runs interactive login and checks the stored ciphertext stays opaque.
    fn login(&self) -> Result<IssuedUserToken, Box<dyn Error>> {
        let prompts = Cell::new(0_u32);
        let present = |_prompt: &DeviceLoginPrompt| {
            prompts.set(prompts.get().saturating_add(1));
        };
        let login = self.invoke(Some(&present))?;
        require(
            login.token.secret() == "gho_login_access" && prompts.get() == 1,
            "interactive login must release the granted token after one prompt",
        )?;
        self.require_status(StoredStatus::Versioned(CredentialStatus::Ready), "login")?;
        require_ciphertext_opaque(self.root, &["gho_login_access", "ghr_login_refresh"])?;
        Ok(login)
    }

    /// Advances both clocks by `seconds`, then runs one non-interactive step.
    fn step(&self, seconds: u64) -> Result<IssuedUserToken, Box<dyn Error>> {
        advance(self.clock, self.wall, Duration::from_secs(seconds))?;
        self.invoke(None)
    }

    /// Runs one timed step and checks the returned token and stored status.
    fn require_step(
        &self,
        step: StepExpectation,
        issued: &IssuedUserToken,
    ) -> Result<(), Box<dyn Error>> {
        require(
            step.check(issued),
            &format!("{}: unexpected token or generation", step.label()),
        )?;
        self.require_status(
            StoredStatus::Versioned(CredentialStatus::Ready),
            step.label(),
        )
    }

    /// Expires the login token and checks the single refresh exchange commits.
    fn refresh(&self, login: &IssuedUserToken) -> Result<IssuedUserToken, Box<dyn Error>> {
        let refreshed = self.step(120)?;
        self.require_step(
            StepExpectation::Refresh {
                previous: login.generation,
            },
            &refreshed,
        )?;
        Ok(refreshed)
    }

    /// Restarts the process and checks live validation releases the replacement.
    fn restart(&self, refreshed: &IssuedUserToken) -> Result<(), Box<dyn Error>> {
        let restarted = self.step(10)?;
        self.require_step(
            StepExpectation::Restart {
                expected: refreshed.generation,
                secret: "gho_refresh_access",
                label: "restart",
            },
            &restarted,
        )
    }

    /// Expires access again and checks a rejected refresh retires for reauth.
    fn rejected_refresh(&self) -> Result<(), Box<dyn Error>> {
        advance(self.clock, self.wall, Duration::from_secs(3_670))?;
        let rejected = self.invoke(None);
        let error = rejected
            .err()
            .ok_or_else(|| std::io::Error::other("a rejected refresh must not release a token"))?;
        let failure =
            error.downcast_ref::<LifecycleFailure<TokenStoreError<E::Error>, OAuthClientError>>();
        require(
            matches!(failure, Some(LifecycleFailure::ReauthenticationRequired)),
            "a rejected refresh must report reauthentication required",
        )?;
        self.require_status(
            StoredStatus::Versioned(CredentialStatus::NeedsDeviceFlow),
            "reauthentication",
        )
    }

    /// Runs one interactive reauthentication and checks the new pair commits.
    fn complete_reauthentication(
        &self,
        refreshed: &IssuedUserToken,
    ) -> Result<IssuedUserToken, Box<dyn Error>> {
        let prompts = Cell::new(0_u32);
        let present = |_prompt: &DeviceLoginPrompt| {
            prompts.set(prompts.get().saturating_add(1));
        };
        let reauthenticated = self.invoke(Some(&present))?;
        require(
            prompts.get() == 1,
            "reauthentication must present one device-login prompt",
        )?;
        self.require_step(
            StepExpectation::Reauthenticate {
                previous: refreshed.generation,
            },
            &reauthenticated,
        )?;
        self.verify_ciphertext(&["gho_reauth_access", "ghr_reauth_refresh"])?;
        Ok(reauthenticated)
    }

    /// Validates the reauthenticated credential from a fresh process.
    fn verify_reauthentication(
        &self,
        reauthenticated: &IssuedUserToken,
    ) -> Result<(), Box<dyn Error>> {
        let validated = self.step(10)?;
        self.require_step(
            StepExpectation::Restart {
                expected: reauthenticated.generation,
                secret: "gho_reauth_access",
                label: "post-reauthentication validation",
            },
            &validated,
        )
    }

    /// Checks the stored ciphertext stays opaque for the listed secrets.
    fn verify_ciphertext(&self, secrets: &[&str]) -> Result<(), Box<dyn Error>> {
        require_ciphertext_opaque(self.root, secrets)
    }
}

/// Runs login, expiry, refresh, restart, and reauthentication over loopback.
///
/// # Errors
///
/// Returns the first adapter, storage, or assertion failure with a diagnostic
/// that never includes a credential value.
pub fn run_workflow<E>(encryptor: &E) -> Result<(), Box<dyn Error>>
where
    E: CredentialEncryptor + Clone + Send + Sync + 'static,
{
    let directory = tempfile::tempdir()?;
    let root = Utf8Path::from_path(directory.path())
        .ok_or_else(|| std::io::Error::other("temporary path was not UTF-8"))?;
    let server = RecordingServer::start(scripted_responses())?;
    let clock = ScriptedClock::new();
    let wall = ScriptedWall::new();
    let request = LifecycleRequest {
        client_id: Some(ClientId::new(CLIENT_ID)),
        scopes: vec!["repo".to_owned()],
    };
    let workflow = Workflow {
        root,
        encryptor,
        server: &server,
        clock: &clock,
        wall: &wall,
        request: &request,
    };
    let login = workflow.login()?;
    let refreshed = workflow.refresh(&login)?;
    workflow.restart(&refreshed)?;
    workflow.rejected_refresh()?;
    let reauthenticated = workflow.complete_reauthentication(&refreshed)?;
    workflow.verify_reauthentication(&reauthenticated)?;
    let requests = server.requests();
    require_requests(&requests)?;
    Ok(())
}
