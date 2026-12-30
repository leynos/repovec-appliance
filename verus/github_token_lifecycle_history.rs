//! Durable store transitions and the generation/credential-pair invariants.
//!
//! This module models old-or-new complete visible persistence: an applied
//! intent moves the store to its new record, a failed persistence leaves
//! either the old record or the complete new record, and a failing invocation
//! emits no output. Generation freshness is tracked with a `used` history so a
//! retired or replaced label can never become ready again. The `Pair` values
//! carry the full access/refresh identity so a publication can be checked
//! against one complete pair rather than a mixture.

use vstd::prelude::*;
use super::github_token_lifecycle_model::*;

verus! {

/// A durable store plus the identity history the application records.
pub struct Store {
    /// Decision-visible properties of the current record.
    pub view: CredentialView,
    /// Generation currently recorded; `0` means none.
    pub generation: nat,
    /// Generations retired by an intent, rejection, or failed refresh restart.
    pub retired: Seq<nat>,
    /// Generations ever issued into a durable record; labels are never reused.
    pub used: Seq<nat>,
}

/// Durable intents the application may attempt to commit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    /// Ready to Refreshing for the current generation.
    Refreshing,
    /// Ready or Refreshing to NeedsDeviceFlow for the current generation.
    NeedsDeviceFlow,
    /// Commit a fresh replacement generation as Ready.
    Ready(nat),
    /// Rotate a rejected generation to a fresh Ready record with an access
    /// lifetime of zero, represented as an already reached deadline at zero.
    InvalidateRejected(nat),
}

/// Durable transitions the application may commit, including failure.
pub enum Commit {
    /// The intent was durably applied as the complete new record.
    Applied(Intent),
    /// Persistence failed; the visible store is the old complete record or the
    /// complete new record, and the failing invocation emits nothing.
    Failed(Intent),
    /// Reload the durable record after a process restart.
    Restart,
}

/// A complete access/refresh token identity in one issued credential pair.
pub struct Pair {
    /// Access-token identity.
    pub access: nat,
    /// Refresh-token identity; `0` when the credential has no refresh token.
    pub refresh: nat,
}

/// The abstract world: durable store, current credential pair, and the
/// process-scoped witness and grant provenance the application records.
pub struct World {
    /// Durable store state.
    pub store: Store,
    /// Identity of the current access/refresh pair.
    pub pair: Pair,
    /// Generation this process witnessed by validation or publication, or `0`
    /// when the process holds no witness. A restart clears it.
    pub witness: nat,
    /// Complete access/refresh pairs observed from external grants. A
    /// replacement may only commit or publish the most recent pair here.
    pub granted: Seq<Pair>,
    /// Grants already consumed by a replacement commit. The same grant can
    /// authorize at most one durable `Ready` publication, so a retired or
    /// rotated pair cannot be re-committed under a fresh generation without a
    /// new external grant.
    pub consumed: Seq<nat>,
}

/// Returns whether the value appears in a generation history.
pub open spec fn seq_contains(values: Seq<nat>, generation: nat) -> bool {
    exists|index: int| 0 <= index < values.len() && #[trigger] values[index] == generation
}

/// Returns whether the generation appears in the retired history.
pub open spec fn retired_contains(retired: Seq<nat>, generation: nat) -> bool {
    seq_contains(retired, generation)
}

/// Returns whether the generation appears in the issued history.
pub open spec fn used_contains(used: Seq<nat>, generation: nat) -> bool {
    seq_contains(used, generation)
}

/// Returns whether a generation label is fresh relative to the store.
pub open spec fn fresh_generation(pre: Store, generation: nat) -> bool {
    generation != 0
        && generation != pre.generation
        && !used_contains(pre.used, generation)
        && !retired_contains(pre.retired, generation)
}

/// Returns whether two views keep the same advertised credential metadata.
pub open spec fn same_credentials(pre: CredentialView, post: CredentialView) -> bool {
    pre.access_deadline == post.access_deadline
        && pre.refresh_deadline == post.refresh_deadline
        && pre.has_refresh == post.has_refresh
}

/// Returns whether two stores have exactly the same state.
pub open spec fn same_store(pre: Store, post: Store) -> bool {
    post.generation == pre.generation
        && post.retired == pre.retired
        && post.used == pre.used
        && post.view.status == pre.view.status
        && same_credentials(pre.view, post.view)
}

/// Returns whether two worlds have exactly the same state.
pub open spec fn same_world(pre: World, post: World) -> bool {
    same_store(pre.store, post.store)
        && post.pair.access == pre.pair.access
        && post.pair.refresh == pre.pair.refresh
        && post.witness == pre.witness
        && post.granted == pre.granted
        && post.consumed == pre.consumed
}

/// Returns whether a pair identity appears in the external grant history.
pub open spec fn granted_contains(granted: Seq<Pair>, pair: Pair) -> bool {
    exists|index: int| 0 <= index < granted.len()
        && #[trigger] granted[index].access == pair.access
        && granted[index].refresh == pair.refresh
}

/// Returns whether a pair identity is the most recent observed grant.
///
/// A replacement may commit or publish only the current grant, not an older
/// pair from the grant history.
pub open spec fn granted_current(granted: Seq<Pair>, pair: Pair) -> bool {
    granted.len() > 0
        && granted[granted.len() - 1].access == pair.access
        && granted[granted.len() - 1].refresh == pair.refresh
}

/// Returns the index of the most recent grant, or `0` when none exists.
pub open spec fn last_grant_index(granted: Seq<Pair>) -> nat {
    if granted.len() > 0 { (granted.len() - 1) as nat } else { 0nat }
}

/// Returns whether the most recent grant has not yet been consumed.
pub open spec fn grant_unconsumed(world: World) -> bool {
    world.granted.len() > 0
        && !seq_contains(world.consumed, last_grant_index(world.granted))
}

/// Returns whether a world may commit a replacement from its current grant.
///
/// The record must not already be `Ready` (a replacement is a recovery from
/// retirement or an unfinished refresh), the current grant must be unused,
/// and the replacement pair must be that grant's complete identity.
pub open spec fn replacement_allowed(world: World, pair: Pair) -> bool {
    !is_ready(world.store.view.status) && grant_unconsumed(world)
        && granted_current(world.granted, pair) && pair.access != 0
        && (world.store.view.has_refresh <==> pair.refresh != 0)
}

/// Returns the process witness after recording `generation` as witnessed.
pub open spec fn record_witness(witness: nat, generation: nat) -> nat {
    if generation == 0 {
        witness
    } else {
        generation
    }
}

/// Returns the process witness after a durable transition records the
/// observed validation or publication for `generation`.
///
/// A rejection report or an invalidation that rotates the stored generation
/// clears an existing witness, because the witnessed generation is no longer
/// the stored credential. Other transitions keep the witness; a restart is
/// modelled separately because the process state is discarded.
pub open spec fn witness_after_commit(
    commit: Commit,
    generation: nat,
    recorded: (nat, bool),
    witness: nat,
) -> nat {
    match commit {
        Commit::Restart => 0nat,
        Commit::Applied(intent) => match intent {
            Intent::InvalidateRejected(generation) => record_witness(witness, generation),
            _ => if recorded.1 && recorded.0 == generation {
                record_witness(witness, generation)
            } else {
                witness
            },
        },
        Commit::Failed(_) => witness,
    }
}

/// Returns the process witness after a rejected-generation invalidation.
pub open spec fn witness_after_invalidate(
    commit: Commit,
    generation: nat,
    pre: World,
    post: World,
) -> nat {
    if applies(pre.store, Intent::InvalidateRejected(generation), post.store)
        && !same_store(pre.store, post.store)
    {
        0nat
    } else {
        pre.witness
    }
}

/// The world invariant combines release, generation, pair consistency, and
/// grant provenance.
pub open spec fn world_invariant(world: World) -> bool {
    release_invariant(world.store) && generation_invariant(world.store)
        && pair_matches_view(world)
        && (world.store.view.status != Status::Empty
            ==> granted_contains(world.granted, world.pair))
        && (world.store.view.status == Status::Ready
            ==> (granted_current(world.granted, world.pair)
                && !grant_unconsumed(world)))
        && (world.witness != 0
            ==> world.store.generation == world.witness)
}

/// Returns whether two pairs have the same identity.
pub open spec fn same_pair(pre: Pair, post: Pair) -> bool {
    post.access == pre.access && post.refresh == pre.refresh
}

/// The release guard: exactly what a `Use` decision must establish.
///
/// Rejection and transient validation never permit release, even with a
/// witness; an unattempted validation permits release only with a witness.
/// An absent access deadline is an explicit observation that no expiry was
/// advertised, not an unknown deadline treated as usable.
pub open spec fn release_guard(store: Store, obs: Obs) -> bool {
    is_ready(store.view.status)
        && obs.clock_consistent
        && deadline_ok(store.view.access_deadline, obs.now)
        && (match obs.validation {
            Validation::Accepted => true,
            Validation::NotAttempted => obs.witnessed,
            Validation::Rejected | Validation::Transient => false,
        })
}

/// The release invariant: a ready generation is non-zero and unretired.
pub open spec fn release_invariant(store: Store) -> bool {
    is_ready(store.view.status) ==> (store.generation != 0
        && !retired_contains(store.retired, store.generation))
}

/// The generation invariant: every current or retired label was issued, and a
/// ready label is neither retired nor zero.
pub open spec fn generation_invariant(store: Store) -> bool {
    (store.view.status != Status::Empty ==> store.generation != 0)
    && (store.generation != 0 ==> used_contains(store.used, store.generation))
    && (is_ready(store.view.status) ==> !retired_contains(store.retired, store.generation))
    && forall|index: int| 0 <= index < store.retired.len()
        ==> used_contains(store.used, #[trigger] store.retired[index])
}

/// The pair matches the view: no identity for an empty record, and a nonzero
/// access identity with refresh presence matching the metadata otherwise.
pub open spec fn pair_matches_view(world: World) -> bool {
    if world.store.view.status == Status::Empty {
        world.pair.access == 0 && world.pair.refresh == 0
    } else {
        world.pair.access != 0
            && (world.store.view.has_refresh <==> world.pair.refresh != 0)
    }
}

/// Returns whether a freshly issued credential may be published at `now`.
///
/// Both advertised deadlines must be unreached; an absent deadline is the
/// explicit absence of an advertised expiry.
pub open spec fn publication_allowed(view: CredentialView, now: nat) -> bool {
    deadline_ok(view.access_deadline, now)
        && (!view.has_refresh || deadline_ok(view.refresh_deadline, now))
}

/// The relation for one successfully applied durable intent.
pub open spec fn applies(pre: Store, intent: Intent, post: Store) -> bool {
    match intent {
        Intent::Refreshing => same_credentials(pre.view, post.view)
            && is_ready(pre.view.status)
            && is_refreshing(post.view.status)
            && post.generation == pre.generation
            && post.retired == pre.retired.push(pre.generation)
            && post.used == pre.used,
        Intent::NeedsDeviceFlow => same_credentials(pre.view, post.view)
            && (is_ready(pre.view.status) || is_refreshing(pre.view.status))
            && is_retired_status(post.view.status)
            && post.generation == pre.generation
            && post.retired == pre.retired.push(pre.generation)
            && post.used == pre.used,
        Intent::Ready(generation) => fresh_generation(pre, generation)
            && !is_ready(pre.view.status)
            && is_ready(post.view.status)
            && post.generation == generation
            && post.retired == pre.retired
            && post.used == pre.used.push(generation),
        Intent::InvalidateRejected(generation) => is_ready(pre.view.status)
            && fresh_generation(pre, generation)
            && is_ready(post.view.status)
            && post.generation == generation
            && post.retired == pre.retired.push(pre.generation)
            && post.used == pre.used.push(generation)
            && post.view.access_deadline == Some(0)
            && post.view.refresh_deadline == pre.view.refresh_deadline
            && post.view.has_refresh == pre.view.has_refresh,
    }
}

/// The relation for reloading the durable record after a process restart.
pub open spec fn restart_allowed(pre: Store, post: Store) -> bool {
    post.generation == pre.generation && (if is_refreshing(pre.view.status) {
        same_credentials(pre.view, post.view)
            && is_retired_status(post.view.status)
            && post.retired == pre.retired.push(pre.generation)
            && post.used == pre.used
    } else {
        post.view.status == pre.view.status
            && same_credentials(pre.view, post.view)
            && post.retired == pre.retired
            && post.used == pre.used
    })
}

/// The independent relation for durable transitions, including failed writes.
pub open spec fn commit_allowed(pre: Store, commit: Commit, post: Store) -> bool {
    match commit {
        Commit::Applied(intent) => applies(pre, intent, post),
        Commit::Failed(intent) => same_store(pre, post) || applies(pre, intent, post),
        Commit::Restart => restart_allowed(pre, post),
    }
}

/// The rejection report relation, naming the generation that was rejected.
pub open spec fn apply_rejection(pre: Store, reported: nat) -> Store {
    if is_ready(pre.view.status) && reported == pre.generation {
        Store {
            view: CredentialView {
                status: Status::NeedsDeviceFlow,
                access_deadline: pre.view.access_deadline,
                refresh_deadline: pre.view.refresh_deadline,
                has_refresh: pre.view.has_refresh,
            },
            generation: pre.generation,
            retired: pre.retired.push(pre.generation),
            used: pre.used,
        }
    } else {
        pre
    }
}

} // verus!
