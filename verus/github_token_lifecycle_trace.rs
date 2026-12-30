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
    /// Observe, validate, report, or fail closed without writing.
    Passive,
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

/// Contract for a direct-use event.
pub open spec fn step_direct_use(
    obs: Obs,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    allowed_decision(pre.store.view, obs, Decision::Use)
        && same_world(pre, post)
        && output == Output::Use(pre.store.generation, pre.pair.access)
}

/// Contract for a passive observation or validation event.
pub open spec fn step_passive(
    obs: Obs,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    same_world(pre, post) && output == Output::None && (
        allowed_decision(pre.store.view, obs, Decision::Validate)
        || allowed_decision(pre.store.view, obs, Decision::Retryable)
        || allowed_decision(pre.store.view, obs, Decision::FailClosed)
        || allowed_decision(pre.store.view, obs, Decision::ConfigurationRequired)
        || allowed_decision(pre.store.view, obs, Decision::ReauthenticationRequired)
    )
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
        && output == Output::None
}

/// Contract for retiring a ready or refreshing generation.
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
        && output == Output::None
}

/// Returns whether a replacement pair is consistent with its Ready view.
pub open spec fn replacement_pair_matches(pair: Pair, post: World) -> bool {
    pair.access != 0
        && same_pair(post.pair, pair)
        && (post.store.view.has_refresh <==> pair.refresh != 0)
}

/// Contract for committing a replacement credential pair as Ready.
///
/// A failed commit may leave the old complete record or the complete new
/// record, but always emits nothing. A successful commit emits the new pair
/// only when the post-commit freshness check passes.
pub open spec fn step_replacement(
    obs: Obs,
    pair: Pair,
    generation: nat,
    commit: Commit,
    pre: World,
    post: World,
    output: Output,
) -> bool {
    !is_ready(pre.store.view.status) && (
        if commit_is(commit, Intent::Ready(generation), true) {
            applies(pre.store, Intent::Ready(generation), post.store)
                && replacement_pair_matches(pair, post)
                && (if obs.clock_consistent
                    && publication_allowed(post.store.view, obs.now)
                {
                    output == Output::Publication(
                        generation,
                        pair.access,
                        pair.refresh,
                    )
                } else {
                    output == Output::None
                })
        } else {
            commit_is(commit, Intent::Ready(generation), false)
                && output == Output::None
                && ((same_world(pre, post))
                    || (applies(pre.store, Intent::Ready(generation), post.store)
                        && replacement_pair_matches(pair, post)))
        }
    )
}

/// Contract for recording a credential rejection.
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
        && output == Output::None
}

/// Contract for reloading after a restart.
pub open spec fn step_restart(pre: World, post: World, output: Output) -> bool {
    commit_allowed(pre.store, Commit::Restart, post.store)
        && same_pair(pre.pair, post.pair)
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
