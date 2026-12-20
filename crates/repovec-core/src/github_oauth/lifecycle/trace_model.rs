//! Generated-history test against an independent abstract model.
//!
//! The model keeps its own durable store, retired-generation set, and witness,
//! and applies the consequence of each decision itself. After every step it
//! asserts the safety promises: a credential is released only while it is
//! current and usable, a retired generation is never released again, a stale
//! rejection leaves the store unchanged, a failed publication releases nothing,
//! and a restart from an interrupted refresh requires device authorization.

use proptest::prelude::*;

use super::{
    CredentialGeneration,
    CredentialMetadata,
    properties::{arb_lifetime, arb_metadata},
};

/// One step of an abstract invocation.
#[derive(Clone, Debug)]
enum Op {
    /// Decide with the supplied evidence, then apply the selected consequence.
    Ensure {
        /// Wall time offset from the stored credential's issuance time.
        offset: i64,
        /// Selector for the validation evidence offered to the decision.
        validation: u8,
        /// Whether the invocation may prompt.
        interactive: bool,
        /// Whether an OAuth client identifier is configured.
        client_configured: bool,
        /// Whether an external refresh or device grant succeeds.
        grant: bool,
        /// Access lifetime offered on a successful grant, in seconds.
        fresh_lifetime: Option<u64>,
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
    /// A ready credential with its in-process witness flag.
    Ready {
        /// Persisted metadata.
        metadata: CredentialMetadata,
        /// Whether the model holds a witness for this generation.
        witnessed: bool,
    },
    /// An unfinished refresh for the named generation.
    Refreshing(CredentialGeneration),
    /// A retired credential for the named generation.
    NeedsDeviceFlow(CredentialGeneration),
}

impl Store {
    /// Returns the generation the record currently names, when any.
    fn generation(&self) -> Option<CredentialGeneration> {
        match self {
            Self::Empty => None,
            Self::Ready { metadata, .. } => Some(metadata.generation),
            Self::Refreshing(generation) | Self::NeedsDeviceFlow(generation) => Some(*generation),
        }
    }

    /// Returns the metadata of a ready store, when any.
    fn metadata(&self) -> Option<&CredentialMetadata> {
        match self {
            Self::Ready { metadata, .. } => Some(metadata),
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
            arb_lifetime(),
        )
            .prop_map(
                |(offset, validation, interactive, client_configured, grant, lifetime)| {
                    Op::Ensure {
                        offset,
                        validation,
                        interactive,
                        client_configured,
                        grant,
                        fresh_lifetime: lifetime.map(|duration| duration.as_secs()),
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

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// The safety promises hold over arbitrary thirty-step histories.
    #[test]
    fn safety_holds_over_generated_histories(
        initial in arb_metadata(),
        ops in proptest::collection::vec(arb_op(), 0..30),
    ) {
        let mut model = Model::new(initial);
        for op in ops {
            model.apply(&op)?;
        }
    }
}

#[path = "trace_model_model.rs"]
mod model;

use model::Model;
