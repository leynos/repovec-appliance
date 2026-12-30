//! Durable-transition invariant preservation and retirement permanence.
//!
//! This module proves that every permitted durable transition, including a
//! failed write that leaves either the old or the complete new record,
//! preserves the release, generation, and credential-pair invariants. It also
//! proves retirement permanence and that a rejection report preserves the
//! world invariant.

use vstd::prelude::*;
use super::github_token_lifecycle_history::*;
use super::github_token_lifecycle_model::*;

verus! {

/// A value already in a sequence remains in that sequence after a push.
pub proof fn seq_push_preserves(values: Seq<nat>, added: nat, existing: nat)
    requires seq_contains(values, existing),
    ensures seq_contains(values.push(added), existing),
{
    broadcast use vstd::seq::group_seq_axioms;

    let index = choose|index: int| 0 <= index < values.len()
        && #[trigger] values[index] == existing;
    assert(0 <= index < values.push(added).len());
    assert(values.push(added)[index] == existing);
}

/// A pushed value is present in the resulting sequence.
pub proof fn seq_push_contains_added(values: Seq<nat>, added: nat)
    ensures seq_contains(values.push(added), added),
{
    broadcast use vstd::seq::group_seq_axioms;

    let index = values.len() as int;
    assert(0 <= index < values.push(added).len());
    assert(values.push(added)[index] == added);
}

/// Pushing a different value does not introduce a value that was absent.
pub proof fn seq_not_push_contains(values: Seq<nat>, added: nat, other: nat)
    requires
        !seq_contains(values, other),
        other != added,
    ensures !seq_contains(values.push(added), other),
{
    broadcast use vstd::seq::group_seq_axioms;

    if seq_contains(values.push(added), other) {
        let index = choose|index: int| 0 <= index < values.push(added).len()
            && #[trigger] values.push(added)[index] == other;
        if index < values.len() {
            assert(values[index] == other);
            assert(seq_contains(values, other));
        } else {
            assert(other == added);
        }
    }
}

/// Fresh labels are non-zero and absent from both used and retired histories.
pub proof fn fresh_generation_is_new(pre: Store, generation: nat)
    requires fresh_generation(pre, generation),
    ensures
        generation != 0,
        !used_contains(pre.used, generation),
        !retired_contains(pre.retired, generation),
        generation != pre.generation,
{
}

/// An applied intent preserves the release invariant.
pub proof fn intent_preserves_release(pre: Store, intent: Intent, post: Store)
    requires
        applies(pre, intent, post),
        release_invariant(pre),
    ensures release_invariant(post),
{
    match intent {
        Intent::Refreshing => {
            assert(!is_ready(post.view.status));
        },
        Intent::NeedsDeviceFlow => {
            assert(!is_ready(post.view.status));
        },
        Intent::Ready(generation) => {
            assert(is_ready(post.view.status));
            assert(post.generation == generation);
            assert(generation != 0);
            assert(!retired_contains(post.retired, generation));
        },
        Intent::InvalidateRejected(generation) => {
            assert(is_ready(post.view.status));
            assert(post.generation == generation);
            assert(generation != 0);
            assert(!retired_contains(pre.retired, generation));
            assert(generation != pre.generation);
            seq_not_push_contains(pre.retired, pre.generation, generation);
            assert(!retired_contains(post.retired, generation));
        },
    }
}

/// An applied intent preserves the generation invariant.
pub proof fn intent_preserves_generation(pre: Store, intent: Intent, post: Store)
    requires
        applies(pre, intent, post),
        generation_invariant(pre),
    ensures generation_invariant(post),
{
    match intent {
        Intent::Refreshing => {
            assert(pre.view.status != Status::Empty);
            assert(pre.generation != 0);
            assert(used_contains(pre.used, pre.generation));
            assert(post.generation == pre.generation);
            assert(!is_ready(post.view.status));
            assert forall|index: int| 0 <= index < post.retired.len()
                implies used_contains(post.used, post.retired[index]) by {
                if index < pre.retired.len() {
                    assert(used_contains(pre.used, pre.retired[index]));
                    assert(post.retired[index] == pre.retired[index]);
                } else {
                    assert(post.retired[index] == pre.generation);
                }
            };
        },
        Intent::NeedsDeviceFlow => {
            assert(pre.view.status != Status::Empty);
            assert(pre.generation != 0);
            assert(used_contains(pre.used, pre.generation));
            assert(post.generation == pre.generation);
            assert(!is_ready(post.view.status));
            assert forall|index: int| 0 <= index < post.retired.len()
                implies used_contains(post.used, post.retired[index]) by {
                if index < pre.retired.len() {
                    assert(used_contains(pre.used, pre.retired[index]));
                    assert(post.retired[index] == pre.retired[index]);
                } else {
                    assert(post.retired[index] == pre.generation);
                }
            };
        },
        Intent::Ready(generation) => {
            assert(post.view.status != Status::Empty);
            assert(post.generation == generation);
            assert(generation != 0);
            seq_push_contains_added(pre.used, generation);
            assert(used_contains(post.used, post.generation));
            assert(!retired_contains(post.retired, generation));
            assert(is_ready(post.view.status));
            assert forall|index: int| 0 <= index < post.retired.len()
                implies used_contains(post.used, post.retired[index]) by {
                assert(used_contains(pre.used, pre.retired[index]));
                seq_push_preserves(pre.used, generation, pre.retired[index]);
            };
        },
        Intent::InvalidateRejected(generation) => {
            assert(post.view.status != Status::Empty);
            assert(post.generation == generation);
            assert(generation != 0);
            seq_push_contains_added(pre.used, generation);
            assert(used_contains(post.used, post.generation));
            assert(!retired_contains(pre.retired, generation));
            assert(generation != pre.generation);
            seq_not_push_contains(pre.retired, pre.generation, generation);
            assert(!retired_contains(post.retired, generation));
            assert(used_contains(pre.used, pre.generation));
            assert forall|index: int| 0 <= index < post.retired.len()
                implies used_contains(post.used, post.retired[index]) by {
                if index < pre.retired.len() {
                    assert(used_contains(pre.used, pre.retired[index]));
                    seq_push_preserves(
                        pre.used,
                        generation,
                        pre.retired[index],
                    );
                } else {
                    assert(post.retired[index] == pre.generation);
                    seq_push_preserves(pre.used, generation, pre.generation);
                }
            };
        },
    }
}

/// A restart reload preserves both store invariants.
pub proof fn restart_preserves_invariant(pre: Store, post: Store)
    requires
        restart_allowed(pre, post),
        release_invariant(pre),
        generation_invariant(pre),
    ensures
        release_invariant(post),
        generation_invariant(post),
{
    if is_refreshing(pre.view.status) {
        assert(post.view.status == Status::NeedsDeviceFlow);
        assert(!is_ready(post.view.status));
        assert(pre.generation != 0);
        assert(used_contains(pre.used, pre.generation));
        assert(post.generation == pre.generation);
        assert forall|index: int| 0 <= index < post.retired.len()
            implies used_contains(post.used, post.retired[index]) by {
            if index < pre.retired.len() {
                assert(used_contains(pre.used, pre.retired[index]));
                assert(post.retired[index] == pre.retired[index]);
            } else {
                assert(post.retired[index] == pre.generation);
            }
        };
    } else {
        assert(post.view.status == pre.view.status);
        assert(post.generation == pre.generation);
        assert(post.retired == pre.retired);
        assert(post.used == pre.used);
        assert(same_credentials(pre.view, post.view));
    }
}

/// Every permitted durable transition, including failure, preserves both
/// release and generation invariants.
pub proof fn commits_preserve_invariant(pre: Store, commit: Commit, post: Store)
    requires
        commit_allowed(pre, commit, post),
        release_invariant(pre),
        generation_invariant(pre),
    ensures
        release_invariant(post),
        generation_invariant(post),
{
    match commit {
        Commit::Applied(intent) => {
            intent_preserves_release(pre, intent, post);
            intent_preserves_generation(pre, intent, post);
        },
        Commit::Failed(intent) => {
            if same_store(pre, post) {
                assert(post.view.status == pre.view.status);
                assert(post.generation == pre.generation);
                assert(post.retired == pre.retired);
                assert(post.used == pre.used);
            } else {
                intent_preserves_release(pre, intent, post);
                intent_preserves_generation(pre, intent, post);
            }
        },
        Commit::Restart => {
            restart_preserves_invariant(pre, post);
        },
    }
}

/// An applied intent keeps every retired generation retired.
pub proof fn intent_preserves_retired(
    pre: Store,
    intent: Intent,
    post: Store,
    generation: nat,
)
    requires
        applies(pre, intent, post),
        retired_contains(pre.retired, generation),
    ensures retired_contains(post.retired, generation),
{
    match intent {
        Intent::Refreshing => {
            seq_push_preserves(pre.retired, pre.generation, generation);
        },
        Intent::NeedsDeviceFlow => {
            seq_push_preserves(pre.retired, pre.generation, generation);
        },
        Intent::Ready(_) => {},
        Intent::InvalidateRejected(_) => {
            seq_push_preserves(pre.retired, pre.generation, generation);
        },
    }
}

/// Retirement permanence: a retired generation stays retired after any commit.
pub proof fn retirement_is_permanent(pre: Store, commit: Commit, post: Store, generation: nat)
    requires
        commit_allowed(pre, commit, post),
        retired_contains(pre.retired, generation),
    ensures retired_contains(post.retired, generation),
{
    match commit {
        Commit::Applied(intent) => {
            intent_preserves_retired(pre, intent, post, generation);
        },
        Commit::Failed(intent) => {
            if same_store(pre, post) {
                assert(post.retired == pre.retired);
            } else {
                intent_preserves_retired(pre, intent, post, generation);
            }
        },
        Commit::Restart => {
            if is_refreshing(pre.view.status) {
                seq_push_preserves(pre.retired, pre.generation, generation);
            } else {
                assert(post.retired == pre.retired);
            }
        },
    }
}

/// A sequence containing an element keeps it after a push.
pub proof fn seq_pair_push_preserves(values: Seq<Pair>, added: Pair, pair: Pair)
    requires granted_contains(values, pair),
    ensures granted_contains(values.push(added), pair),
{
    broadcast use vstd::seq::group_seq_axioms;

    let index = choose|index: int| 0 <= index < values.len()
        && #[trigger] values[index].access == pair.access
        && values[index].refresh == pair.refresh;
    assert(0 <= index < values.push(added).len());
    assert(values.push(added)[index].access == pair.access);
    assert(values.push(added)[index].refresh == pair.refresh);
}

/// Grant provenance is preserved when a pair identity is unchanged.
pub proof fn granted_contains_preserved(
    granted: Seq<Pair>,
    pre_pair: Pair,
    post_pair: Pair,
)
    requires
        granted_contains(granted, pre_pair),
        post_pair.access == pre_pair.access,
        post_pair.refresh == pre_pair.refresh,
    ensures granted_contains(granted, post_pair),
{
    let index = choose|index: int| 0 <= index < granted.len()
        && #[trigger] granted[index].access == pre_pair.access
        && granted[index].refresh == pre_pair.refresh;
    assert(0 <= index < granted.len());
    assert(granted[index].access == post_pair.access);
    assert(granted[index].refresh == post_pair.refresh);
}

/// A pushed pair identity is present in the resulting grant history.
pub proof fn seq_pair_push_contains_added(values: Seq<Pair>, added: Pair)
    ensures granted_contains(values.push(added), added),
{
    broadcast use vstd::seq::group_seq_axioms;

    let index = values.len() as int;
    assert(0 <= index < values.push(added).len());
    assert(values.push(added)[index].access == added.access);
    assert(values.push(added)[index].refresh == added.refresh);
}

/// The current grant is present in the grant history.
pub proof fn granted_current_contains(granted: Seq<Pair>, pair: Pair)
    requires granted_current(granted, pair),
    ensures granted_contains(granted, pair),
{
    let index = granted.len() - 1;
    assert(0 <= index < granted.len());
    assert(granted[index].access == pair.access);
    assert(granted[index].refresh == pair.refresh);
}

/// A record whose status is not Empty implies an empty pair identity only at
/// the initial world: the empty record has no grant provenance requirement,
/// while every other record's pair is preserved by transitions.
pub proof fn rejection_preserves_invariant(pre: World, reported: nat)
    requires world_invariant(pre),
    ensures world_invariant(World {
        store: apply_rejection(pre.store, reported),
        pair: Pair {
            access: pre.pair.access,
            refresh: pre.pair.refresh,
        },
        witness: if is_ready(pre.store.view.status)
            && reported == pre.store.generation
        {
            0nat
        } else {
            pre.witness
        },
        granted: pre.granted,
        consumed: pre.consumed,
    }),
{
    if is_ready(pre.store.view.status) && reported == pre.store.generation {
        assert(pre.store.generation != 0);
        assert(used_contains(pre.store.used, pre.store.generation));
        assert forall|index: int| 0 <= index < apply_rejection(
            pre.store,
            reported,
        ).retired.len() implies used_contains(
            apply_rejection(pre.store, reported).used,
            #[trigger] apply_rejection(pre.store, reported).retired[index],
        ) by {
            if index < pre.store.retired.len() {
                assert(used_contains(
                    pre.store.used,
                    pre.store.retired[index],
                ));
            } else {
                assert(apply_rejection(pre.store, reported).retired[index]
                    == pre.store.generation);
            }
        };
        assert(pre.pair.access != 0);
        assert(apply_rejection(pre.store, reported).view.has_refresh
            == pre.store.view.has_refresh);
        assert(apply_rejection(pre.store, reported).view.status
            == Status::NeedsDeviceFlow);
    } else {
        assert(same_store(apply_rejection(pre.store, reported), pre.store));
        assert(pre.store.view.status != Status::Empty
            ==> granted_contains(pre.granted, pre.pair));
        assert(pre.witness != 0
            ==> pre.store.generation == pre.witness);
    }
}

} // verus!
