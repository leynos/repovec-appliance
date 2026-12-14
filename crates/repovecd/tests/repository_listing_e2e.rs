//! End-to-end tests for the one-shot listing composition.
//!
//! Each test calls the same composition function the runnable example calls,
//! with a loopback endpoint and in-memory streams, so the evidence covers
//! credential acquisition, the real adapter, and output ordering together. No
//! test reaches GitHub, and every credential is a fake.

#![expect(
    clippy::panic_in_result_fn,
    reason = "a shared assertion helper returns Result for its fallible setup but still asserts \
              on the observable outcome; the assertion is the failure report"
)]

#[path = "common/listing_composition.rs"]
mod listing_composition;
#[path = "common/listing_observation.rs"]
mod listing_observation;

use std::io::{self, Write};

use camino::{Utf8Path, Utf8PathBuf};
use listing_composition::{EncryptedUserTokens, store_user_token};
use listing_observation::observe;
use repovec_core::github_oauth::lifecycle::CredentialGeneration;
use repovec_test_helpers::{
    recording_http::{RecordingServer, ScriptedResponse},
    repository_listing_wire::{
        INSTALLATION_TOKEN,
        LinkRelation,
        Repository,
        USER_TOKEN,
        bare_page,
        envelope_page,
        installation_page,
        link_header,
        repository_json,
    },
};
use repovecd::{
    github_repository_client::{GitHubApiEndpoint, ListingLimits},
    github_token_lifecycle::WitnessRegistry,
    repository_listing_command::{
        CredentialError,
        IssuedUserToken,
        LifecycleCategory,
        ListingMode,
        ListingRun,
        MAX_INSTALLATION_TOKEN_BYTES,
        RunStatus,
        UserCredentialSource,
        run_listing,
    },
};
use rstest::rstest;

/// A source whose call would mean installation mode read a user credential.
#[derive(Clone, Copy, Debug)]
pub struct UnusedUserTokens;

impl UserCredentialSource for UnusedUserTokens {
    fn acquire(&self, _root: &Utf8Path) -> Result<IssuedUserToken, CredentialError> {
        Err(CredentialError::UserStore {
            reason: "installation mode must not read the user store".to_owned(),
            category: LifecycleCategory::Configuration,
        })
    }

    fn report_rejection(
        &self,
        _root: &Utf8Path,
        _generation: CredentialGeneration,
    ) -> Result<(), LifecycleCategory> {
        Ok(())
    }
}

/// A writer that refuses every byte past a fixed budget.
#[derive(Debug)]
pub struct ByteBudgetWriter {
    /// Bytes accepted so far.
    pub written: Vec<u8>,
    /// Total bytes the writer will accept.
    budget: usize,
}

impl ByteBudgetWriter {
    /// Creates a writer that accepts exactly `budget` bytes.
    #[must_use]
    pub const fn new(budget: usize) -> Self {
        Self {
            written: Vec::new(),
            budget,
        }
    }
}

impl Write for ByteBudgetWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if self.written.len().saturating_add(buffer.len()) > self.budget {
            return Err(io::Error::other("the stream is closed"));
        }
        self.written.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

#[test]
fn installation_mode_writes_every_observation_after_success() {
    let server = RecordingServer::start(vec![
        ScriptedResponse::new(200)
            .with_body(envelope_page(&[repository_json(Repository {
                id: 7,
                owner: "acme",
                name: "billing",
            })]))
            .with_header(
                "Link",
                &link_header(
                    &format!("{{origin}}{}", installation_page(2)),
                    LinkRelation::Next,
                ),
            ),
        ScriptedResponse::new(200).with_body(envelope_page(&[repository_json(Repository {
            id: 8,
            owner: "acme",
            name: "portal",
        })])),
    ])
    .expect("the scripted server should start");
    let stdin = format!("{INSTALLATION_TOKEN}\n").into_bytes();

    let observed = observe(
        &server,
        ListingMode::InstallationStdin,
        &mut stdin.as_slice(),
        &UnusedUserTokens,
    )
    .expect("the composition fixture should run");

    observed.assert_succeeded("acme/billing\nacme/portal\n");
    assert_eq!(
        server.request_count(),
        2,
        "both pages must be requested exactly once"
    );
    observed.assert_hides(INSTALLATION_TOKEN);
}

#[test]
fn user_store_mode_loads_the_encrypted_credential() {
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let root = Utf8PathBuf::from_path_buf(directory.path().to_path_buf())
        .expect("the temporary path is UTF-8");
    let witnesses = WitnessRegistry::new();
    store_user_token(&root, USER_TOKEN, &witnesses).expect("the token should be stored");
    let server = RecordingServer::start(vec![ScriptedResponse::new(200).with_body(bare_page(&[
        repository_json(Repository {
            id: 1,
            owner: "octocat",
            name: "hello-world",
        }),
    ]))])
    .expect("the scripted server should start");
    let mut stdin = io::empty();

    let observed = observe(
        &server,
        ListingMode::UserStore { root },
        &mut stdin,
        &EncryptedUserTokens::new(&witnesses, None, None, None),
    )
    .expect("the composition fixture should run");

    observed.assert_succeeded("octocat/hello-world\n");
    let requests = server.requests();
    let request = requests
        .first()
        .expect("the page request should be recorded");
    assert_eq!(
        request.header("authorization"),
        Some(format!("Bearer {USER_TOKEN}").as_str()),
        "the credential loaded from the store must be presented"
    );
    assert_eq!(
        request.path(),
        "/user/repos",
        "the user mode must page the documented endpoint"
    );
}

/// A standard-input payload an installation-mode run must refuse.
#[derive(Clone, Copy, Debug)]
enum RefusedInput {
    /// No bytes at all.
    Empty,
    /// One byte past the ceiling, so the token line is not even well formed.
    Oversize,
}

impl RefusedInput {
    /// Returns the bytes the run reads.
    fn bytes(self) -> Vec<u8> {
        match self {
            Self::Empty => Vec::new(),
            Self::Oversize => vec![b'a'; MAX_INSTALLATION_TOKEN_BYTES.saturating_add(1)],
        }
    }

    /// Returns the text the diagnostic must contain for this payload.
    const fn cause(self) -> &'static str {
        match self {
            Self::Empty => "standard input",
            Self::Oversize => "exceeds 16 KiB",
        }
    }
}

#[rstest]
#[case::empty(RefusedInput::Empty)]
#[case::oversize(RefusedInput::Oversize)]
fn installation_input_outside_the_contract_is_refused(#[case] input: RefusedInput) {
    let server = RecordingServer::start(Vec::new()).expect("the scripted server should start");
    let stdin = input.bytes();

    let observed = observe(
        &server,
        ListingMode::InstallationStdin,
        &mut stdin.as_slice(),
        &UnusedUserTokens,
    )
    .expect("the composition fixture should run");

    observed.assert_refused(RunStatus::CredentialFailure, input.cause());
    assert_eq!(
        server.request_count(),
        0,
        "no request may be attempted for {input:?}"
    );
}

#[test]
fn a_late_failure_writes_no_repository_output() {
    let server = RecordingServer::start(vec![
        ScriptedResponse::new(200)
            .with_body(envelope_page(&[repository_json(Repository {
                id: 7,
                owner: "acme",
                name: "billing",
            })]))
            .with_header(
                "Link",
                &link_header(
                    &format!("{{origin}}{}", installation_page(2)),
                    LinkRelation::Next,
                ),
            ),
        ScriptedResponse::new(401),
    ])
    .expect("the scripted server should start");
    let stdin = format!("{INSTALLATION_TOKEN}\n").into_bytes();

    let observed = observe(
        &server,
        ListingMode::InstallationStdin,
        &mut stdin.as_slice(),
        &UnusedUserTokens,
    )
    .expect("the composition fixture should run");

    observed.assert_refused(RunStatus::ListingFailure, "authentication_rejected");
    assert!(
        observed.stderr.contains("fresh installation token"),
        "the diagnostic must state the installation recovery step: {}",
        observed.stderr
    );
    observed.assert_hides(INSTALLATION_TOKEN);
}

#[test]
fn an_output_failure_keeps_the_lines_it_already_wrote() {
    let server = RecordingServer::start(vec![ScriptedResponse::new(200).with_body(envelope_page(
        &[
            repository_json(Repository {
                id: 1,
                owner: "octocat",
                name: "hello-world",
            }),
            repository_json(Repository {
                id: 2,
                owner: "acme",
                name: "service",
            }),
        ],
    ))])
    .expect("the scripted server should start");
    let stdin = format!("{INSTALLATION_TOKEN}\n").into_bytes();
    let mut stdout = ByteBudgetWriter::new("octocat/hello-world\n".len());
    let mut stderr = Vec::new();

    let mut run = ListingRun {
        mode: ListingMode::InstallationStdin,
        endpoint: GitHubApiEndpoint::new(server.origin())
            .expect("a loopback origin should be accepted"),
        limits: ListingLimits::defaults(),
        credential_source: &UnusedUserTokens,
        stdin: &mut stdin.as_slice(),
        stdout: &mut stdout,
        stderr: &mut stderr,
    };

    let status = run_listing(&mut run);
    assert_eq!(
        status,
        RunStatus::OutputFailure,
        "a writer that fails mid-listing must be reported"
    );
    assert_eq!(
        String::from_utf8(stdout.written).expect("the accepted bytes are ASCII"),
        "octocat/hello-world\n",
        "the line written before the failure stays visible"
    );
    let diagnostic = String::from_utf8(stderr).expect("the diagnostic is ASCII");
    assert!(
        diagnostic.contains("could not be written"),
        "the diagnostic must report the failed write: {diagnostic}"
    );
}

/// What a refused user-store run must report and why it sent nothing.
struct RefusalExpectation {
    /// Status the run must report.
    status: RunStatus,
    /// Cause the diagnostic must name.
    cause: &'static str,
    /// Why zero requests must have been sent.
    no_request_reason: &'static str,
}

#[test]
fn a_whitespace_user_credential_fails_before_any_request() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let root = Utf8PathBuf::from_path_buf(directory.path().to_path_buf())
        .expect("the temporary path is UTF-8");
    let witnesses = WitnessRegistry::new();
    store_user_token(&root, "gho_bad token", &witnesses)?;

    assert_user_store_refused_before_any_request(
        &root,
        &witnesses,
        &RefusalExpectation {
            status: RunStatus::ListingFailure,
            cause: "invalid_input",
            no_request_reason: "a credential that cannot be a header value must never be sent",
        },
    )
}

#[test]
fn an_unreadable_user_store_fails_before_any_request() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let root = Utf8PathBuf::from_path_buf(directory.path().join("absent"))
        .expect("the temporary path is UTF-8");

    assert_user_store_refused_before_any_request(
        &root,
        &WitnessRegistry::new(),
        &RefusalExpectation {
            status: RunStatus::CredentialFailure,
            cause: "could not be loaded",
            no_request_reason: "no request may be attempted without a credential",
        },
    )
}

/// Runs a user-store listing from `root` and asserts it is refused, unsent.
///
/// # Errors
///
/// Returns the fixture's construction or decoding failure rather than
/// panicking, so a broken fixture is reported as a failed test.
fn assert_user_store_refused_before_any_request(
    root: &Utf8Path,
    witnesses: &WitnessRegistry,
    expectation: &RefusalExpectation,
) -> Result<(), Box<dyn std::error::Error>> {
    let server = RecordingServer::start(Vec::new())?;
    let mut stdin = io::empty();

    let observed = observe(
        &server,
        ListingMode::UserStore {
            root: root.to_path_buf(),
        },
        &mut stdin,
        &EncryptedUserTokens::new(witnesses, None, None, None),
    )?;

    observed.assert_refused(expectation.status, expectation.cause);
    assert_eq!(
        server.request_count(),
        0,
        "{}",
        expectation.no_request_reason
    );
    Ok(())
}
