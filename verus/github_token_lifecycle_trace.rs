//! Output-history contract for the token lifecycle model.
//!
//! Each abstract event exposes the decision, the durable transition including
//! failed persistence, and the externally emitted output. Successful releases
//! name a generation and access identity; publications name a generation and a
//! complete access/refresh pair. The contract forbids a failed or incomplete
//! write from emitting a token and forbids mixing identities from two pairs.

use vstd::prelude::*;
use super::github_token_lifecycle_history::*;
use super::github_token_lifecycle_model::*;

verus! {

/// Externally observable output of one lifecycle event.
pub enum Output {
    /// No token was released.
    None,
    /// A direct use released the access identity of a stored generation.
    Use(nat, nat),
    /// A completed login or refresh published a complete credential pair.
    Publication(nat, nat, nat),
}

/// Abstract lifecycle action, including durable intent and completion stages.
pub enum Action {
    /// Release the current stored access token without writing.
    DirectUse,
    /// Observe, request validation, report, or fail closed without writing.
    Passive,
    /// Record an accepted live validation result as the process witness.
    AcceptValidation,
    /// Rotate a rejected generation.
    Invalidate(nat, Commit),
    /// Persist the refresh intent for the current generation.
    RefreshIntent(Commit),
    /// Persist retirement of the current generation.
    DeviceRetire(Commit),
    /// Commit a fresh replacement pair as Ready.
    Replacement(Pair, nat, Commit),
    /// Record a rejection naming a generation.
    Reject(nat),
    /// Observe one external grant and remember its complete pair identity.
    Grant(Pair),
    /// Reload the durable record after a process restart.
    Restart,
}

/// One abstract lifecycle event with its observation, states, and output.
pub struct Event {
    /// Observation offered to the event's decision.
    pub obs: Obs,
    /// Action performed.
    pub action: Action,
    /// World before the event.
    pub pre: World,
    /// World after the event.
    pub post: World,
    /// Externally emitted output.
    pub output: Output,
}

/// Returns whether a commit is the applied or failed form of `intent`.
pub open spec fn commit_is(commit: Commit, intent: Intent, is_applied: bool) -> bool {
    match commit {
        Commit::Applied(actual) => is_applied && actual == intent,
        Commit::Failed(actual) => !is_applied && actual == intent,
        Commit::Restart => false,
    }
}

/// Returns whether a world's process witness agrees with the observation.
pub open spec fn witness_matches(world: World, obs: Obs) -> bool {
    obs.witnessed <==> (world.witness != 0 && world.witness == world.store.generation)
}

/// Returns whether an event records a durable transition of the same store.
///
/// `same_store` holds for a failed write that kept the old record and for a
/// redundant commit that was already applied; both leave the process witness
/// as it was.
pub open spec fn store_changed(pre: World, post: World) -> bool {
    !same_store(pre.store, post.store)
}

/// Contract for a direct-use event.
///
/// A release requires the observation's witness flag to agree with the
/// process witness recorded in the world, so an unattempted validation can
/// release only a generation this process witnessed.
pub open spec fn step_direct_use(
    obs: Obs,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    allowed_decision(pre.store.view, obs, Decision::Use)
        && witness_matches(pre, obs)
        && same_world(pre, post)
        && output == Output::Use(pre.store.generation, pre.pair.access)
}

/// Contract for a passive observation or validation-request event.
///
/// A `Validate` decision only requests live validation; it does not establish
/// an accepted result and therefore records no witness. Other passive
/// decisions also leave the world unchanged.
pub open spec fn step_passive(
    obs: Obs,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    output == Output::None && (
        (allowed_decision(pre.store.view, obs, Decision::Validate)
            && same_world(pre, post))
        || (allowed_decision(pre.store.view, obs, Decision::Retryable)
            && same_world(pre, post))
        || (allowed_decision(pre.store.view, obs, Decision::FailClosed)
            && same_world(pre, post))
        || (allowed_decision(pre.store.view, obs, Decision::ConfigurationRequired)
            && same_world(pre, post))
        || (allowed_decision(pre.store.view, obs, Decision::ReauthenticationRequired)
            && same_world(pre, post))
    )
}

/// Contract for recording an accepted live validation result.
///
/// Only an `Accepted` validation result records the current generation as the
/// process witness; a rejected or transient result never does. The event
/// emits nothing and changes no durable state or grant provenance.
pub open spec fn step_accept_validation(
    obs: Obs,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    obs.validation == Validation::Accepted
        && is_ready(pre.store.view.status)
        && same_store(pre.store, post.store)
        && same_pair(pre.pair, post.pair)
        && post.granted == pre.granted
        && post.consumed == pre.consumed
        && post.witness == record_witness(pre.witness, pre.store.generation)
        && output == Output::None
}

/// Contract for a rejected-generation invalidation event.
pub open spec fn step_invalidate(
    obs: Obs,
    generation: nat,
    commit: Commit,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    allowed_decision(pre.store.view, obs, Decision::InvalidateRejected)
        && (commit_is(commit, Intent::InvalidateRejected(generation), true)
            || commit_is(commit, Intent::InvalidateRejected(generation), false))
        && commit_allowed(pre.store, commit, post.store)
        && same_pair(pre.pair, post.pair)
        && post.granted == pre.granted
        && post.consumed == pre.consumed
        && post.witness == witness_after_invalidate(commit, generation, pre, post)
        && output == Output::None
}

/// Contract for persisting a refresh intent.
pub open spec fn step_refresh_intent(
    obs: Obs,
    commit: Commit,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    allowed_decision(pre.store.view, obs, Decision::Refresh)
        && (commit_is(commit, Intent::Refreshing, true)
            || commit_is(commit, Intent::Refreshing, false))
        && commit_allowed(pre.store, commit, post.store)
        && same_pair(pre.pair, post.pair)
        && post.granted == pre.granted
        && post.consumed == pre.consumed
        && post.witness == pre.witness
        && output == Output::None
}

/// Contract for retiring a ready or refreshing generation.
///
/// A retirement that durably applies clears any existing witness, because the
/// witnessed generation is no longer ready.
pub open spec fn step_device_retire(
    obs: Obs,
    commit: Commit,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    (is_ready(pre.store.view.status) || is_refreshing(pre.store.view.status))
        && (allowed_decision(pre.store.view, obs, Decision::BeginDeviceFlow)
            || allowed_decision(
                pre.store.view,
                obs,
                Decision::ReauthenticationRequired,
            ))
        && (commit_is(commit, Intent::NeedsDeviceFlow, true)
            || commit_is(commit, Intent::NeedsDeviceFlow, false))
        && commit_allowed(pre.store, commit, post.store)
        && same_pair(pre.pair, post.pair)
        && post.granted == pre.granted
        && post.consumed == pre.consumed
        && post.witness == (if applies(pre.store, Intent::NeedsDeviceFlow, post.store)
            && store_changed(pre, post)
        {
            0nat
        } else {
            pre.witness
        })
        && output == Output::None
}

/// Returns whether a replacement pair is consistent with its Ready view and
/// was the most recent external grant; consumption of that grant is enforced
/// separately by `replacement_allowed` and the consumed-history update in
/// `step_replacement`.
pub open spec fn replacement_pair_matches(pair: Pair, world: World) -> bool {
    pair.access != 0
        && same_pair(world.pair, pair)
        && (world.store.view.has_refresh <==> pair.refresh != 0)
        && granted_current(world.granted, pair)
}

/// Contract for committing a replacement credential pair as Ready.
///
/// A failed commit may leave the old complete record or the complete new
/// record, but always emits nothing. A successful commit records the fresh
/// generation as the process witness and emits the new pair only when the
/// post-commit freshness check passes; post-commit cancellation or a budget
/// or clock refusal leaves the committed record and emits nothing.
pub open spec fn step_replacement(
    obs: Obs,
    pair: Pair,
    generation: nat,
    commit: Commit,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    replacement_allowed(pre, pair) && (
        if commit_is(commit, Intent::Ready(generation), true) {
            applies(pre.store, Intent::Ready(generation), post.store)
                && replacement_pair_matches(pair, post)
                && post.granted == pre.granted
                && post.consumed == pre.consumed.push(last_grant_index(pre.granted))
                && (if !obs.post_commit_refused
                    && obs.clock_consistent
                    && publication_allowed(post.store.view, obs.now)
                {
                    output == Output::Publication(
                        generation,
                        pair.access,
                        pair.refresh,
                    ) && post.witness == record_witness(
                        pre.witness,
                        generation,
                    )
                } else {
                    output == Output::None && post.witness == 0nat
                })
        } else {
            commit_is(commit, Intent::Ready(generation), false)
                && output == Output::None
                && post.granted == pre.granted
                && ((same_world(pre, post))
                    || (applies(pre.store, Intent::Ready(generation), post.store)
                        && replacement_pair_matches(pair, post)
                        && post.consumed == pre.consumed.push(last_grant_index(pre.granted))
                        && post.witness == 0nat))
        }
    )
}

/// Contract for recording a credential rejection.
///
/// A rejection that retires the current generation clears any witness.
pub open spec fn step_reject(
    obs: Obs,
    reported: nat,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    obs.validation == Validation::Rejected
        && same_store(post.store, apply_rejection(pre.store, reported))
        && same_pair(pre.pair, post.pair)
        && post.granted == pre.granted
        && post.consumed == pre.consumed
        && post.witness == (if store_changed(pre, post) {
            0nat
        } else {
            pre.witness
        })
        && output == Output::None
}

/// Contract for observing one external grant.
///
/// The grant does not change the durable store or the currently held pair; it
/// extends the grant provenance history with the complete pair so a later
/// replacement can commit and publish exactly that pair. A grant is observed
/// only while recovering from an empty, retired, or unfinished-refresh record,
/// never while a `Ready` record already holds the latest grant. The grant's
/// refresh presence is independent of the recovered record's metadata; the
/// published record is matched to the granted pair by
/// `replacement_pair_matches`. External grant identity is an assumption, not
/// a proved property: `step_grant` accepts any pair offered by the issuer, and
/// the model only enforces that an observed grant is consumed at most once
/// unless a later grant event supplies another pair.
pub open spec fn step_grant(
    pair: Pair,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    pair.access != 0 && same_store(pre.store, post.store)
        && same_pair(pre.pair, post.pair)
        && post.witness == pre.witness
        && post.granted == pre.granted.push(pair)
        && post.consumed == pre.consumed
        && !is_ready(pre.store.view.status)
        && output == Output::None
}

/// Contract for reloading after a restart.
///
/// A restart discards the process witness; grant provenance is an external
/// observation that survives the process.
pub open spec fn step_restart(pre: World, post: World, output: Output) -> bool {
    commit_allowed(pre.store, Commit::Restart, post.store)
        && same_pair(pre.pair, post.pair)
        && post.granted == pre.granted
        && post.consumed == pre.consumed
        && post.witness == 0nat
        && output == Output::None
}

/// The complete transition relation for one abstract event.
pub open spec fn step_valid(
    obs: Obs,
    action: Action,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    match action {
        Action::DirectUse => step_direct_use(obs, pre, post, output),
        Action::Passive => step_passive(obs, pre, post, output),
        Action::AcceptValidation => {
            step_accept_validation(obs, pre, post, output)
        },
        Action::Invalidate(generation, commit) => {
            step_invalidate(obs, generation, commit, pre, post, output)
        },
        Action::RefreshIntent(commit) => {
            step_refresh_intent(obs, commit, pre, post, output)
        },
        Action::DeviceRetire(commit) => {
            step_device_retire(obs, commit, pre, post, output)
        },
        Action::Replacement(pair, generation, commit) => {
            step_replacement(
                obs,
                pair,
                generation,
                commit,
                pre,
                post,
                output,
            )
        },
        Action::Reject(reported) => step_reject(obs, reported, pre, post, output),
        Action::Grant(pair) => step_grant(pair, pre, post, output),
        Action::Restart => step_restart(pre, post, output),
    }
}

/// The safety property of one emitted output relative to its event.
pub open spec fn output_safe(
    obs: Obs,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    match output {
        Output::None => true,
        Output::Use(generation, access) => {
            is_ready(pre.store.view.status)
                && pre.store.generation == generation
                && generation != 0
                && !retired_contains(pre.store.retired, generation)
                && pre.pair.access == access
                && access != 0
                && obs.clock_consistent
                && deadline_ok(pre.store.view.access_deadline, obs.now)
                && allowed_decision(pre.store.view, obs, Decision::Use)
                && same_world(pre, post)
        },
        Output::Publication(generation, access, refresh) => {
            is_ready(post.store.view.status)
                && post.store.generation == generation
                && generation != 0
                && !retired_contains(post.store.retired, generation)
                && post.pair.access == access
                && post.pair.refresh == refresh
                && access != 0
                && (post.store.view.has_refresh <==> refresh != 0)
                && obs.clock_consistent
                && publication_allowed(post.store.view, obs.now)
                && post.witness == generation
                && granted_contains(post.granted, Pair {
                    access,
                    refresh,
                })
                && (is_refreshing(pre.store.view.status)
                    || is_retired_status(pre.store.view.status)
                    || pre.store.view.status == Status::Empty)
        },
    }
}

/// Returns whether the event at `index` is a valid continuation.
pub open spec fn history_entry(init: World, events: Seq<Event>, index: int) -> bool {
    (if index == 0 {
        same_world(events[0].pre, init)
    } else {
        same_world(events[index].pre, events[index - 1].post)
    }) && step_valid(
        events[index].obs,
        events[index].action,
        events[index].pre,
        events[index].post,
        events[index].output,
    )
}

/// Returns whether a finite event sequence is a valid history from `init`.
pub open spec fn history_valid(init: World, events: Seq<Event>) -> bool {
    forall|index: int| 0 <= index < events.len()
        ==> history_entry(init, events, index)
}

} // verus!
