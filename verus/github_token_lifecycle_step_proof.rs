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
            assert(same_world(pre, post));
        },
        Action::Passive => {
            assert(same_world(pre, post));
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
        },
        Action::Reject(reported) => {
            rejection_preserves_invariant(pre, reported);
            assert(same_store(post.store, apply_rejection(pre.store, reported)));
            assert(same_pair(pre.pair, post.pair));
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
            assert(pair_matches_view(post));
        },
    }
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
                if obs.clock_consistent
                    && publication_allowed(post.store.view, obs.now)
                {
                    assert(output == Output::Publication(
                        generation,
                        pair.access,
                        pair.refresh,
                    ));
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
                }
            } else {
                assert(output == Output::None);
            }
        },
        Action::Reject(_) => {
            assert(output == Output::None);
        },
        Action::Restart => {
            assert(output == Output::None);
        },
    }
}

/// Failed replacement persistence emits no output.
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
        !is_ready(pre.store.view.status),
{
    match action {
        Action::Replacement(pair, intended, commit) => {
            assert(commit_is(commit, Intent::Ready(intended), true));
            assert(intended == generation);
            assert(pair.access == access);
            assert(pair.refresh == refresh);
            assert(replacement_pair_matches(pair, post));
            assert(applies(pre.store, Intent::Ready(generation), post.store));
        },
        _ => {
            assert(false);
        },
    }
}

} // verus!
