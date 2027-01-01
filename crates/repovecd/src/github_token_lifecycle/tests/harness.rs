//! Harness and builders shared by the lifecycle operation tests.
//!
//! It wires fake adapters, witnesses, clocks, and request fixtures together.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

use repovec_core::github_oauth::{
    AccessToken,
    ClientId,
    IssuedCredential,
    lifecycle::{
        CredentialGeneration,
        CredentialLifetime,
        CredentialMetadata,
        CredentialStatus,
        RefreshToken,
        UnixSeconds,
    },
};

use super::{
    super::{
        EnsureMode,
        IssuedUserToken,
        LifecycleRequest,
        LifecycleRuntime,
        NeverCancelled,
        WitnessRegistry,
        run_credential_lifecycle,
        session::LoadedCredential,
    },
    fakes::{
        CountingGenerations,
        Failure,
        FakeDeviceApi,
        FakeHttp,
        FakeSession,
        NoSleep,
        TestClock,
        TestWall,
    },
};

/// Builds an issued credential, carrying a refresh token when asked.
pub(crate) fn issued_credential(secret: &str, refresh: bool) -> IssuedCredential {
    IssuedCredential {
        access_token: AccessToken::new(secret, ["repo"]),
        refresh_token: refresh.then(|| RefreshToken::new("ghr_refresh")),
        lifetime: CredentialLifetime {
            access: Some(Duration::from_secs(60)),
            refresh: refresh.then(|| Duration::from_secs(600)),
        },
    }
}

/// Builds an issued credential with a refresh token.
pub(crate) fn issued_with_refresh(secret: &str) -> IssuedCredential {
    issued_credential(secret, true)
}

/// Builds an issued credential without a refresh token.
pub(crate) fn issued(secret: &str) -> IssuedCredential { issued_credential(secret, false) }

/// Builds metadata for a credential issued at `issued_at`.
pub(crate) fn metadata(generation: u128, issued_at: i64, refresh: bool) -> CredentialMetadata {
    CredentialMetadata::new(
        CredentialGeneration::from_u128(generation),
        UnixSeconds::new(issued_at),
        CredentialLifetime {
            access: Some(Duration::from_secs(60)),
            refresh: refresh.then(|| Duration::from_secs(600)),
        },
        refresh,
    )
}

/// Builds a ready record.
pub(crate) fn ready(
    credential: IssuedCredential,
    metadata: CredentialMetadata,
) -> LoadedCredential {
    LoadedCredential::Versioned {
        status: CredentialStatus::Ready,
        credential,
        metadata,
    }
}

/// The harness bundling every fake adapter.
pub(crate) struct Harness {
    /// Durable session.
    pub(crate) session: FakeSession,
    /// HTTP boundary.
    pub(crate) http: FakeHttp,
    /// Device-flow adapter.
    pub(crate) device: FakeDeviceApi,
    /// Monotonic clock.
    pub(crate) clock: TestClock,
    /// Wall clock.
    pub(crate) wall: TestWall,
    /// Generation source.
    pub(crate) generations: CountingGenerations,
    /// Witness registry.
    pub(crate) witnesses: WitnessRegistry,
    /// Cancellation source.
    pub(crate) cancellation: NeverCancelled,
    /// Sleeper.
    pub(crate) sleeper: NoSleep,
}

impl Harness {
    /// Builds a harness over one durable record at wall time `now`.
    pub(crate) fn new(state: LoadedCredential, now: i64) -> Self {
        let session = FakeSession::new(state);
        let http = FakeHttp::new(session.status_handle());
        Self {
            session,
            http,
            device: FakeDeviceApi {
                requests: Cell::new(0),
                polls: Cell::new(0),
            },
            clock: TestClock {
                now: std::sync::Mutex::new(Instant::now()),
            },
            wall: TestWall {
                now: Cell::new(UnixSeconds::new(now)),
                failing: false,
            },
            generations: CountingGenerations {
                next: Cell::new(1_000),
                failing: false,
            },
            witnesses: WitnessRegistry::new(),
            cancellation: NeverCancelled,
            sleeper: NoSleep,
        }
    }

    /// Returns a runtime borrowing the fake adapters.
    pub(crate) fn runtime(&self) -> LifecycleRuntime<'_, FakeHttp, FakeDeviceApi, NoSleep> {
        self.runtime_with_witnesses(&self.witnesses)
    }

    /// Returns a runtime using an independent witness registry.
    pub(crate) fn runtime_with_witnesses<'a>(
        &'a self,
        witnesses: &'a WitnessRegistry,
    ) -> LifecycleRuntime<'a, FakeHttp, FakeDeviceApi, NoSleep> {
        LifecycleRuntime {
            http: &self.http,
            device_api: &self.device,
            sleeper: &self.sleeper,
            clock: &self.clock,
            wall: &self.wall,
            generations: &self.generations,
            witnesses,
            cancellation: &self.cancellation,
        }
    }

    /// Runs one non-interactive invocation.
    pub(crate) fn run(&self) -> Result<IssuedUserToken, Failure> {
        self.run_mode(&EnsureMode::NonInteractive)
    }

    /// Runs one invocation in the supplied mode.
    pub(crate) fn run_mode(&self, mode: &EnsureMode<'_>) -> Result<IssuedUserToken, Failure> {
        self.run_request(mode, Some(ClientId::new("client")))
    }

    /// Runs one invocation with the supplied client identifier.
    pub(crate) fn run_request(
        &self,
        mode: &EnsureMode<'_>,
        client_id: Option<ClientId>,
    ) -> Result<IssuedUserToken, Failure> {
        let request = LifecycleRequest {
            client_id,
            scopes: vec!["repo".to_owned()],
        };
        run_credential_lifecycle(&self.runtime(), &self.session, &request, mode)
    }

    /// Makes the next generation allocation fail.
    pub(crate) fn fail_generation(&mut self) { self.generations.failing = true; }

    /// Makes the next wall-clock read fail.
    pub(crate) fn fail_wall(&mut self) { self.wall.failing = true; }
}
