//! Execution of one listing run: acquisition, traversal, output, and failure.
//!
//! The types a caller supplies and inspects live in the parent module; this
//! module owns the sequence that drives them. It records one start event, runs
//! exactly one traversal, writes observations only after that traversal
//! succeeded, and maps every failure to a documented status and a sanitized
//! diagnostic. Each helper has one job, so the failure paths stay readable.

use std::{io, time::Instant};

use repovec_core::repository_listing::{
    RepositoryListing,
    RepositoryListingError,
    RepositorySummary,
};
use tracing::{Span, error, info, info_span};

use super::{
    ListingMode,
    ListingRun,
    PrincipalKind,
    RunFailure,
    RunStatus,
    credential,
    output::{self, write_credential_failure, write_listing_failure, write_observations},
};
use crate::github_repository_client::{
    GitHubApiEndpoint,
    GitHubCredential,
    GitHubRepositoryClient,
    ListingLimits,
};

/// Elapsed time and the span every event of one run is reported under.
pub(super) struct RunContext<'a> {
    /// Span the run's events are parented to.
    pub(super) span: &'a Span,
    /// Instant the run started. Visible to the parent module's tests, which
    /// build a context directly to exercise one helper in isolation.
    pub(super) started: Instant,
}

impl RunContext<'_> {
    /// Returns elapsed whole milliseconds, saturating rather than wrapping.
    pub(super) fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// Runs the credential lifecycle command, one completed traversal, and output.
///
/// Credential acquisition is a named command with external effects, not a
/// read: in `UserStore` mode it may take the writer lease, refresh over the
/// network, validate once against GitHub, migrate a legacy record, invalidate
/// or retire a generation in the encrypted store; presenting a rejected token
/// also reports the rejection. `InstallationStdin` mode only reads the supplied
/// token. `traverse_listing` then receives only the acquired credential and
/// endpoint, so the traversal cannot hold a lease or write the credential
/// store.
///
/// A failed traversal writes nothing to stdout. An output failure can leave a
/// prefix of the observations on stdout, because a stream cannot be rolled
/// back once a line has been written.
pub fn run_listing(run: &mut ListingRun<'_>) -> RunStatus {
    let principal = run.mode.principal();
    let context = RunContext {
        span: &info_span!("repository_listing.run", principal = principal.as_str()),
        started: Instant::now(),
    };
    record_start(&context);
    match attempt(run, &context) {
        Ok(repositories) => write_output(run, &repositories, &context),
        Err(failure) => report_failure(run, principal, &failure, &context),
    }
}

/// Records that one run has started authenticating as its principal.
fn record_start(context: &RunContext<'_>) {
    info!(parent: context.span, "repository listing run started");
}

/// Records a completed run with its accepted record count.
fn record_completion(context: &RunContext<'_>, records: usize) {
    info!(
        parent: context.span,
        records,
        elapsed_ms = context.elapsed_ms(),
        "repository listing run completed"
    );
}

/// Obtains a credential through its command, then runs the separate traversal.
fn attempt(
    run: &mut ListingRun<'_>,
    context: &RunContext<'_>,
) -> Result<Vec<RepositorySummary>, RunFailure> {
    let acquired = credential::obtain_run_credential(&run.mode, run.credential_source, run.stdin)
        .map_err(RunFailure::Credential)?;
    let credential::AcquiredCredential {
        credential,
        generation,
    } = acquired;
    match traverse_listing(&run.endpoint, credential, run.limits) {
        Ok(repositories) => Ok(repositories),
        Err(RepositoryListingError::AuthenticationRejected) => {
            report_rejection(run, generation, context);
            Err(RunFailure::Listing(
                RepositoryListingError::AuthenticationRejected,
            ))
        }
        Err(error) => Err(RunFailure::Listing(error)),
    }
}

/// Reports a rejected user credential before the failure is mapped.
///
/// The rejection report is best-effort, but its failure is not silent: a
/// failed retirement is logged with its bounded category, because the next
/// invocation will still validate the credential and must not be misled by a
/// record that looks fresh.
fn report_rejection(
    run: &ListingRun<'_>,
    reported: Option<repovec_core::github_oauth::lifecycle::CredentialGeneration>,
    context: &RunContext<'_>,
) {
    if let (ListingMode::UserStore { root }, Some(generation)) = (&run.mode, reported)
        && let Err(category) = run.credential_source.report_rejection(root, generation)
    {
        error!(
            parent: context.span,
            category = category.as_str(),
            credential_generation = %generation,
            "reporting a GitHub credential rejection failed",
        );
    }
}

/// Runs the listing traversal with an already-acquired credential.
///
/// This is a pure query over the repository endpoint: it has no credential
/// source, lease, refresh, retirement, or store-write capability. The caller
/// owns reporting a rejection separately after the traversal returns an
/// authentication failure.
pub(super) fn traverse_listing(
    endpoint: &GitHubApiEndpoint,
    credential: GitHubCredential,
    limits: ListingLimits,
) -> Result<Vec<RepositorySummary>, RepositoryListingError> {
    GitHubRepositoryClient::new(endpoint.clone(), credential, limits)?.list_repositories()
}

/// Writes the observations, then records completion, and maps the outcome.
///
/// Completion is recorded only after every observation reached the output
/// stream, so a failed write never leaves a completion event describing a run
/// the operator did not receive.
pub(super) fn write_output(
    run: &mut ListingRun<'_>,
    repositories: &[RepositorySummary],
    context: &RunContext<'_>,
) -> RunStatus {
    match write_observations(run.stdout, repositories) {
        Ok(()) => {
            record_completion(context, repositories.len());
            RunStatus::Success
        }
        Err(failure) => {
            error!(
                parent: context.span,
                category = "output_failure",
                records = repositories.len(),
                elapsed_ms = context.elapsed_ms(),
                "repository listing output failed"
            );
            let written = output::write_output_failure(run.stderr, &failure);
            diagnostic_status(written, RunStatus::OutputFailure)
        }
    }
}

/// Reports a failed run and returns the status it maps to.
fn report_failure(
    run: &mut ListingRun<'_>,
    principal: PrincipalKind,
    failure: &RunFailure,
    context: &RunContext<'_>,
) -> RunStatus {
    error!(
        parent: context.span,
        category = failure.category(),
        elapsed_ms = context.elapsed_ms(),
        "repository listing run failed"
    );
    let written = write_diagnostic(run, principal, failure);
    diagnostic_status(written, failure.status())
}

/// Writes the diagnostic that matches the failure.
fn write_diagnostic(
    run: &mut ListingRun<'_>,
    principal: PrincipalKind,
    failure: &RunFailure,
) -> io::Result<()> {
    match failure {
        RunFailure::Credential(error) => write_credential_failure(run.stderr, error),
        RunFailure::Listing(error) => write_listing_failure(run.stderr, principal, error),
    }
}

/// Maps whether the diagnostic reached its stream to the run status.
///
/// A failed diagnostic write is reported on its own, because the operator no
/// longer has the message that explains the earlier failure.
fn diagnostic_status(written: io::Result<()>, reported: RunStatus) -> RunStatus {
    written.map_or(RunStatus::DiagnosticFailure, |()| reported)
}
