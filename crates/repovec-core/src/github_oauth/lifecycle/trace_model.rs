//! Generated-history test against an independent abstract model.
//!
//! The model keeps its own durable store, retired and issued-generation
//! histories, process-scoped witness flag, external-grant pair provenance, and
//! emitted output. A grant is an external observation: the model enforces that
//! no observed grant is reused for a second publication, and assumes the issuer
//! supplies a fresh pair identity for each new grant event rather than proving
//! external uniqueness. It applies each decision and injects persistence
//! outcomes, including old-or-new records after a failed write. After every
//! step it checks that a credential is released only while current, usable,
//! and witnessed by this process, that every stored access identity came from
//! an observed grant, that a retired generation is never released or reused,
//! that a stale rejection leaves the store unchanged, that failed persistence
//! emits nothing, that a publication follows a post-commit freshness check,
//! and that a restart from an interrupted refresh clears the witness and
//! requires
//! device authorization.

use proptest::prelude::*;

use super::{
    CredentialGeneration,
    CredentialMetadata,
    TimeEvidence,
    properties::{arb_lifetime, arb_metadata},
};

/// Outcome of a durable commit attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Persistence {
    /// The complete new record became durable.
    Succeeded,
    /// The write failed and the old complete record remains visible.
    FailedOld,
    /// The write failed after the new complete record became visible.
    FailedNew,
}

/// Which durable commit a simulated failure targets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CommitStage {
    /// The intent or retirement commit before external work.
    Initial,
    /// The final Ready publication commit after an external grant.
    Publication,
}

/// Output emitted by one abstract operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Emitted {
    /// Nothing was released.
    None,
    /// The current stored access credential was released.
    Use(CredentialGeneration),
    /// A new replacement credential was published.
    Publication(CredentialGeneration),
}

/// One step of an abstract invocation.
#[derive(Clone, Debug)]
enum Op {
    /// Decide with the supplied evidence, then apply the selected consequence.
    Ensure {
        /// Wall time offset from the stored credential's issuance time.
        offset: i64,
        /// Selector for the validation evidence offered to the decision.
        validation: u8,
        /// Whether a live validation performed for a `Validate` decision is
        /// accepted; a non-accepted result records no witness.
        validation_accepted: bool,
        /// Whether cancellation or an exhausted budget refused publication
        /// after a successful `Ready` commit.
        post_commit_refused: bool,
        /// Whether the invocation may prompt.
        interactive: bool,
        /// Whether an OAuth client identifier is configured.
        client_configured: bool,
        /// Whether an external refresh or device grant succeeds.
        grant: bool,
        /// Whether the granted credential carries a refresh token.
        grant_refresh: bool,
        /// Access lifetime offered on a successful grant, in seconds.
        fresh_lifetime: Option<u64>,
        /// Result of the injected durable commit.
        persistence: Persistence,
        /// Commit targeted by an injected persistence failure.
        failure_stage: CommitStage,
        /// Seconds advanced between pre- and post-commit publication checks.
        storage_advance: i64,
    },
    /// Report a generation selected relative to the current store.
    Report(ReportTarget),
    /// Simulate a process restart from the durable record.
    Restart,
}

/// Which generation a rejection report names.
#[derive(Clone, Debug)]
enum ReportTarget {
    /// The generation the store currently records.
    Stored,
    /// The generation immediately preceding the stored one.
    Previous,
    /// A small explicit generation, including unseen and future values.
    Other(u128),
}

/// Abstract persisted store used by the history property.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Store {
    /// No stored record.
    Empty,
    /// A ready credential with its metadata and pair identity.
    Ready(StoredRecord),
    /// An unfinished refresh for the named record.
    Refreshing(StoredRecord),
    /// A retired credential for the named record.
    NeedsDeviceFlow(StoredRecord),
}

/// Complete access/refresh token identity observed from one external grant.
///
/// Pair identities are values chosen by the external issuer and are kept
/// separate from the local generation label, so re-labelling a record under a
/// fresh generation cannot hide which issued pair it carries. A publication
/// may only name the most recent grant, and each grant may be consumed by at
/// most one replacement commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct GrantPair {
    /// Access-token identity; zero marks an absent credential.
    access: u128,
    /// Refresh-token identity; `None` when the credential has no refresh token.
    refresh: Option<u128>,
}

/// The durable record's complete state, including the granted pair it holds.
#[derive(Clone, Debug, Eq, PartialEq)]
struct StoredRecord {
    /// Durable lifecycle status and metadata.
    metadata: CredentialMetadata,
    /// Complete pair identity currently carried by the record.
    pair: GrantPair,
}

/// One store transition together with its generation and grant updates.
struct StoreChange {
    /// Complete intended store to publish.
    intended: Store,
    /// Generation retired by this transition, when any.
    old_retired: Option<CredentialGeneration>,
    /// Fresh generation issued by this transition, when any.
    new_used: Option<CredentialGeneration>,
    /// Pair identity observed from an external grant, when any.
    new_grant: Option<GrantPair>,
    /// Whether this transition consumes the most recent observed grant.
    consumes_grant: bool,
}

/// External grant and persistence inputs for one refresh or device-flow step.
#[derive(Clone, Copy)]
struct GrantPlan {
    /// Wall and validation evidence offered to the publication check.
    time: TimeEvidence,
    /// Whether the external grant succeeds.
    grant: bool,
    /// Whether the granted credential carries a refresh token.
    grant_refresh: bool,
    /// Access lifetime offered on a successful grant, in seconds.
    fresh_lifetime: Option<u64>,
    /// Result of the injected durable commit.
    persistence: Persistence,
    /// Commit targeted by an injected persistence failure.
    failure_stage: CommitStage,
    /// Seconds advanced between pre- and post-commit publication checks.
    storage_advance: i64,
    /// Whether a post-commit cancellation or budget refusal prevented
    /// publication after the durable `Ready` commit.
    post_commit_refused: bool,
}

impl Store {
    /// Returns the generation the record currently names, when any.
    fn generation(&self) -> Option<CredentialGeneration> {
        match self {
            Self::Empty => None,
            Self::Ready(record) => Some(record.metadata.generation),
            Self::Refreshing(record) | Self::NeedsDeviceFlow(record) => {
                Some(record.metadata.generation)
            }
        }
    }

    /// Returns the metadata record, when any.
    fn stored_record(&self) -> Option<&StoredRecord> {
        match self {
            Self::Empty => None,
            Self::Ready(record) | Self::Refreshing(record) | Self::NeedsDeviceFlow(record) => {
                Some(record)
            }
        }
    }

    /// Returns the metadata of a ready store, when any.
    fn metadata(&self) -> Option<&CredentialMetadata> {
        match self {
            Self::Ready(record) => Some(&record.metadata),
            _ => None,
        }
    }
}

/// Generates one abstract operation.
fn arb_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (
            0_i64..200_000,
            0_u8..4,
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
            arb_lifetime(),
            prop_oneof![
                Just(Persistence::Succeeded),
                Just(Persistence::FailedOld),
                Just(Persistence::FailedNew),
            ],
            prop_oneof![Just(CommitStage::Initial), Just(CommitStage::Publication),],
            0_i64..10_000,
        )
            .prop_map(
                |(
                    offset,
                    validation,
                    validation_accepted,
                    post_commit_refused,
                    interactive,
                    client_configured,
                    grant,
                    grant_refresh,
                    lifetime,
                    persistence,
                    failure_stage,
                    storage_advance,
                )| {
                    Op::Ensure {
                        offset,
                        validation,
                        validation_accepted,
                        post_commit_refused,
                        interactive,
                        client_configured,
                        grant,
                        grant_refresh,
                        fresh_lifetime: lifetime.map(|duration| duration.as_secs()),
                        persistence,
                        failure_stage,
                        storage_advance,
                    }
                },
            ),
        prop_oneof![
            Just(Op::Report(ReportTarget::Stored)),
            Just(Op::Report(ReportTarget::Previous)),
            (0_u128..16).prop_map(|value| Op::Report(ReportTarget::Other(value))),
        ],
        Just(Op::Restart),
    ]
}

/// Generates an optional valid initial ready credential with a non-zero label.
fn arb_initial() -> impl Strategy<Value = Option<CredentialMetadata>> {
    proptest::option::of(arb_metadata().prop_map(|mut metadata| {
        if metadata.generation.to_u128() == 0 {
            metadata.generation = CredentialGeneration::from_u128(1);
        }
        metadata
    }))
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, ..ProptestConfig::default() })]

    /// The safety promises hold over arbitrary histories of length 0 to 128.
    #[test]
    fn safety_holds_over_generated_histories(
        initial in arb_initial(),
        ops in proptest::collection::vec(arb_op(), 0..=128),
    ) {
        let mut model = Model::new(initial);
        for op in ops {
            model.apply(&op)?;
        }
    }
}

#[path = "trace_model_checks.rs"]
mod checks;
#[path = "trace_model_coverage.rs"]
mod coverage;
#[path = "trace_model_effects.rs"]
mod effects;
#[path = "trace_model_model.rs"]
mod model;
#[path = "trace_model_retirement.rs"]
mod retirement;

use model::Model;
