//! Event-level invariant and output-safety proofs for the lifecycle trace.
//!
//! This module proves that one abstract event preserves the world invariant
//! and emits only a safe output, including failed persistence emitting
//! nothing and a publication naming one complete access/refresh pair.

use vstd::prelude::*;
use super::github_token_lifecycle_history::*;
use super::github_token_lifecycle_history_proof::*;
use super::github_token_lifecycle_model::*;
use super::github_token_lifecycle_proof::use_is_safe;
use super::github_token_lifecycle_trace::*;

verus! {

/// A direct-use event preserves the world invariant.
pub proof fn direct_use_preserves_invariant(pre: World, post: World)
    requires
        world_invariant(pre),
        same_world(pre, post),
    ensures world_invariant(post),
{
    assert(release_invariant(pre.store));
    assert(generation_invariant(pre.store));
    assert(pair_matches_view(pre));
    assert(pre.store.view.status != Status::Empty
        ==> granted_contains(pre.granted, pre.pair));
    assert(pre.witness != 0
        ==> pre.store.generation == pre.witness);
    assert(pre.store.generation == post.store.generation);
    assert(pre.store.retired == post.store.retired);
    assert(pre.store.used == post.store.used);
    assert(pre.store.view.status == post.store.view.status);
    assert(pre.store.view.access_deadline == post.store.view.access_deadline);
    assert(pre.store.view.refresh_deadline == post.store.view.refresh_deadline);
    assert(pre.store.view.has_refresh == post.store.view.has_refresh);
    assert(post.pair.access == pre.pair.access);
    assert(post.pair.refresh == pre.pair.refresh);
    assert(post.witness == pre.witness);
    assert(post.granted == pre.granted);
}

/// One abstract event preserves the world invariant.
pub proof fn step_preserves_invariant(
    obs: Obs,
    action: Action,
    pre: World,
    post: World,
    output: Output,
)
    requires
        world_invariant(pre),
        step_valid(obs, action, pre, post, output),
    ensures world_invariant(post),
{
    match action {
        Action::DirectUse => {
            assert(step_direct_use(obs, pre, post, output));
            direct_use_preserves_invariant(pre, post);
        },
        Action::Passive => {
            assert(same_world(pre, post));
            assert(world_invariant(post));
        },
        Action::AcceptValidation => {
            assert(obs.validation == Validation::Accepted);
            assert(is_ready(pre.store.view.status));
            assert(same_store(pre.store, post.store));
            assert(same_pair(pre.pair, post.pair));
            assert(post.granted == pre.granted);
            assert(post.witness == record_witness(
                pre.witness,
                pre.store.generation,
            ));
            if post.witness != 0 {
                assert(pre.store.generation != 0);
                assert(post.store.generation == post.witness);
            }
            assert(post.store.view.status != Status::Empty
                ==> granted_contains(post.granted, post.pair));
            assert(world_invariant(post));
        },
        Action::Invalidate(generation, commit) => {
            assert(allowed_decision(
                pre.store.view,
                obs,
                Decision::InvalidateRejected,
            ));
            assert(is_ready(pre.store.view.status));
            if commit_is(commit, Intent::InvalidateRejected(generation), true) {
                assert(applies(
                    pre.store,
                    Intent::InvalidateRejected(generation),
                    post.store,
                ));
                assert(post.store.view.status == Status::Ready);
                assert(post.store.view.has_refresh == pre.store.view.has_refresh);
                assert(same_pair(pre.pair, post.pair));
                assert(pair_matches_view(post));
            } else {
                assert(commit_is(
                    commit,
                    Intent::InvalidateRejected(generation),
                    false,
                ));
                if same_store(pre.store, post.store) {
                    assert(same_pair(pre.pair, post.pair));
                    assert(pair_matches_view(post));
                } else {
                    assert(applies(
                        pre.store,
                        Intent::InvalidateRejected(generation),
                        post.store,
                    ));
                    assert(post.store.view.status == Status::Ready);
                    assert(post.store.view.has_refresh
                        == pre.store.view.has_refresh);
                    assert(same_pair(pre.pair, post.pair));
                    assert(pair_matches_view(post));
                }
            }
            commits_preserve_invariant(pre.store, commit, post.store);
            assert(post.granted == pre.granted);
            assert(post.witness == witness_after_invalidate(
                commit,
                generation,
                pre,
                post,
            ));
            assert(post.store.view.status != Status::Empty
                ==> granted_contains(post.granted, post.pair));
            assert(post.witness != 0
                ==> post.store.generation == post.witness);
            assert(world_invariant(post));
        },
        Action::RefreshIntent(commit) => {
            assert(is_ready(pre.store.view.status));
            if commit_is(commit, Intent::Refreshing, true) {
                assert(applies(pre.store, Intent::Refreshing, post.store));
                assert(post.store.view.status == Status::Refreshing);
                assert(post.store.view.has_refresh == pre.store.view.has_refresh);
                assert(same_pair(pre.pair, post.pair));
                assert(pair_matches_view(post));
            } else {
                if same_store(pre.store, post.store) {
                    assert(same_pair(pre.pair, post.pair));
                    assert(pair_matches_view(post));
                } else {
                    assert(applies(pre.store, Intent::Refreshing, post.store));
                    assert(post.store.view.status == Status::Refreshing);
                    assert(post.store.view.has_refresh
                        == pre.store.view.has_refresh);
                    assert(same_pair(pre.pair, post.pair));
                    assert(pair_matches_view(post));
                }
            }
            commits_preserve_invariant(pre.store, commit, post.store);
            assert(post.granted == pre.granted);
            assert(post.witness == pre.witness);
            assert(post.store.view.status != Status::Empty
                ==> granted_contains(post.granted, post.pair));
            assert(post.witness != 0
                ==> post.store.generation == post.witness);
            assert(world_invariant(post));
        },
        Action::DeviceRetire(commit) => {
            assert(pre.store.view.status == Status::Ready
                || pre.store.view.status == Status::Refreshing);
            assert(pre.pair.access != 0);
            if commit_is(commit, Intent::NeedsDeviceFlow, true) {
                assert(applies(pre.store, Intent::NeedsDeviceFlow, post.store));
                assert(post.store.view.status == Status::NeedsDeviceFlow);
                assert(post.store.view.has_refresh == pre.store.view.has_refresh);
                assert(same_pair(pre.pair, post.pair));
                assert(pair_matches_view(post));
            } else {
                if same_store(pre.store, post.store) {
                    assert(same_pair(pre.pair, post.pair));
                    assert(pair_matches_view(post));
                } else {
                    assert(applies(
                        pre.store,
                        Intent::NeedsDeviceFlow,
                        post.store,
                    ));
                    assert(post.store.view.status == Status::NeedsDeviceFlow);
                    assert(post.store.view.has_refresh
                        == pre.store.view.has_refresh);
                    assert(same_pair(pre.pair, post.pair));
                    assert(pair_matches_view(post));
                }
            }
            commits_preserve_invariant(pre.store, commit, post.store);
            assert(post.granted == pre.granted);
            if post.witness != 0 {
                assert(post.witness == pre.witness);
                assert(pre.store.generation == pre.witness);
            }
            assert(post.store.view.status != Status::Empty
                ==> granted_contains(post.granted, post.pair));
            assert(post.witness != 0
                ==> post.store.generation == post.witness);
            assert(world_invariant(post));
        },
        Action::Replacement(pair, generation, commit) => {
            if commit_is(commit, Intent::Ready(generation), true) {
                assert(applies(pre.store, Intent::Ready(generation), post.store));
                assert(replacement_pair_matches(pair, post));
                assert(pair_matches_view(post));
                intent_preserves_release(
                    pre.store,
                    Intent::Ready(generation),
                    post.store,
                );
                intent_preserves_generation(
                    pre.store,
                    Intent::Ready(generation),
                    post.store,
                );
            } else if same_store(pre.store, post.store) {
                assert(same_world(pre, post));
            } else {
                assert(applies(pre.store, Intent::Ready(generation), post.store));
                assert(replacement_pair_matches(pair, post));
                assert(pair_matches_view(post));
                intent_preserves_release(
                    pre.store,
                    Intent::Ready(generation),
                    post.store,
                );
                intent_preserves_generation(
                    pre.store,
                    Intent::Ready(generation),
                    post.store,
                );
            }
            assert(post.granted == pre.granted);
            if commit_is(commit, Intent::Ready(generation), true)
                || !same_store(pre.store, post.store)
            {
                assert(replacement_pair_matches(pair, post));
                assert(post.store.generation == generation);
                if commit_is(commit, Intent::Ready(generation), true) {
                    if !obs.post_commit_refused
                        && obs.clock_consistent
                        && publication_allowed(post.store.view, obs.now)
                    {
                        assert(post.witness == record_witness(
                            pre.witness,
                            generation,
                        ));
                    } else {
                        assert(post.witness == 0nat);
                    }
                } else {
                    assert(post.witness == 0nat);
                }
                if post.witness != 0 {
                    assert(granted_current(post.granted, post.pair));
                    granted_current_contains(post.granted, post.pair);
                    assert(granted_contains(post.granted, post.pair));
                    assert(post.store.generation == post.witness);
                }
                assert(post.store.view.status != Status::Empty
                    ==> granted_contains(post.granted, post.pair));
                assert(world_invariant(post));
            } else {
                assert(same_world(pre, post));
                assert(world_invariant(post));
            }
        },
        Action::Reject(reported) => {
            rejection_preserves_invariant(pre, reported);
            assert(same_store(post.store, apply_rejection(pre.store, reported)));
            assert(same_pair(pre.pair, post.pair));
            assert(post.granted == pre.granted);
            assert(post.witness == (if store_changed(pre, post) {
                0nat
            } else {
                pre.witness
            }));
            assert(post.store.view.status != Status::Empty
                ==> granted_contains(post.granted, post.pair));
            if post.witness != 0 {
                assert(post.store.generation == post.witness);
            }
            assert(world_invariant(post));
        },
        Action::Grant(pair) => {
            assert(same_store(pre.store, post.store));
            assert(same_pair(pre.pair, post.pair));
            assert(post.witness == pre.witness);
            if post.store.view.status != Status::Empty {
                assert(granted_contains(pre.granted, pre.pair));
                seq_pair_push_preserves(pre.granted, pair, post.pair);
            }
            assert(post.store.view.status != Status::Empty
                ==> granted_contains(post.granted, post.pair));
            assert(world_invariant(post));
        },
        Action::Restart => {
            restart_preserves_invariant(pre.store, post.store);
            assert(same_pair(pre.pair, post.pair));
            if is_refreshing(pre.store.view.status) {
                assert(post.store.view.status == Status::NeedsDeviceFlow);
                assert(post.store.view.has_refresh
                    == pre.store.view.has_refresh);
            } else {
                assert(post.store.view.status == pre.store.view.status);
                assert(post.store.view.has_refresh
                    == pre.store.view.has_refresh);
            }
            assert(post.pair.access == pre.pair.access);
            assert(post.pair.refresh == pre.pair.refresh);
            assert(post.granted == pre.granted);
            assert(post.witness == 0);
            assert(pair_matches_view(post));
            if post.store.view.status != Status::Empty {
                assert(granted_contains(pre.granted, pre.pair));
                granted_contains_preserved(post.granted, pre.pair, post.pair);
            }
            assert(world_invariant(post));
        },
    }
    assert(world_invariant(post));
}

/// One abstract event emits only a safe output.
pub proof fn step_outputs_safe(
    obs: Obs,
    action: Action,
    pre: World,
    post: World,
    output: Output,
)
    requires
        world_invariant(pre),
        step_valid(obs, action, pre, post, output),
    ensures output_safe(obs, pre, post, output),
{
    match action {
        Action::DirectUse => {
            assert(allowed_decision(pre.store.view, obs, Decision::Use));
            use_is_safe(pre.store, obs);
            assert(same_world(pre, post));
            assert(is_ready(pre.store.view.status));
            assert(pre.store.generation != 0);
            assert(!retired_contains(pre.store.retired, pre.store.generation));
            assert(pre.pair.access != 0);
            assert(output == Output::Use(
                pre.store.generation,
                pre.pair.access,
            ));
        },
        Action::Passive => {
            assert(output == Output::None);
        },
        Action::AcceptValidation => {
            assert(output == Output::None);
        },
        Action::Invalidate(_, _) => {
            assert(output == Output::None);
        },
        Action::RefreshIntent(_) => {
            assert(output == Output::None);
        },
        Action::DeviceRetire(_) => {
            assert(output == Output::None);
        },
        Action::Replacement(pair, generation, commit) => {
            if commit_is(commit, Intent::Ready(generation), true) {
                assert(applies(pre.store, Intent::Ready(generation), post.store));
                assert(replacement_pair_matches(pair, post));
                if !obs.post_commit_refused
                    && obs.clock_consistent
                    && publication_allowed(post.store.view, obs.now)
                {
                    assert(output == Output::Publication(
                        generation,
                        pair.access,
                        pair.refresh,
                    ));
                    assert(post.witness == record_witness(
                        pre.witness,
                        generation,
                    ));
                    assert(post.witness == generation);
                    assert(post.store.view.status == Status::Ready);
                    assert(post.store.generation == generation);
                    assert(generation != 0);
                    assert(!retired_contains(post.store.retired, generation));
                    assert(post.pair.access == pair.access);
                    assert(post.pair.refresh == pair.refresh);
                    assert(pair.access != 0);
                    assert(post.store.view.has_refresh <==> pair.refresh != 0);
                    assert(!is_ready(pre.store.view.status));
                } else {
                    assert(output == Output::None);
                    assert(post.witness == 0nat);
                }
            } else {
                assert(output == Output::None);
            }
        },
        Action::Reject(_) => {
            assert(output == Output::None);
        },
        Action::Grant(_) => {
            assert(output == Output::None);
        },
        Action::Restart => {
            assert(output == Output::None);
        },
    }
}

/// Failed replacement persistence emits no output.
///
/// This follows directly from the replacement transition relation's requirement
/// that a failed commit returns `Output::None`; it is not an independent proof
/// of production filesystem behaviour.
pub proof fn failed_replacement_emits_nothing(
    obs: Obs,
    pair: Pair,
    generation: nat,
    pre: World,
    post: World,
    output: Output,
)
    requires step_valid(
        obs,
        Action::Replacement(
            pair,
            generation,
            Commit::Failed(Intent::Ready(generation)),
        ),
        pre,
        post,
        output,
    ),
    ensures output == Output::None,
{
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

/// A post-commit refusal, such as cancellation or an exhausted budget after a
/// durable `Ready` commit, leaves the committed replacement ready with no
/// recorded witness and emits nothing.
///
/// This is a consequence of the replacement transition relation, which already
/// requires `Output::None` and a zero witness when the post-commit refusal flag
/// is set, rather than an independent proof of production persistence.
pub proof fn post_commit_refusal_leaves_ready_without_output(
    obs: Obs,
    pair: Pair,
    generation: nat,
    pre: World,
    post: World,
    output: Output,
)
    requires
        step_valid(
            obs,
            Action::Replacement(
                pair,
                generation,
                Commit::Applied(Intent::Ready(generation)),
            ),
            pre,
            post,
            output,
        ),
        obs.post_commit_refused
            || !obs.clock_consistent
            || !publication_allowed(post.store.view, obs.now),
    ensures
        output == Output::None,
        is_ready(post.store.view.status),
        post.store.generation == generation,
        post.witness == 0nat,
        same_pair(post.pair, pair),
    {
        assert(step_replacement(
            obs,
            pair,
            generation,
            Commit::Applied(Intent::Ready(generation)),
            pre,
            post,
            output,
        ));
        assert(replacement_pair_matches(pair, post));
        assert(post.granted == pre.granted);
        assert(post.pair.access == pair.access);
        assert(post.pair.refresh == pair.refresh);
    }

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

/// Only grant observations extend grant provenance.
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
    ensures post.granted == pre.granted,
{
    match action {
        Action::DirectUse => {},
        Action::Passive => {},
        Action::AcceptValidation => {},
        Action::Invalidate(_, _) => {},
        Action::RefreshIntent(_) => {},
        Action::DeviceRetire(_) => {},
        Action::Replacement(_, _, _) => {},
        Action::Reject(_) => {},
        Action::Grant(_) => {
            assert(false);
        },
        Action::Restart => {},
    }
}

} // verus!
