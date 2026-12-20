//! Safety theorems and the executable mirror for the token lifecycle model.
//!
//! The theorems quantify over the independent relations in [`super::github_token_lifecycle_model`].
//! `mirror_decide` is the executable mirror of the production kernel's branch
//! structure; its postcondition proves every action it returns is one the
//! relation permits. The remaining lemmas establish initialization,
//! preservation, release safety, retirement permanence, and stale-rejection
//! non-interference.

use vstd::prelude::*;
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
    }),
{
}

/// A decoded ready record with a fresh generation satisfies the invariant.
pub proof fn decoded_store_establishes_invariant(store: Store)
    requires
        store.generation != 0,
        !retired_contains(store.retired, store.generation),
    ensures release_invariant(store),
{
}

/// Every permitted durable transition preserves the release invariant.
pub proof fn commits_preserve_invariant(pre: Store, commit: Commit, post: Store)
    requires
        commit_allowed(pre, commit, post),
        release_invariant(pre),
    ensures release_invariant(post),
{
    match commit {
        Commit::Refreshing => {},
        Commit::NeedsDeviceFlow => {},
        Commit::Ready(generation) => {
            assert(!retired_contains(post.retired, post.generation));
        },
        Commit::InvalidateRejected(_) => {
            assert(!retired_contains(post.retired, post.generation));
        },
        Commit::Restart => {
            assert(!is_refreshing(pre.view.status) ==> (
                post.view.status == pre.view.status
                && is_ready(post.view.status) ==> is_ready(pre.view.status)
            ));
        },
    }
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

/// A generation present in the retired history stays present in it.
pub proof fn push_preserves_membership(retired: Seq<nat>, added: nat, existing: nat)
    requires retired_contains(retired, existing),
    ensures retired_contains(retired.push(added), existing),
{
    broadcast use vstd::seq::group_seq_axioms;

    let index = choose|index: int| 0 <= index < retired.len()
        && #[trigger] retired[index] == existing;
    assert(0 <= index < retired.push(added).len());
    assert(retired.push(added)[index] == existing);
}

/// A pushed generation is itself present in the resulting history.
pub proof fn push_contains_added(retired: Seq<nat>, added: nat)
    ensures retired_contains(retired.push(added), added),
{
    broadcast use vstd::seq::group_seq_axioms;

    let index = retired.len() as int;
    assert(0 <= index < retired.push(added).len());
    assert(retired.push(added)[index] == added);
}

/// Retirement permanence: a retired generation stays retired after any commit.
pub proof fn retirement_is_permanent(pre: Store, commit: Commit, post: Store, generation: nat)
    requires
        commit_allowed(pre, commit, post),
        retired_contains(pre.retired, generation),
    ensures retired_contains(post.retired, generation),
{
    match commit {
        Commit::Refreshing => push_preserves_membership(pre.retired, pre.generation, generation),
        Commit::NeedsDeviceFlow => push_preserves_membership(
            pre.retired,
            pre.generation,
            generation,
        ),
        Commit::Ready(_) => {},
        Commit::InvalidateRejected(_) => {},
        Commit::Restart => {
            if is_refreshing(pre.view.status) {
                push_preserves_membership(pre.retired, pre.generation, generation);
            }
        },
    }
}

/// A stale rejection naming another generation cannot change the store.
pub proof fn stale_rejection_preserves_store(pre: Store, reported: nat)
    requires reported != pre.generation,
    ensures
        apply_rejection(pre, reported).view.status == pre.view.status,
        apply_rejection(pre, reported).generation == pre.generation,
        apply_rejection(pre, reported).retired == pre.retired,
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
{
}

/// Rotating a rejected generation keeps the resulting record unreleasable.
///
/// The production commit sets the access lifetime to zero, so every
/// clock-consistent observation is at or past the access deadline. The model
/// encodes that already-reached deadline as instant zero. No decision can
/// select `Use` for the rotated record, even after an accepting validation.
pub proof fn invalidation_blocks_release(
    pre: Store,
    generation: nat,
    post: Store,
    obs: Obs,
)
    requires
        commit_allowed(pre, Commit::InvalidateRejected(generation), post),
    ensures
        !allowed_decision(post.view, obs, Decision::Use),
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

/// Checked deadline arithmetic refines mathematical addition or fails.
///
/// The production kernel computes `issued_at + lifetime` with checked `i64`
/// addition and returns `InvalidMetadata` when the sum is not representable.
/// For representable inputs the graph below is exactly mathematical addition.
pub open spec fn checked_deadline(
    issued_at: int,
    lifetime: nat,
    maximum: int,
) -> Option<int> {
    if issued_at + lifetime <= maximum {
        Some(issued_at + lifetime)
    } else {
        None
    }
}

/// The checked deadline is mathematical addition whenever it is defined.
pub proof fn checked_deadline_refines_math(issued_at: int, lifetime: nat, maximum: int)
    ensures
        checked_deadline(issued_at, lifetime, maximum) matches Some(value) ==> value
            == issued_at + lifetime,
{
}

/// The executable mirror of the production kernel's decision branches.
///
/// The branch order matches `decide_lifecycle`: the clock check first, then
/// the non-ready states, then `decide_ready`'s transient and rejected arms,
/// then `decide_usable_credential`'s local deadline, release, and validation
/// split. Recovery mirrors `recover`, and both prompting outcomes mirror
/// `prompt_or_reauth`.
pub fn mirror_decide(view: CredentialView, obs: Obs) -> (decision: Decision)
    ensures allowed_decision(view, obs, decision),
{
    let ready = match view.status {
        Status::Ready => true,
        _ => false,
    };
    if !ready {
        // `Empty`, `Refreshing`, and `NeedsDeviceFlow` prompt or report.
        return prompt_or_reauth(obs.prompting);
    }
    // `decide_ready` checks the recorded clock before anything else.
    if !obs.clock_consistent {
        return Decision::FailClosed;
    }
    match obs.validation {
        // A transient failure changes nothing.
        Validation::Transient => Decision::Retryable,
        // An authoritative rejection starts recovery, or invalidates the
        // generation when recovery would need an absent client identifier.
        Validation::Rejected => mirror_rejected(view, obs),
        _ => {
            // A known deadline is applied before any validation request.
            let expired = match view.access_deadline {
                Some(deadline) => obs.now >= deadline,
                None => false,
            };
            if expired {
                mirror_recover(view, obs)
            } else {
                let releasable = match obs.validation {
                    Validation::Accepted => true,
                    _ => obs.witnessed,
                };
                if releasable {
                    Decision::Use
                } else {
                    Decision::Validate
                }
            }
        },
    }
}

/// Mirrors the rejected-validation recovery branch.
fn mirror_rejected(view: CredentialView, obs: Obs) -> (decision: Decision)
    ensures rejected_decision(view, obs, decision),
{
    let usable = view.has_refresh && match view.refresh_deadline {
        Some(deadline) => obs.now < deadline,
        None => true,
    };
    let interactive = match obs.prompting {
        Prompting::Interactive => true,
        _ => false,
    };
    assert(usable == refresh_usable(view, obs.now));
    assert(interactive == is_interactive(obs.prompting));
    if usable {
        if obs.client_configured {
            assert(rejected_decision(view, obs, Decision::Refresh));
            Decision::Refresh
        } else {
            assert(rejected_decision(view, obs, Decision::InvalidateRejected));
            Decision::InvalidateRejected
        }
    } else if !obs.client_configured && interactive {
        assert(rejected_decision(view, obs, Decision::InvalidateRejected));
        Decision::InvalidateRejected
    } else {
        let decision = prompt_or_reauth(obs.prompting);
        assert(prompting_decision(obs.prompting, decision));
        assert(rejected_decision(view, obs, decision));
        decision
    }
}

/// Mirrors the recovery branch: refresh when usable, otherwise prompt.
fn mirror_recover(view: CredentialView, obs: Obs) -> (decision: Decision)
    ensures recovery_decision(view, obs, decision),
{
    let usable = view.has_refresh && match view.refresh_deadline {
        Some(deadline) => obs.now < deadline,
        None => true,
    };
    if usable {
        Decision::Refresh
    } else {
        prompt_or_reauth(obs.prompting)
    }
}

/// Mirrors the prompting branch.
fn prompt_or_reauth(prompting: Prompting) -> (decision: Decision)
    ensures prompting_decision(prompting, decision),
{
    match prompting {
        Prompting::Interactive => Decision::BeginDeviceFlow,
        Prompting::NonInteractive => Decision::ReauthenticationRequired,
    }
}

} // verus!