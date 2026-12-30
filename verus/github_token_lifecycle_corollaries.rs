//! Corollary lemmas over the grant provenance and the replacement relation.
//!
//! These lemmas specialize `step_replacement`, `step_grant`, and the
//! consumed-grant history: publication names one complete pair, a restart
//! keeps provenance, only a grant extends provenance, and a consumed grant
//! cannot authorize a second replacement without a new grant.

use vstd::prelude::*;
use super::github_token_lifecycle_history::*;
use super::github_token_lifecycle_history_proof::*;
use super::github_token_lifecycle_model::*;
use super::github_token_lifecycle_step_proof::consumed_push_contains_current;
use super::github_token_lifecycle_trace::*;

verus! {

/// A restart discards the process witness while keeping grant provenance.
pub proof fn restart_clears_witness(
    pre: World,
    post: World,
    output: Output,
)
    requires step_restart(pre, post, output),
    ensures
        post.witness == 0nat,
        post.granted == pre.granted,
        same_pair(pre.pair, post.pair),
        output == Output::None,
{
}

/// A grant observation records exactly the granted pair and no other effect.
pub proof fn grant_records_pair(pair: Pair, pre: World, post: World, output: Output)
    requires step_grant(pair, pre, post, output),
    ensures
        granted_contains(post.granted, pair),
        post.granted == pre.granted.push(pair),
        same_pair(pre.pair, post.pair),
        post.witness == pre.witness,
        output == Output::None,
{
    seq_pair_push_contains_added(pre.granted, pair);
}

/// Only grant observations extend grant provenance, and every event other than
/// a replacement leaves the consumed-grant history unchanged.
pub proof fn non_grant_preserves_provenance(
    obs: Obs,
    action: Action,
    pre: World,
    post: World,
    output: Output,
)
    requires
        step_valid(obs, action, pre, post, output),
        !matches!(action, Action::Grant(_)),
        !matches!(action, Action::Replacement(_, _, _)),
    ensures
        post.granted == pre.granted,
        post.consumed == pre.consumed,
{
    match action {
        Action::DirectUse => {
            assert(step_direct_use(obs, pre, post, output));
            assert(same_world(pre, post));
        },
        Action::Passive => {
            assert(step_passive(obs, pre, post, output));
            assert(same_world(pre, post));
        },
        Action::AcceptValidation => {
            assert(step_accept_validation(obs, pre, post, output));
            assert(post.consumed == pre.consumed);
        },
        Action::Invalidate(_, _) => {
            assert(post.consumed == pre.consumed);
        },
        Action::RefreshIntent(_) => {
            assert(post.consumed == pre.consumed);
        },
        Action::DeviceRetire(_) => {
            assert(post.consumed == pre.consumed);
        },
        Action::Replacement(_, _, _) => {
            // An applied or failed-new replacement consumes the latest grant;
            // the caller proves provenance only for events that do not commit
            // a new Ready record.
            assert(false);
        },
        Action::Reject(_) => {
            assert(post.consumed == pre.consumed);
        },
        Action::Grant(_) => {
            assert(false);
        },
        Action::Restart => {
            assert(post.consumed == pre.consumed);
        },
    }
}

/// A second replacement is refused without a new grant: each applied or
/// failed-new replacement consumes the latest grant, leaving it unavailable
/// for the next replacement until another `Grant` event extends the history.
///
/// This is the negative control for the earlier model gap in which a retired
/// pair could be re-committed under a fresh generation.
pub proof fn replacement_requires_unconsumed_grant(
    obs: Obs,
    first_pair: Pair,
    second_pair: Pair,
    first_generation: nat,
    second_generation: nat,
    before: World,
    after_first: World,
    after_second: World,
    first_output: Output,
    second_output: Output,
)
    requires
        step_valid(
            obs,
            Action::Replacement(
                first_pair,
                first_generation,
                Commit::Applied(Intent::Ready(first_generation)),
            ),
            before,
            after_first,
            first_output,
        ),
        step_valid(
            obs,
            Action::Replacement(
                second_pair,
                second_generation,
                Commit::Applied(Intent::Ready(second_generation)),
            ),
            after_first,
            after_second,
            second_output,
        ),
    ensures false,
{
    assert(step_replacement(
        obs,
        first_pair,
        first_generation,
        Commit::Applied(Intent::Ready(first_generation)),
        before,
        after_first,
        first_output,
    ));
    assert(after_first.consumed == before.consumed.push(last_grant_index(before.granted)));
    consumed_push_contains_current(after_first.granted, before.consumed);
    assert(after_first.granted == before.granted);
    assert(seq_contains(after_first.consumed, last_grant_index(after_first.granted)));
    assert(!grant_unconsumed(after_first));
    assert(replacement_allowed(after_first, second_pair));
    assert(false);
}

/// A retired Ready generation cannot be re-committed under a fresh
/// generation with its old pair and no intervening grant: the Ready world's
/// grant is already consumed, and retirement/rejection leaves the consumed
/// history unchanged.
pub proof fn retired_pair_requires_new_grant(
    pre: World,
    rejected: World,
    post: World,
    obs: Obs,
    observed: Obs,
    reported: nat,
    generation: nat,
    output: Output,
    replacement_output: Output,
)
    requires
        world_invariant(pre),
        is_ready(pre.store.view.status),
        step_valid(obs, Action::Reject(reported), pre, rejected, output),
        step_valid(
            observed,
            Action::Replacement(
                pre.pair,
                generation,
                Commit::Applied(Intent::Ready(generation)),
            ),
            rejected,
            post,
            replacement_output,
        ),
    ensures false,
{
    assert(step_reject(obs, reported, pre, rejected, output));
    assert(rejected.granted == pre.granted);
    assert(rejected.consumed == pre.consumed);
    assert(pre.store.view.status == Status::Ready);
    assert(granted_current(pre.granted, pre.pair));
    assert(!grant_unconsumed(pre));
    assert(seq_contains(pre.consumed, last_grant_index(pre.granted)));
    assert(seq_contains(rejected.consumed, last_grant_index(rejected.granted)));
    assert(!grant_unconsumed(rejected));
    assert(step_replacement(
        observed,
        pre.pair,
        generation,
        Commit::Applied(Intent::Ready(generation)),
        rejected,
        post,
        replacement_output,
    ));
    assert(replacement_allowed(rejected, pre.pair));
    assert(false);
}

/// Successful publication names one complete matching access/refresh pair.
pub proof fn publication_is_one_complete_pair(
    obs: Obs,
    action: Action,
    pre: World,
    post: World,
    output: Output,
    generation: nat,
    access: nat,
    refresh: nat,
)
    requires
        step_valid(obs, action, pre, post, output),
        output == Output::Publication(generation, access, refresh),
    ensures
        is_ready(post.store.view.status),
        post.store.generation == generation,
        post.pair.access == access,
        post.pair.refresh == refresh,
        access != 0,
        post.store.view.has_refresh <==> refresh != 0,
        obs.clock_consistent,
        publication_allowed(post.store.view, obs.now),
        post.witness == generation,
        granted_contains(post.granted, Pair {
            access,
            refresh,
        }),
        !is_ready(pre.store.view.status),
        post.consumed == pre.consumed.push(last_grant_index(pre.granted)),
{
    match action {
        Action::Replacement(pair, intended, commit) => {
            assert(commit_is(commit, Intent::Ready(intended), true));
            assert(intended == generation);
            assert(pair.access == access);
            assert(pair.refresh == refresh);
            assert(replacement_pair_matches(pair, post));
            assert(granted_current(post.granted, Pair {
                access,
                refresh,
            }));
            granted_current_contains(post.granted, Pair {
                access,
                refresh,
            });
            assert(granted_contains(post.granted, Pair {
                access,
                refresh,
            }));
            assert(applies(pre.store, Intent::Ready(generation), post.store));
        },
        _ => {
            assert(false);
        },
    }
}

} // verus!
