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

/// A second replacement after intervening retirement is refused without a new
/// grant: each applied replacement consumes the latest grant, retirement
/// preserves that consumed history, and every other `replacement_allowed`
/// condition still holds when the second replacement is refused.
///
/// This is the negative control for the earlier model gap in which a retired
/// pair could be re-committed under a fresh generation. The intervening
/// `DeviceRetire` makes `!is_ready` true so the second attempt is rejected
/// while `!is_ready`, `granted_current`, and the non-zero access check still
/// hold; the consumed-grant guard is the conjunct that refuses it. Removing
/// `grant_unconsumed` from `replacement_allowed` makes this lemma and
/// `retired_pair_requires_new_grant` fail (`52 verified, 2 errors`).
pub proof fn replacement_requires_unconsumed_grant(
    first_obs: Obs,
    retire_obs: Obs,
    second_obs: Obs,
    pair: Pair,
    first_generation: nat,
    second_generation: nat,
    before: World,
    after_first: World,
    after_retire: World,
    after_second: World,
    first_output: Output,
    retire_output: Output,
    second_output: Output,
)
    requires
        step_valid(
            first_obs,
            Action::Replacement(
                pair,
                first_generation,
                Commit::Applied(Intent::Ready(first_generation)),
            ),
            before,
            after_first,
            first_output,
        ),
        step_valid(
            retire_obs,
            Action::DeviceRetire(Commit::Applied(Intent::NeedsDeviceFlow)),
            after_first,
            after_retire,
            retire_output,
        ),
        step_valid(
            second_obs,
            Action::Replacement(
                pair,
                second_generation,
                Commit::Applied(Intent::Ready(second_generation)),
            ),
            after_retire,
            after_second,
            second_output,
        ),
    ensures false,
{
    assert(step_replacement(
        first_obs,
        pair,
        first_generation,
        Commit::Applied(Intent::Ready(first_generation)),
        before,
        after_first,
        first_output,
    ));
    assert(replacement_allowed(before, pair));
    assert(after_first.consumed == before.consumed.push(last_grant_index(before.granted)));
    consumed_push_contains_current(before.granted, before.consumed);
    assert(after_first.granted == before.granted);
    assert(seq_contains(after_first.consumed, last_grant_index(after_first.granted)));
    assert(step_device_retire(
        retire_obs,
        Commit::Applied(Intent::NeedsDeviceFlow),
        after_first,
        after_retire,
        retire_output,
    ));
    assert(after_retire.granted == after_first.granted);
    assert(after_retire.consumed == after_first.consumed);
    assert(seq_contains(after_retire.consumed, last_grant_index(after_retire.granted)));
    assert(!grant_unconsumed(after_retire));
    // Show the non-consumed conjuncts of replacement_allowed still hold, and
    // that the second commit would otherwise be allowed, so removing
    // grant_unconsumed from replacement_allowed would break this obligation.
    assert(!is_ready(after_retire.store.view.status));
    assert(granted_current(after_retire.granted, pair));
    assert(pair.access != 0);
    assert(step_replacement(
        second_obs,
        pair,
        second_generation,
        Commit::Applied(Intent::Ready(second_generation)),
        after_retire,
        after_second,
        second_output,
    ));
    assert(replacement_allowed(after_retire, pair));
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

/// Observation for an empty-store initial login with a consistent clock and
/// no post-commit refusal.
pub open spec fn initial_refresh_obs() -> Obs {
    Obs {
        now: 0nat,
        clock_consistent: true,
        validation: Validation::NotAttempted,
        prompting: Prompting::NonInteractive,
        client_configured: true,
        witnessed: false,
        post_commit_refused: false,
    }
}

/// Empty-store world after observing one refresh-bearing grant.
pub open spec fn initial_refresh_pre(pair: Pair) -> World {
    World {
        store: Store {
            view: CredentialView {
                status: Status::Empty,
                access_deadline: None,
                refresh_deadline: None,
                has_refresh: false,
            },
            generation: 0,
            retired: Seq::empty(),
            used: Seq::empty(),
        },
        pair: Pair { access: 0, refresh: 0 },
        witness: 0,
        granted: Seq::empty().push(pair),
        consumed: Seq::empty(),
    }
}

/// Ready world after committing an empty-store grant as a fresh generation.
pub open spec fn initial_refresh_post(pair: Pair, generation: nat) -> World {
    World {
        store: Store {
            view: CredentialView {
                status: Status::Ready,
                access_deadline: None,
                refresh_deadline: None,
                has_refresh: true,
            },
            generation,
            retired: Seq::empty(),
            used: Seq::empty().push(generation),
        },
        pair: Pair { access: pair.access, refresh: pair.refresh },
        witness: generation,
        granted: Seq::empty().push(pair),
        consumed: Seq::empty().push(0nat),
    }
}

/// A concrete witness for an empty-store initial login with a refresh-bearing
/// grant that publishes the granted pair as a `Ready` record whose metadata
/// advertises the granted refresh presence.
///
/// The transition is not merely conditional on an assumed applied step: the
/// concrete observation and worlds satisfy `step_valid`, `publication_allowed`
/// permits publication, and the output is `Output::Publication` naming the
/// newly committed generation and the granted pair.
pub proof fn initial_login_refresh_grant_publishes(pair: Pair, generation: nat)
    requires
        pair.access != 0,
        pair.refresh != 0,
        generation != 0,
    ensures
        step_valid(
            initial_refresh_obs(),
            Action::Replacement(
                pair,
                generation,
                Commit::Applied(Intent::Ready(generation)),
            ),
            initial_refresh_pre(pair),
            initial_refresh_post(pair, generation),
            Output::Publication(generation, pair.access, pair.refresh),
        ),
        initial_refresh_pre(pair).store.view.status == Status::Empty,
        initial_refresh_post(pair, generation).store.view.status == Status::Ready,
        initial_refresh_post(pair, generation).store.view.has_refresh,
{
    let pre = initial_refresh_pre(pair);
    let post = initial_refresh_post(pair, generation);
    let obs = initial_refresh_obs();
    assert(replacement_allowed(pre, pair));
    assert(grant_unconsumed(pre));
    assert(granted_current(pre.granted, pair));
    assert(!is_ready(pre.store.view.status));
    assert(fresh_generation(pre.store, generation));
    assert(applies(pre.store, Intent::Ready(generation), post.store));
    assert(replacement_pair_matches(pair, post));
    assert(post.granted == pre.granted);
    assert(post.consumed == pre.consumed.push(last_grant_index(pre.granted)));
    assert(publication_allowed(post.store.view, obs.now));
    assert(!obs.post_commit_refused && obs.clock_consistent);
    assert(post.witness == record_witness(pre.witness, generation));
    assert(step_replacement(
        obs,
        pair,
        generation,
        Commit::Applied(Intent::Ready(generation)),
        pre,
        post,
        Output::Publication(generation, pair.access, pair.refresh),
    ));
    assert(step_valid(
        obs,
        Action::Replacement(
            pair,
            generation,
            Commit::Applied(Intent::Ready(generation)),
        ),
        pre,
        post,
        Output::Publication(generation, pair.access, pair.refresh),
    ));
}

/// Conditional initial-login property: any valid applied empty-store
/// replacement binds the new `Ready` record's refresh presence to the granted
/// pair, even though the empty record advertised no refresh credential. The
/// concrete witness `initial_login_refresh_grant_publishes` establishes that
/// such a publishing transition exists for a refresh-bearing grant.
pub proof fn initial_login_publishes_granted_refresh_presence(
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
            Action::Replacement(pair, generation, Commit::Applied(Intent::Ready(generation))),
            pre,
            post,
            output,
        ),
        pre.store.view.status == Status::Empty,
    ensures
        post.store.view.status == Status::Ready,
        post.store.generation == generation,
        post.pair.access == pair.access,
        post.pair.refresh == pair.refresh,
        post.store.view.has_refresh <==> pair.refresh != 0,
        post.granted == pre.granted,
        post.consumed == pre.consumed.push(last_grant_index(pre.granted)),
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
    assert(commit_is(
        Commit::Applied(Intent::Ready(generation)),
        Intent::Ready(generation),
        true,
    ));
    assert(applies(pre.store, Intent::Ready(generation), post.store));
    assert(replacement_pair_matches(pair, post));
    assert(post.store.view.status == Status::Ready);
    assert(post.store.generation == generation);
    assert(post.pair.access == pair.access);
    assert(post.pair.refresh == pair.refresh);
    assert(post.store.view.has_refresh <==> pair.refresh != 0);
}

} // verus!
