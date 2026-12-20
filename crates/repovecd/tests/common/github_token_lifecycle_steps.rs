//! Step definitions for the GitHub token lifecycle feature.

use std::time::Duration;

use repovec_core::github_oauth::{
    AccessToken,
    IssuedCredential,
    lifecycle::{CredentialLifetime, CredentialStatus, RefreshToken},
};
use repovecd::github_token_lifecycle::{HttpError, RefreshOutcome, ValidationOutcome};
use rstest_bdd_macros::{given, then, when};

use super::lifecycle_world::{self, World};

#[path = "github_token_lifecycle_secret_steps.rs"]
mod secret_steps;

#[given("a stored expired access token and a usable refresh credential")]
fn an_expired_token_with_refresh(world: &mut World) {
    world.ready_at(7, 100, true);
    world.at(200);
}

#[given("a stored expired access token without a refresh credential")]
fn an_expired_token_without_refresh(world: &mut World) {
    world.ready_at(7, 100, false);
    world.at(200);
}

#[given("the durable credential state records an unfinished refresh")]
fn an_unfinished_refresh(world: &mut World) {
    world.refreshing();
    world.at(200);
}

#[given("GitHub has returned a replacement token pair")]
fn a_returned_replacement(world: &mut World) {
    world.ready_at(7, 100, true);
    world.at(200);
    world.refreshing_with(Ok(refreshed()));
}

#[given("one consumer holds generation 7 of the stored credential")]
fn a_consumer_holds_seven(world: &mut World) { world.consumer_holds(7); }

#[given("another operation has since committed generation 8")]
fn another_operation_committed_eight(world: &mut World) {
    world.ready_at(8, 100, true);
    world.at(120);
}

#[given("a stored access token whose known deadline has been reached")]
fn a_reached_deadline(world: &mut World) {
    world.ready_at(7, 100, true);
    world.at(200);
}

#[given("a stored unexpired credential with no in-process witness")]
fn an_unexpired_unwitnessed_credential(world: &mut World) {
    world.ready_at(7, 100, true);
    world.at(120);
}

#[given("a stored credential that GitHub rejects")]
fn a_rejected_credential(world: &mut World) {
    world.ready_at(7, 100, true);
    world.at(120);
    world.validating(Ok(ValidationOutcome::Rejected));
}

#[given("a usable refresh credential")]
fn a_usable_refresh_credential(world: &mut World) {
    assert!(
        world.has_refresh_credential(),
        "the scripted record must carry a refresh credential for this scenario"
    );
}

#[given("a stored ready credential at generation 8")]
fn a_ready_credential_at_eight(world: &mut World) {
    world.ready_at(8, 100, true);
    world.at(120);
}

#[given("a lifecycle failure whose source carries a sentinel secret")]
fn a_failure_with_a_secret_bearing_source(world: &mut World) { world.prime_secret_failure(); }

#[when("the lifecycle operation receives a successful refresh response")]
fn refresh_succeeds(world: &mut World) {
    world.refreshing_with(Ok(refreshed()));
    world.run();
}

#[when("the lifecycle operation runs interactively")]
fn run_interactively(world: &mut World) {
    world.interactive();
    world.approve(true);
    world.run();
}

#[when("the application restarts and the lifecycle operation runs")]
fn restart_and_run(world: &mut World) {
    world.interactive();
    world.approve(true);
    world.run();
}

#[when("committing the replacement fails")]
fn replacement_commit_fails(world: &mut World) {
    world.rejecting_commit_after(1);
    world.run();
}

#[when("the first consumer reports that generation 7 was rejected")]
fn report_seven(world: &mut World) { world.report_held(8); }

#[when("the consumer reports that generation 8 was rejected")]
fn report_eight(world: &mut World) { world.report(8, 8); }

#[when("the lifecycle operation runs")]
fn run(world: &mut World) { world.run(); }

#[when("the device authorization is denied")]
fn deny_device_authorization(world: &mut World) {
    world.interactive();
    world.approve(false);
    world.run();
}

#[when("identity validation fails transiently")]
fn validation_fails_transiently(world: &mut World) {
    world.validating(Err(HttpError::Uncertain));
    world.run();
}

#[when("the repository-listing command runs in user-store mode")]
fn listing_runs_non_interactively(world: &mut World) {
    // The listing command's user-store source invokes this same operation with
    // `EnsureMode::NonInteractive`; no prompt or device request may occur.
    world.run();
}

/// Asserts the run failed with the expected bounded category.
fn assert_category(world: &World, expected: &'static str, expectation: &str) {
    assert_eq!(
        world
            .result
            .as_ref()
            .and_then(lifecycle_world::RunResult::category),
        Some(expected),
        "{expectation}"
    );
}

#[then("the operation reports reauthentication required")]
fn reauthentication_required(world: &World) {
    assert_category(
        world,
        "reauthentication_required",
        "a retired credential must report reauthentication required",
    );
}

#[then("no device authorization request is sent")]
fn no_device_request_sent(world: &World) {
    assert_eq!(world.device_requests, 0, "no device flow may start");
    assert_eq!(world.prompts, 0, "no prompt may be presented");
    assert!(
        world.calls.iter().all(|call| *call != "validate"),
        "a retired credential must not be validated"
    );
}

#[when("the lifecycle operation runs non-interactively")]
fn run_non_interactively(world: &mut World) {
    world.refreshing_with(Ok(refreshed()));
    world.run();
}

/// Builds the replacement pair the scripted refresh exchange returns.
fn refreshed() -> RefreshOutcome {
    RefreshOutcome::Refreshed(IssuedCredential {
        access_token: AccessToken::new("gho_new", ["repo"]),
        refresh_token: Some(RefreshToken::new("ghr_new")),
        lifetime: CredentialLifetime {
            access: Some(Duration::from_secs(60)),
            refresh: Some(Duration::from_secs(600)),
        },
    })
}

/// Asserts the run released a token, naming the run's failure otherwise.
fn assert_released_a_token(world: &World, expectation: &str) {
    assert!(
        world
            .result
            .as_ref()
            .is_some_and(lifecycle_world::RunResult::is_token),
        "{expectation}, got {:?}",
        world.result
    );
}

#[then("the replacement pair is committed before it is returned")]
fn replacement_committed(world: &World) {
    assert_released_a_token(world, "a refresh should release a token");
    assert_eq!(
        world.commits,
        [CredentialStatus::Refreshing, CredentialStatus::Ready],
        "the intent must be committed before the replacement"
    );
}

#[then("no device authorization is requested")]
fn no_device_authorization(world: &World) {
    assert_eq!(world.device_requests, 0, "no device flow should start");
    assert_eq!(world.prompts, 0, "no prompt should be presented");
}

#[then("one device authorization prompt is presented before polling")]
fn one_prompt(world: &World) {
    assert_eq!(world.prompts, 1, "one prompt should be presented");
    assert_eq!(world.device_requests, 1, "one device flow should start");
    let position = |event| world.observations.iter().position(|item| *item == event);
    let ordered = position("prompt")
        .zip(position("poll"))
        .is_some_and(|(prompt, poll)| prompt < poll);
    assert!(
        ordered,
        "prompt must precede poll: {:?}",
        world.observations
    );
}

#[then("approval commits the new credential before success")]
fn approval_commits(world: &World) {
    assert_released_a_token(world, "an approved flow should release a token");
    assert_eq!(
        world.commits,
        [CredentialStatus::NeedsDeviceFlow, CredentialStatus::Ready],
        "the old record must be retired before the new one is committed"
    );
}

#[then("the old pair is neither returned nor submitted for refresh")]
fn old_pair_not_reused(world: &World) {
    let generation = match &world.result {
        Some(lifecycle_world::RunResult::Token { generation, .. }) => *generation,
        other => panic!("the restarted flow should release a token, got {other:?}"),
    };
    assert_ne!(generation, 7, "the interrupted pair must not be released");
    assert!(
        !world.calls.contains(&"refresh"),
        "the interrupted pair must not be submitted for refresh"
    );
}

#[then("one new device authorization flow is started")]
fn one_device_flow(world: &World) {
    assert_eq!(world.device_requests, 1, "one device flow should start");
}

#[then("the operation returns a storage error without a token")]
fn storage_error(world: &World) {
    assert_category(
        world,
        "storage",
        "a failed replacement commit must be a storage error",
    );
}

#[then("no refresh success event is emitted")]
fn no_refresh_success(world: &World) {
    assert!(
        world.event_log.contains("refresh_started"),
        "the refresh must have started so the capture precondition holds: {}",
        world.event_log
    );
    assert!(
        !world.event_log.contains("refresh_succeeded"),
        "a failed replacement commit must not emit refresh_succeeded: {}",
        world.event_log
    );
    assert_eq!(
        world.commits,
        [CredentialStatus::Refreshing],
        "no ready replacement may be committed, so no success can be emitted"
    );
}

#[then("the stored credential remains ready at generation 8")]
fn stays_ready_at_eight(world: &World) {
    assert_eq!(
        world.final_status,
        Some(CredentialStatus::Ready),
        "a stale rejection must not retire the current credential"
    );
    assert_eq!(
        world.final_generation,
        Some(8),
        "the current generation must be unchanged"
    );
}

#[then("a stale rejection event is emitted")]
fn stale_rejection(world: &World) {
    assert_category(
        world,
        "superseded",
        "the report must be classified as superseded",
    );
    assert!(
        world.event_log.contains("token_rejection_stale"),
        "stale event missing: {}",
        world.event_log
    );
}

#[then("no validation request is sent")]
fn no_validation(world: &World) {
    assert!(
        !world.calls.contains(&"validate"),
        "a known-expired credential must not be validated"
    );
}

#[then("recovery starts with refresh or device authorization")]
fn recovery_started(world: &World) {
    assert!(
        world.calls.contains(&"refresh") || world.device_requests == 1,
        "recovery should refresh or start one device flow"
    );
}

#[then("the operation reports the terminal login failure")]
fn terminal_failure(world: &World) {
    assert_category(world, "terminal", "a denied authorization must be terminal");
}

#[then("the stored credential remains retired")]
fn remains_retired(world: &World) {
    assert_eq!(
        world.final_status,
        Some(CredentialStatus::NeedsDeviceFlow),
        "the credential must stay retired"
    );
}

#[then("the operation returns a retryable error")]
fn retryable(world: &World) {
    assert_category(world, "retryable", "a transient failure must be retryable");
}

#[then("the stored credential is unchanged")]
fn unchanged(world: &World) {
    assert!(
        world.commits.is_empty(),
        "a transient failure must not commit anything"
    );
}

#[then("the stored pair is refreshed")]
fn pair_refreshed(world: &World) {
    assert_eq!(
        world.result,
        Some(lifecycle_world::RunResult::Token {
            token: "gho_new".to_owned(),
            generation: 9,
        }),
        "a rejected pair with refresh must be replaced"
    );
    assert_eq!(
        world.commits,
        [CredentialStatus::Refreshing, CredentialStatus::Ready],
        "the intent must precede the committed replacement"
    );
}

#[then("no device authorization prompt is presented")]
fn no_prompt(world: &World) {
    assert_eq!(world.prompts, 0, "no prompt may be presented");
    assert_eq!(world.device_requests, 0, "no device flow may start");
}

#[then("the stored credential is retired")]
fn retired(world: &World) {
    assert_eq!(
        world.final_status,
        Some(CredentialStatus::NeedsDeviceFlow),
        "a matching rejection must retire the credential"
    );
}

#[then("the in-process witness is cleared")]
fn witness_cleared(world: &World) {
    assert!(
        !world.witness_present,
        "the rejection must clear the in-process witness"
    );
}
