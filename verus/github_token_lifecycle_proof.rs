//! Decision and release theorems for the token lifecycle model.
//!
//! These lemmas relate the independent decision relation to its executable
//! shape, prove the release guard and rejection-report properties, and model
//! the checked deadline arithmetic used by the production kernel. Durable
//! commit and output-history theorems live in the history proof module.

use vstd::prelude::*;
use super::github_token_lifecycle_history::*;
use super::github_token_lifecycle_model::*;

verus! {

/// The initial empty store satisfies the release invariant.
pub proof fn empty_store_establishes_invariant()
    ensures release_invariant(Store {
        view: CredentialView {
            status: Status::Empty,
            access_deadline: None,
            refresh_deadline: None,
            has_refresh: false,
        },
        generation: 0,
        retired: Seq::empty(),
        used: Seq::empty(),
    }),
{
}

/// A decoded ready record with a fresh issued generation satisfies the
/// release and generation invariants.
pub proof fn decoded_store_establishes_invariant(store: Store)
    requires
        store.generation != 0,
        !retired_contains(store.retired, store.generation),
        used_contains(store.used, store.generation),
        forall|index: int| 0 <= index < store.retired.len()
            ==> used_contains(store.used, #[trigger] store.retired[index]),
    ensures
        release_invariant(store),
        generation_invariant(store),
{
}

/// The device-flow relation matches its total decision function.
pub proof fn device_flow_decision_matches_value(
    prompting: Prompting,
    client_configured: bool,
    decision: Decision,
)
    ensures
        device_flow_decision(prompting, client_configured, decision) <==> decision
            == device_flow_decision_value(prompting, client_configured),
{
    match prompting {
        Prompting::Interactive => {
            if client_configured {
                assert(device_flow_decision_value(prompting, client_configured)
                    == Decision::BeginDeviceFlow);
            } else {
                assert(device_flow_decision_value(prompting, client_configured)
                    == Decision::ConfigurationRequired);
            }
        },
        Prompting::NonInteractive => {
            assert(device_flow_decision_value(prompting, client_configured)
                == Decision::ReauthenticationRequired);
        },
    }
}

/// The rejected branch relation matches its total decision function.
pub proof fn rejected_decision_matches_value(
    view: CredentialView,
    obs: Obs,
    decision: Decision,
)
    ensures
        rejected_decision(view, obs, decision) <==> decision
            == rejected_decision_value(view, obs),
{
    if refresh_usable(view, obs.now) {
        if obs.client_configured {
            assert(rejected_decision_value(view, obs) == Decision::Refresh);
        } else {
            assert(rejected_decision_value(view, obs) == Decision::InvalidateRejected);
        }
    } else if !obs.client_configured && is_interactive(obs.prompting) {
        assert(rejected_decision_value(view, obs) == Decision::InvalidateRejected);
    } else {
        device_flow_decision_matches_value(
            obs.prompting,
            obs.client_configured,
            decision,
        );
        assert(rejected_decision_value(view, obs)
            == device_flow_decision_value(obs.prompting, obs.client_configured));
    }
}

/// The recovery branch relation matches its total decision function.
pub proof fn recovery_decision_matches_value(
    view: CredentialView,
    obs: Obs,
    decision: Decision,
)
    ensures
        recovery_decision(view, obs, decision) <==> decision
            == recovery_decision_value(view, obs),
{
    if refresh_usable(view, obs.now) {
        if obs.client_configured {
            assert(recovery_decision_value(view, obs) == Decision::Refresh);
        } else {
            assert(recovery_decision_value(view, obs) == Decision::ConfigurationRequired);
        }
    } else {
        device_flow_decision_matches_value(
            obs.prompting,
            obs.client_configured,
            decision,
        );
        assert(recovery_decision_value(view, obs)
            == device_flow_decision_value(obs.prompting, obs.client_configured));
    }
}

/// The independent relation accepts exactly the production-shaped decision.
pub proof fn allowed_decision_iff_spec(view: CredentialView, obs: Obs, decision: Decision)
    ensures allowed_decision(view, obs, decision) <==> decision == spec_decision(view, obs),
{
    if !is_ready(view.status) {
        device_flow_decision_matches_value(
            obs.prompting,
            obs.client_configured,
            decision,
        );
    } else if !obs.clock_consistent {
        assert(spec_decision(view, obs) == Decision::FailClosed);
    } else {
        match obs.validation {
            Validation::Transient => {
                assert(spec_decision(view, obs) == Decision::Retryable);
            },
            Validation::Rejected => {
                rejected_decision_matches_value(view, obs, decision);
            },
            _ => {
                if access_expired(view, obs.now) {
                    recovery_decision_matches_value(view, obs, decision);
                } else if is_releasable(obs) {
                    assert(spec_decision(view, obs) == Decision::Use);
                } else {
                    assert(spec_decision(view, obs) == Decision::Validate);
                }
            },
        }
    }
}

/// Every view and observation admits exactly one decision.
pub proof fn allowed_decision_is_unique(
    view: CredentialView,
    obs: Obs,
    first: Decision,
    second: Decision,
)
    requires
        allowed_decision(view, obs, first),
        allowed_decision(view, obs, second),
    ensures first == second,
{
    allowed_decision_iff_spec(view, obs, first);
    allowed_decision_iff_spec(view, obs, second);
}

/// A `Use` decision releases only the current, usable, unrejected credential.
pub proof fn use_is_safe(store: Store, obs: Obs)
    requires
        allowed_decision(store.view, obs, Decision::Use),
        release_invariant(store),
    ensures
        release_guard(store, obs),
        !retired_contains(store.retired, store.generation),
{
    match store.view.access_deadline {
        Some(deadline) => assert(obs.now < deadline),
        None => {},
    }
    match obs.validation {
        Validation::Accepted => {},
        Validation::NotAttempted => {
            assert(is_releasable(obs));
            assert(obs.witnessed);
        },
        Validation::Rejected => assert(false),
        Validation::Transient => assert(false),
    }
    assert(is_ready(store.view.status));
}

/// A stale rejection naming another generation cannot change the store.
pub proof fn stale_rejection_preserves_store(pre: Store, reported: nat)
    requires reported != pre.generation,
    ensures
        apply_rejection(pre, reported).view.status == pre.view.status,
        apply_rejection(pre, reported).generation == pre.generation,
        apply_rejection(pre, reported).retired == pre.retired,
        apply_rejection(pre, reported).used == pre.used,
{
}

/// A rejection naming the ready generation retires exactly that generation.
pub proof fn matching_rejection_retires(pre: Store, reported: nat)
    requires
        is_ready(pre.view.status),
        reported == pre.generation,
    ensures
        is_retired_status(apply_rejection(pre, reported).view.status),
        apply_rejection(pre, reported).generation == pre.generation,
        apply_rejection(pre, reported).retired == pre.retired.push(pre.generation),
        apply_rejection(pre, reported).used == pre.used,
{
}

/// Rotating a rejected generation keeps the applied record unreleasable.
///
/// The production commit sets the access lifetime to zero, so every
/// clock-consistent observation is at or past the access deadline. The model
/// encodes that already-reached deadline as instant zero. No decision can
/// select `Use` for the newly rotated record, even after an accepted
/// validation; a failed invalidation may leave the old record intact.
pub proof fn invalidation_blocks_release(
    pre: Store,
    generation: nat,
    post: Store,
    obs: Obs,
)
    requires commit_allowed(
        pre,
        Commit::Applied(Intent::InvalidateRejected(generation)),
        post,
    ),
    ensures !allowed_decision(post.view, obs, Decision::Use),
{
    assert(post.view.access_deadline == Some(0));
    assert(is_ready(post.view.status));
    if !obs.clock_consistent {
        assert(!allowed_decision(post.view, obs, Decision::Use));
    } else {
        match obs.validation {
            Validation::Transient => {
                assert(!allowed_decision(post.view, obs, Decision::Use));
            },
            Validation::Rejected => {
                assert(!rejected_decision(post.view, obs, Decision::Use));
                assert(!allowed_decision(post.view, obs, Decision::Use));
            },
            _ => {
                assert(deadline_reached(post.view.access_deadline, obs.now));
                assert(access_expired(post.view, obs.now));
                assert(!recovery_decision(post.view, obs, Decision::Use));
                assert(!allowed_decision(post.view, obs, Decision::Use));
            },
        }
    }
}

/// Checked deadline arithmetic including the Rust duration conversion.
///
/// The production kernel converts `duration.as_secs()` to `i64` and then
/// performs checked `i64` addition. `maximum` and `minimum` model the `i64`
/// bounds. A duration whose seconds exceed `maximum` fails the conversion;
/// otherwise the sum must remain within the representable range.
pub open spec fn checked_deadline(
    issued_at: int,
    lifetime_seconds: nat,
    minimum: int,
    maximum: int,
) -> Option<int> {
    let sum: int = issued_at + (lifetime_seconds as int);
    if (lifetime_seconds as int) > maximum {
        None
    } else if sum > maximum || sum < minimum {
        None
    } else {
        Some(sum)
    }
}

/// The checked deadline equals mathematical addition exactly when defined.
pub proof fn checked_deadline_refines_math(
    issued_at: int,
    lifetime_seconds: nat,
    minimum: int,
    maximum: int,
)
    requires
        minimum <= issued_at <= maximum,
        maximum >= 0,
    ensures
        checked_deadline(issued_at, lifetime_seconds, minimum, maximum)
            matches Some(value) ==> value == issued_at + (lifetime_seconds as int),
        checked_deadline(issued_at, lifetime_seconds, minimum, maximum) is None
            <==> ((lifetime_seconds as int) > maximum
                || issued_at + (lifetime_seconds as int) > maximum
                || issued_at + (lifetime_seconds as int) < minimum),
{
}

/// A duration above the `i64` maximum is rejected before addition.
pub proof fn checked_deadline_rejects_oversized_duration(
    issued_at: int,
    lifetime_seconds: nat,
    minimum: int,
    maximum: int,
)
    requires
        (lifetime_seconds as int) > maximum,
        maximum >= 0,
    ensures checked_deadline(issued_at, lifetime_seconds, minimum, maximum) is None,
{
}

} // verus!
