//! World and fakes for the token lifecycle behavioural tests.
//!
//! The world keeps the evidence a scenario scripts and the observations its
//! assertions read. Each `when` step builds fresh in-memory adapters from the
//! scripted evidence, so one scenario cannot leak state into the next.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    time::Instant,
};

use repovec_core::github_oauth::{
    ClientId,
    lifecycle::{CredentialGeneration, CredentialStatus, RejectionDecision, UnixSeconds},
};
use repovecd::{
    github_device_flow::DeviceLoginPrompt,
    github_token_lifecycle::{
        EnsureMode,
        HttpError,
        IssuedUserToken,
        LifecycleRequest,
        LifecycleRuntime,
        LoadedCredential,
        NeverCancelled,
        RefreshOutcome,
        ValidationOutcome,
        WitnessRegistry,
        report_rejection,
        run_credential_lifecycle,
    },
};

/// What one run produced.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RunResult {
    /// A released credential with its generation.
    Token {
        /// Access secret.
        token: String,
        /// Released generation.
        generation: u128,
    },
    /// A typed failure category.
    Failure(&'static str),
}

impl RunResult {
    /// Returns whether the run released a token.
    #[must_use]
    pub const fn is_token(&self) -> bool { matches!(self, Self::Token { .. }) }

    /// Returns the failure category, when the run failed.
    #[must_use]
    pub const fn category(&self) -> Option<&'static str> {
        match self {
            Self::Failure(category) => Some(category),
            Self::Token { .. } => None,
        }
    }
}

/// The scripted evidence and observed results of one scenario.
#[derive(Default)]
pub struct World {
    /// Initial durable record.
    initial: Option<LoadedCredential>,
    /// Wall-clock observation for the run.
    wall_now: i64,
    /// Queued validation outcomes.
    validations: VecDeque<Result<ValidationOutcome, HttpError>>,
    /// Queued refresh outcomes.
    refreshes: VecDeque<Result<RefreshOutcome, HttpError>>,
    /// Successful commits allowed before one fails.
    commit_successes: Option<usize>,
    /// Whether the device flow is approved.
    approved: bool,
    /// Whether the invocation may prompt.
    interactive: bool,
    /// Outcome of the run.
    pub result: Option<RunResult>,
    /// Calls the HTTP boundary observed.
    pub calls: Vec<&'static str>,
    /// Statuses committed in order.
    pub commits: Vec<CredentialStatus>,
    /// Prompts presented.
    pub prompts: usize,
    /// Ordered prompt and poll observations from the last run.
    pub observations: Vec<&'static str>,
    /// Final durable status.
    pub final_status: Option<CredentialStatus>,
    /// Device authorizations started.
    pub device_requests: u32,
    /// Final committed generation.
    pub final_generation: Option<u128>,
    /// Whether the witness for generation 8 remains.
    pub witness_present: bool,
    /// Formatted failure text, when one was produced.
    pub failure_text: Option<String>,
    /// Lifecycle log lines captured during the last invocation.
    pub event_log: String,
    /// Generation a consumer is holding, when a scenario scripts one.
    held_generation: Option<u128>,
    /// Sentinel a secret-bearing source error carries, when a scenario scripts
    /// one.
    pub secret_sentinel: Option<&'static str>,
}

impl World {
    /// Scripts a ready record at generation 7 issued at `issued_at`.
    pub fn ready_at(&mut self, generation: u128, issued_at: i64, refresh: bool) {
        self.initial = Some(LoadedCredential::Versioned {
            status: CredentialStatus::Ready,
            credential: issued(refresh),
            metadata: metadata(generation, issued_at, refresh),
        });
    }

    /// Scripts an unfinished refresh at generation 7.
    pub fn refreshing(&mut self) {
        self.initial = Some(LoadedCredential::Versioned {
            status: CredentialStatus::Refreshing,
            credential: issued(true),
            metadata: metadata(7, 100, true),
        });
    }

    /// Sets the wall-clock observation.
    pub const fn at(&mut self, wall_now: i64) { self.wall_now = wall_now; }

    /// Queues one validation outcome.
    pub fn validating(&mut self, outcome: Result<ValidationOutcome, HttpError>) {
        self.validations.push_back(outcome);
    }

    /// Queues one refresh outcome.
    pub fn refreshing_with(&mut self, outcome: Result<RefreshOutcome, HttpError>) {
        self.refreshes.push_back(outcome);
    }

    /// Allows `successes` commits before one fails.
    pub const fn rejecting_commit_after(&mut self, successes: usize) {
        self.commit_successes = Some(successes);
    }

    /// Allows or denies the device flow.
    pub const fn approve(&mut self, approved: bool) { self.approved = approved; }

    /// Runs one lifecycle invocation and records its observations.
    pub fn run(&mut self) {
        let session = FakeSession::new(
            self.initial.clone().unwrap_or(LoadedCredential::Missing),
            self.commit_successes,
        );
        let http = FakeHttp {
            validations: RefCell::new(std::mem::take(&mut self.validations)),
            refreshes: RefCell::new(std::mem::take(&mut self.refreshes)),
            calls: RefCell::new(Vec::new()),
        };
        let events = Rc::new(RefCell::new(Vec::new()));
        let device = FakeDeviceApi {
            approved: self.approved,
            requests: Cell::new(0),
            events: Rc::clone(&events),
        };
        let clock = TestClock {
            now: Instant::now(),
        };
        let wall = TestWall {
            now: Cell::new(UnixSeconds::new(self.wall_now)),
        };
        let generations = CountingGenerations { next: Cell::new(9) };
        let witnesses = WitnessRegistry::new();
        let sleeper = NoSleep;
        let runtime = LifecycleRuntime {
            http: &http,
            device_api: &device,
            sleeper: &sleeper,
            clock: &clock,
            wall: &wall,
            generations: &generations,
            witnesses: &witnesses,
            cancellation: &NeverCancelled,
        };
        let request = LifecycleRequest {
            client_id: Some(ClientId::new("client")),
            scopes: vec!["repo".to_owned()],
        };
        let prompts = Cell::new(0_usize);
        let present = |_prompt: &DeviceLoginPrompt| {
            prompts.set(prompts.get().saturating_add(1));
            events.borrow_mut().push("prompt");
        };
        let mode = if self.interactive {
            EnsureMode::Interactive(&present)
        } else {
            EnsureMode::NonInteractive
        };
        let captured = repovec_test_helpers::capture_logs(|| {
            run_credential_lifecycle(&runtime, &session, &request, &mode)
        });
        let Ok((result, logs)) = captured else {
            self.event_log = String::new();
            self.observations.clear();
            self.result = Some(RunResult::Failure("log_capture_failed"));
            return;
        };
        self.event_log = logs;
        let observed = self.observe_result(result);
        self.calls.clone_from(&http.calls.borrow());
        self.observations.clone_from(&events.borrow());
        self.commits = session.committed_statuses();
        self.prompts = prompts.get();
        self.device_requests = device.requests.get();
        self.final_status = session.status();
        self.final_generation = session.generation();
        self.result = Some(observed);
    }

    /// Maps one lifecycle outcome into the observed result and failure text.
    fn observe_result(&mut self, result: Result<IssuedUserToken, Failure>) -> RunResult {
        match result {
            Ok(IssuedUserToken { token, generation }) => RunResult::Token {
                token: token.secret().to_owned(),
                generation: generation.to_u128(),
            },
            Err(failure) => {
                self.failure_text = Some(failure.to_string());
                RunResult::Failure(category(&failure))
            }
        }
    }

    /// Sets the interactive mode for the next run.
    pub const fn interactive(&mut self) { self.interactive = true; }

    /// Records the generation a consumer is holding.
    pub const fn consumer_holds(&mut self, generation: u128) {
        self.held_generation = Some(generation);
    }

    /// Returns whether the scripted record carries a refresh credential.
    pub const fn has_refresh_credential(&self) -> bool {
        matches!(
            &self.initial,
            Some(LoadedCredential::Versioned { credential, .. })
                if credential.refresh_token.is_some()
        )
    }

    /// Reports a rejection of the generation the scripted consumer holds.
    ///
    /// The stored generation is supplied separately, because the interesting
    /// case is exactly that the run's generation and the stored one differ.
    /// A scenario that did not script a held generation records no rejection,
    /// which its `Then` steps catch.
    pub fn report_held(&mut self, stored: u128) {
        if let Some(held) = self.held_generation {
            self.report(stored, held);
        }
    }

    /// Records the sentinel a secret-bearing failure would expose.
    ///
    /// This arranges the scenario: the sentinel is fixed here so the assertion
    /// can look for the exact value, and a later step formats a failure whose
    /// source contains it.
    pub const fn prime_secret_failure(&mut self) { self.secret_sentinel = Some(SENTINEL_SECRET); }

    /// Formats a storage failure whose source message carries a sentinel.
    ///
    /// The operation's `Display` must drop the source text; if it ever
    /// forwarded it, the diagnostic would contain the sentinel secret.
    pub fn format_secret_bearing_failure(&mut self) {
        let failure = SentinelFailure::Storage(SentinelStoreError);
        self.failure_text = Some(failure.to_string());
    }

    /// Reports a rejection of `reported` against a ready record at `stored`.
    pub fn report(&mut self, stored: u128, reported: u128) {
        self.ready_at(stored, 100, true);
        let session = FakeSession::new(
            self.initial.clone().unwrap_or(LoadedCredential::Missing),
            None,
        );
        let witnesses = WitnessRegistry::new();
        if witnesses
            .mark(CredentialGeneration::from_u128(stored), Instant::now())
            .is_err()
        {
            self.event_log = String::new();
            self.result = Some(RunResult::Failure("witness_registry_unusable"));
            return;
        }
        let captured = repovec_test_helpers::capture_logs(|| {
            report_rejection(
                &session,
                &witnesses,
                CredentialGeneration::from_u128(reported),
                &monotony::StdMonotonicClock,
            )
        });
        let Ok((outcome, logs)) = captured else {
            self.event_log = String::new();
            self.result = Some(RunResult::Failure("log_capture_failed"));
            return;
        };
        self.event_log = logs;
        self.commits = session.committed_statuses();
        self.final_status = session.status();
        self.final_generation = session.generation();
        self.witness_present = witnesses
            .witnessed_at(CredentialGeneration::from_u128(stored))
            .is_ok_and(|witness| witness.is_some());
        self.result = Some(match outcome {
            Ok(RejectionDecision::Retire) => RunResult::Failure("retire"),
            Ok(RejectionDecision::Superseded) => RunResult::Failure("superseded"),
            Ok(RejectionDecision::AlreadyRetired) => RunResult::Failure("already_retired"),
            Err(_) => RunResult::Failure("storage"),
        });
    }
}

mod fakes;
use fakes::{
    CountingGenerations,
    Failure,
    FakeDeviceApi,
    FakeHttp,
    FakeSession,
    NoSleep,
    SENTINEL_SECRET,
    SentinelFailure,
    SentinelStoreError,
    TestClock,
    TestWall,
    category,
    issued,
    metadata,
};
