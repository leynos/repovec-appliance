//! Seam tests for credential acquisition and listing traversal.
//!
//! The traversal takes only an acquired credential and an endpoint, so it has
//! no credential source or store capability. The composition invokes the
//! injected credential source exactly once before traversal and reports a
//! rejection only after an authenticated failure.

use std::{cell::Cell, error::Error, io};

use camino::{Utf8Path, Utf8PathBuf};
use repovec_core::github_oauth::{AccessToken, lifecycle::CredentialGeneration};
use repovec_test_helpers::{
    recording_http::{RecordingServer, ScriptedResponse},
    repository_listing_wire::{Repository, bare_page, envelope_page, repository_json},
};

use super::{
    CredentialError,
    IssuedUserToken,
    LifecycleCategory,
    ListingMode,
    ListingRun,
    RunStatus,
    UserCredentialSource,
    run::traverse_listing,
    run_listing,
};
use crate::github_repository_client::{
    GitHubApiEndpoint,
    GitHubCredential,
    InstallationAccessToken,
    ListingLimits,
};

/// Token used for a pre-acquired installation credential.
const INSTALLATION_TOKEN: &str = "ghs_fake_installation_token";

/// Builds a temporary store root that no test source touches.
fn unused_store_root() -> Result<(tempfile::TempDir, Utf8PathBuf), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let root = Utf8PathBuf::try_from(directory.path().join("store"))?;
    Ok((directory, root))
}

/// Builds a one-page listing server response.
fn one_page_server(body: String) -> Result<RecordingServer, Box<dyn Error>> {
    let server = RecordingServer::start(vec![ScriptedResponse::new(200).with_body(body)])?;
    Ok(server)
}

/// Builds the repository JSON shared by the one-page responses.
fn one_page_repository() -> String {
    repository_json(Repository {
        id: 1,
        owner: "octocat",
        name: "hello-world",
    })
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions are the failure report for a test that propagates fixture setup errors"
)]
fn traversal_uses_only_its_acquired_credential() -> Result<(), Box<dyn Error>> {
    let server = one_page_server(envelope_page(&[one_page_repository()]))?;
    let endpoint =
        GitHubApiEndpoint::new(server.origin()).expect("the loopback origin must be valid");
    let token =
        InstallationAccessToken::new(INSTALLATION_TOKEN).expect("the fake token must be valid");

    let repositories = traverse_listing(
        &endpoint,
        GitHubCredential::Installation(token),
        ListingLimits::defaults(),
    )?;

    assert_eq!(
        repositories.len(),
        1,
        "the single scripted page must produce one repository"
    );
    assert_eq!(
        server.request_count(),
        1,
        "the traversal must make exactly one page request"
    );
    let expected = format!("Bearer {INSTALLATION_TOKEN}");
    let requests = server.requests();
    let authorization = requests
        .first()
        .and_then(|request| request.header("authorization"));
    assert_eq!(
        authorization,
        Some(expected.as_str()),
        "the traversal must present only the credential it was given"
    );
    Ok(())
}

/// A credential source that records every lifecycle and rejection call.
#[derive(Default)]
struct CountingSource {
    /// Calls to [`UserCredentialSource::run_credential_lifecycle`].
    lifecycle_calls: Cell<u32>,
    /// Calls to [`UserCredentialSource::report_rejection`].
    rejection_calls: Cell<u32>,
}

impl UserCredentialSource for CountingSource {
    fn run_credential_lifecycle(
        &self,
        _root: &Utf8Path,
    ) -> Result<IssuedUserToken, CredentialError> {
        self.lifecycle_calls.set(self.lifecycle_calls.get() + 1);
        Ok(IssuedUserToken {
            token: AccessToken::new("gho_fake_user_token", ["repo"]),
            generation: CredentialGeneration::from_u128(9),
        })
    }

    fn report_rejection(
        &self,
        _root: &Utf8Path,
        _generation: CredentialGeneration,
    ) -> Result<(), LifecycleCategory> {
        self.rejection_calls.set(self.rejection_calls.get() + 1);
        Ok(())
    }
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions are the failure report for a test that propagates fixture setup errors"
)]
fn a_user_store_run_acquires_once_and_writes_no_store_itself() -> Result<(), Box<dyn Error>> {
    let server = one_page_server(bare_page(&[one_page_repository()]))?;
    let (_directory, root) = unused_store_root()?;
    let source = CountingSource::default();
    let mut stdin = io::empty();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let endpoint =
        GitHubApiEndpoint::new(server.origin()).expect("the loopback origin must be valid");
    let mut run = ListingRun {
        mode: ListingMode::UserStore { root: root.clone() },
        endpoint,
        limits: ListingLimits::defaults(),
        credential_source: &source,
        stdin: &mut stdin,
        stdout: &mut stdout,
        stderr: &mut stderr,
    };

    let status = run_listing(&mut run);

    assert_eq!(
        status,
        RunStatus::Success,
        "the traversal should succeed with the injected credential"
    );
    assert!(
        !root.exists(),
        "the composition must leave store writes to the injected credential source"
    );
    assert_eq!(
        String::from_utf8(stdout)?,
        "octocat/hello-world\n",
        "the single repository must be written in listing order"
    );
    assert!(
        stderr.is_empty(),
        "a successful run must not emit a diagnostic"
    );
    assert_eq!(
        source.lifecycle_calls.get(),
        1,
        "the composition must acquire exactly one credential"
    );
    assert_eq!(
        source.rejection_calls.get(),
        0,
        "a successful traversal must not report a rejection"
    );
    assert_eq!(
        server.request_count(),
        1,
        "the traversal must make exactly one page request"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions are the failure report for a test that propagates fixture setup errors"
)]
fn a_rejected_listing_reports_the_acquired_generation_once() -> Result<(), Box<dyn Error>> {
    let server = RecordingServer::start(vec![
        ScriptedResponse::new(401).with_body(r#"{"message":"Bad credentials"}"#),
    ])?;
    let source = CountingSource::default();
    let mut stdin = io::empty();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let endpoint =
        GitHubApiEndpoint::new(server.origin()).expect("the loopback origin must be valid");
    let mut run = ListingRun {
        mode: ListingMode::UserStore {
            root: Utf8PathBuf::from("/nonexistent/store/used-only-by-the-injected-source"),
        },
        endpoint,
        limits: ListingLimits::defaults(),
        credential_source: &source,
        stdin: &mut stdin,
        stdout: &mut stdout,
        stderr: &mut stderr,
    };

    let status = run_listing(&mut run);

    assert_eq!(
        status,
        RunStatus::ListingFailure,
        "an authenticated rejection must fail the listing run"
    );
    assert_eq!(
        source.lifecycle_calls.get(),
        1,
        "the composition must acquire exactly one credential"
    );
    assert_eq!(
        source.rejection_calls.get(),
        1,
        "an authentication rejection must be reported exactly once"
    );
    Ok(())
}
