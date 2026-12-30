//! Deterministic coverage of every trace-model state and action.
//!
//! The proptest checks arbitrary histories, while these fixed scenarios record
//! that every state, decision, persistence outcome, rejection report, grant
//! failure, publication check, restart, and coverage label is reachable with
//! no filtering that removes failure paths.

use std::{collections::BTreeSet, time::Duration};

use proptest::prelude::*;

use super::{
    super::{CredentialGeneration, CredentialLifetime, CredentialMetadata, UnixSeconds},
    CommitStage,
    Model,
    Op,
    Persistence,
    ReportTarget,
};

/// Whether a live validation result is accepted.
#[derive(Clone, Copy)]
enum ValidationAcceptance {
    /// The live validation accepted the credential.
    Accepted,
    /// The live validation rejected it or returned a transient failure.
    NotAccepted,
}

/// Prompting permission of one deterministic case.
#[derive(Clone, Copy)]
enum PromptingPermission {
    /// The invocation may prompt.
    Interactive,
    /// The invocation must not prompt.
    NonInteractive,
}

impl PromptingPermission {
    /// Returns whether this permission is interactive.
    const fn is_interactive(self) -> bool { matches!(self, Self::Interactive) }
}

/// External grant outcome of one deterministic case.
#[derive(Clone, Copy)]
enum GrantOutcome {
    /// No grant is returned.
    None,
    /// A grant carries an access credential only.
    AccessOnly,
    /// A grant carries an access and a refresh credential.
    WithRefresh,
}

impl GrantOutcome {
    /// Returns whether the external grant succeeds.
    const fn succeeds(self) -> bool { !matches!(self, Self::None) }

    /// Returns whether the granted credential carries a refresh token.
    const fn has_refresh(self) -> bool { matches!(self, Self::WithRefresh) }
}

/// Whether cancellation or budget refused publication after commit.
#[derive(Clone, Copy)]
enum PostCommit {
    /// Publication is not refused by cancellation or budget.
    Allowed,
    /// Publication is refused after the durable `Ready` commit.
    Refused,
}

/// Defaults for one generated-like Ensure operation.
struct Case {
    /// Wall time offset from the stored credential's issuance time.
    offset: i64,
    /// Validation selector.
    validation: u8,
    /// Outcome of a validation request.
    validation_acceptance: ValidationAcceptance,
    /// Whether a post-commit refusal prevents publication.
    post_commit: PostCommit,
    /// Prompting permission.
    prompting: PromptingPermission,
    /// Client configuration.
    client_configured: bool,
    /// External grant outcome.
    grant: GrantOutcome,
    /// Advertised access lifetime on a grant.
    fresh_lifetime: Option<u64>,
    /// Injected persistence outcome.
    persistence: Persistence,
    /// Commit targeted by a failure.
    failure_stage: CommitStage,
    /// Storage work delay before the post-commit publication check.
    storage_advance: i64,
}

impl Default for Case {
    fn default() -> Self {
        Self {
            offset: 0,
            validation: 0,
            validation_acceptance: ValidationAcceptance::Accepted,
            post_commit: PostCommit::Allowed,
            prompting: PromptingPermission::Interactive,
            client_configured: true,
            grant: GrantOutcome::None,
            fresh_lifetime: None,
            persistence: Persistence::Succeeded,
            failure_stage: CommitStage::Initial,
            storage_advance: 0,
        }
    }
}

impl Case {
    /// Converts the case into an abstract `Ensure` operation.
    fn op(self) -> Op {
        Op::Ensure {
            offset: self.offset,
            validation: self.validation,
            validation_accepted: matches!(
                self.validation_acceptance,
                ValidationAcceptance::Accepted
            ),
            post_commit_refused: matches!(self.post_commit, PostCommit::Refused),
            interactive: self.prompting.is_interactive(),
            client_configured: self.client_configured,
            grant: self.grant.succeeds(),
            grant_refresh: self.grant.has_refresh(),
            fresh_lifetime: self.fresh_lifetime,
            persistence: self.persistence,
            failure_stage: self.failure_stage,
            storage_advance: self.storage_advance,
        }
    }
}

/// Builds a ready metadata value with an expired-soon access token and a
/// still-usable refresh credential.
fn refreshable_metadata() -> CredentialMetadata {
    CredentialMetadata::new(
        CredentialGeneration::from_u128(1),
        UnixSeconds::new(100),
        CredentialLifetime {
            access: Some(Duration::from_secs(60)),
            refresh: Some(Duration::from_secs(600)),
        },
        true,
    )
}

/// Applies every operation, returning the coverage labels reached.
fn drive(model: &mut Model, ops: &[Op]) -> Result<BTreeSet<&'static str>, TestCaseError> {
    for op in ops {
        model.apply(op)?;
    }
    Ok(model.coverage().clone())
}

/// Drives a fresh refreshable model through one case.
fn single_refreshable_coverage(case: Case) -> Result<BTreeSet<&'static str>, TestCaseError> {
    let mut model = Model::new(Some(refreshable_metadata()));
    drive(&mut model, &[case.op()])
}

/// Drives a fresh refreshable model through one operation list.
fn refreshable_coverage(ops: &[Op]) -> Result<BTreeSet<&'static str>, TestCaseError> {
    let mut model = Model::new(Some(refreshable_metadata()));
    drive(&mut model, ops)
}

/// Returns the labels reached from an initially empty model.
fn empty_coverage() -> Result<BTreeSet<&'static str>, TestCaseError> {
    let mut empty = Model::new(None);
    let empty_ops = [
        Case {
            grant: GrantOutcome::WithRefresh,
            fresh_lifetime: Some(3_600),
            ..Case::default()
        }
        .op(),
        Case {
            offset: 100_000,
            client_configured: false,
            ..Case::default()
        }
        .op(),
        Case {
            prompting: PromptingPermission::NonInteractive,
            client_configured: false,
            ..Case::default()
        }
        .op(),
        Case {
            validation: 3,
            ..Case::default()
        }
        .op(),
        Case {
            offset: -1,
            ..Case::default()
        }
        .op(),
    ];
    drive(&mut empty, &empty_ops)
}

/// Returns the labels reached by a full refreshable history.
fn refreshable_history_coverage() -> Result<BTreeSet<&'static str>, TestCaseError> {
    let refreshable_ops = [
        Case::default().op(),
        Case::default().op(),
        Case {
            offset: 100,
            grant: GrantOutcome::AccessOnly,
            fresh_lifetime: Some(3_600),
            persistence: Persistence::FailedOld,
            failure_stage: CommitStage::Publication,
            ..Case::default()
        }
        .op(),
        Op::Restart,
        Case {
            prompting: PromptingPermission::NonInteractive,
            client_configured: false,
            persistence: Persistence::FailedNew,
            ..Case::default()
        }
        .op(),
        Case {
            grant: GrantOutcome::None,
            ..Case::default()
        }
        .op(),
        Op::Restart,
    ];
    refreshable_coverage(&refreshable_ops)
}

/// Returns the labels reached by a rejection report history.
fn report_coverage() -> Result<BTreeSet<&'static str>, TestCaseError> {
    refreshable_coverage(&[
        Op::Report(ReportTarget::Stored),
        Op::Report(ReportTarget::Stored),
        Op::Report(ReportTarget::Other(42)),
    ])
}

/// Returns coverage labels for post-commit refusal and unaccepted validation.
fn round8_coverage() -> Result<BTreeSet<&'static str>, TestCaseError> {
    let mut covered = single_refreshable_coverage(Case {
        offset: 100,
        grant: GrantOutcome::AccessOnly,
        fresh_lifetime: Some(3_600),
        post_commit: PostCommit::Refused,
        ..Case::default()
    })?;
    covered.extend(single_refreshable_coverage(Case {
        validation_acceptance: ValidationAcceptance::NotAccepted,
        ..Case::default()
    })?);
    Ok(covered)
}

/// Returns labels reached by deterministic single-operation cases.
fn single_case_coverage() -> Result<BTreeSet<&'static str>, TestCaseError> {
    let cases = [
        Case {
            validation: 2,
            client_configured: false,
            ..Case::default()
        },
        Case {
            offset: 100,
            grant: GrantOutcome::AccessOnly,
            fresh_lifetime: Some(0),
            ..Case::default()
        },
        Case {
            offset: 100,
            grant: GrantOutcome::AccessOnly,
            fresh_lifetime: Some(60),
            storage_advance: 60,
            ..Case::default()
        },
        Case {
            offset: 100,
            grant: GrantOutcome::AccessOnly,
            fresh_lifetime: Some(3_600),
            persistence: Persistence::FailedOld,
            ..Case::default()
        },
    ];
    let mut covered = BTreeSet::new();
    for case in cases {
        covered.extend(single_refreshable_coverage(case)?);
    }
    Ok(covered)
}

#[test]
fn deterministic_histories_cover_every_state_and_action() -> Result<(), TestCaseError> {
    let mut covered = empty_coverage()?;
    covered.extend(refreshable_history_coverage()?);
    covered.extend(single_case_coverage()?);
    covered.extend(round8_coverage()?);
    covered.extend(report_coverage()?);

    let required = [
        "state:empty",
        "state:ready",
        "state:refreshing",
        "state:needs-device-flow",
        "decision:use",
        "decision:validate",
        "decision:refresh",
        "decision:begin-device-flow",
        "decision:reauthentication-required",
        "decision:invalidate-rejected",
        "decision:configuration-required",
        "decision:retryable",
        "decision:fail-closed",
        "persistence:succeeded",
        "persistence:failed-old",
        "persistence:failed-new",
        "grant:rejected",
        "publication:pre-check-failed",
        "publication:post-check-failed",
        "publication:post-commit-refused",
        "witness:not-recorded",
        "report:retire",
        "report:already-retired",
        "report:superseded",
        "restart",
        "restart:refreshing",
        "witness:recorded",
        "witness:cleared",
        "grant:recorded",
        "grant:with-refresh",
        "grant:without-refresh",
    ];
    for label in required {
        prop_assert!(
            covered.contains(label),
            "deterministic histories must cover {label}; covered={covered:?}",
        );
    }
    Ok(())
}
