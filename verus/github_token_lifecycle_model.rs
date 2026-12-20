//! Types, abstraction relation, and transitions for the token lifecycle model.
//!
//! This module is the independent mathematical model. It declares the abstract
//! store, observation, decision, commit, and rejection relations that the proof
//! module reasons about, and that the executable mirror refines.

use vstd::prelude::*;

verus! {

/// Durable status of the stored credential record.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// No stored credential exists.
    Empty,
    /// A durably stored credential that may be usable.
    Ready,
    /// A refresh was durably intended.
    Refreshing,
    /// The credential was retired pending device authorization.
    NeedsDeviceFlow,
}

/// Validation evidence offered to one decision.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Validation {
    /// No validation has run in this invocation.
    NotAttempted,
    /// GitHub accepted the credential.
    Accepted,
    /// GitHub rejected the credential with an authenticated `401`.
    Rejected,
    /// A transport, `403`, `429`, or `5xx` failure.
    Transient,
}

/// Whether the invocation may prompt for device authorization.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Prompting {
    /// The invocation may present the device-login prompt.
    Interactive,
    /// The invocation must report reauthentication instead.
    NonInteractive,
}

/// Decision the kernel may return.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Release the stored credential.
    Use,
    /// Send one identity validation request.
    Validate,
    /// Commit `Refreshing`, then refresh.
    Refresh,
    /// Commit `NeedsDeviceFlow`, then start device authorization.
    BeginDeviceFlow,
    /// Commit `NeedsDeviceFlow`, then report reauthentication required.
    ReauthenticationRequired,
    /// Rotate a rejected generation to a fresh unreleasable Ready record.
    InvalidateRejected,
    /// Retry later; nothing changed.
    Retryable,
    /// Fail closed without releasing or changing anything.
    FailClosed,
}

/// The credential properties a decision reads.
#[derive(Clone, Copy)]
pub struct CredentialView {
    /// Persisted status of the record.
    pub status: Status,
    /// Access-token deadline, when one is advertised.
    pub access_deadline: Option<nat>,
    /// Refresh-credential deadline, when one is advertised.
    pub refresh_deadline: Option<nat>,
    /// Whether a refresh credential is stored.
    pub has_refresh: bool,
}

/// Evidence gathered for one decision.
#[derive(Clone, Copy)]
pub struct Obs {
    /// Wall-clock observation.
    pub now: nat,
    /// Whether the wall clock is consistent with recorded evidence.
    pub clock_consistent: bool,
    /// Live validation evidence.
    pub validation: Validation,
    /// Prompting permission.
    pub prompting: Prompting,
    /// Whether an OAuth client identifier is configured for recovery.
    pub client_configured: bool,
    /// Whether this process holds a witness for the generation.
    pub witnessed: bool,
}

/// A durable store plus the identity history the application records.
pub struct Store {
    /// Decision-visible properties of the current record.
    pub view: CredentialView,
    /// Generation currently recorded; `0` means none.
    pub generation: nat,
    /// Generations retired by an intent or rejection commit.
    pub retired: Seq<nat>,
}

/// Durable transitions the application may commit.
pub enum Commit {
    /// Ready to Refreshing for the current generation.
    Refreshing,
    /// Ready or Refreshing to NeedsDeviceFlow for the current generation.
    NeedsDeviceFlow,
    /// Commit a fresh replacement generation as Ready.
    Ready(nat),
    /// Rotate a rejected generation to a fresh Ready record with access
    /// lifetime zero, which the model represents as an already reached
    /// deadline at instant zero.
    InvalidateRejected(nat),
    /// Reload the durable record after a process restart.
    Restart,
}

/// Returns whether the status admits hosting a releasable credential.
pub open spec fn is_ready(status: Status) -> bool {
    match status {
        Status::Ready => true,
        _ => false,
    }
}

/// Returns whether the status records an unfinished refresh.
pub open spec fn is_refreshing(status: Status) -> bool {
    match status {
        Status::Refreshing => true,
        _ => false,
    }
}

/// Returns whether the status records a retired credential.
pub open spec fn is_retired_status(status: Status) -> bool {
    match status {
        Status::NeedsDeviceFlow => true,
        _ => false,
    }
}

/// Returns whether a deadline has been reached; equality counts as reached.
pub open spec fn deadline_reached(deadline: Option<nat>, now: nat) -> bool {
    match deadline {
        Some(deadline) => now >= deadline,
        None => false,
    }
}

/// Returns whether a deadline has not been reached; it is the strict converse.
pub open spec fn deadline_ok(deadline: Option<nat>, now: nat) -> bool {
    match deadline {
        Some(deadline) => now < deadline,
        None => true,
    }
}

/// Returns whether the access token is known expired.
pub open spec fn access_expired(view: CredentialView, now: nat) -> bool {
    deadline_reached(view.access_deadline, now)
}

/// Returns whether the refresh credential may be exchanged.
pub open spec fn refresh_usable(view: CredentialView, now: nat) -> bool {
    view.has_refresh && !deadline_reached(view.refresh_deadline, now)
}

/// Returns whether the generation appears in the retired history.
pub open spec fn retired_contains(retired: Seq<nat>, generation: nat) -> bool {
    exists|index: int| 0 <= index < retired.len() && #[trigger] retired[index] == generation
}

/// Returns whether a decision releases the credential.
pub open spec fn is_use(decision: Decision) -> bool {
    match decision {
        Decision::Use => true,
        _ => false,
    }
}

/// Returns whether the evidence permits releasing the credential.
pub open spec fn is_releasable(obs: Obs) -> bool {
    match obs.validation {
        Validation::Accepted => true,
        _ => obs.witnessed,
    }
}

/// Returns whether the decision is the device-authorization outcome.
pub open spec fn prompting_decision(prompting: Prompting, decision: Decision) -> bool {
    match prompting {
        Prompting::Interactive => match decision {
            Decision::BeginDeviceFlow => true,
            _ => false,
        },
        Prompting::NonInteractive => match decision {
            Decision::ReauthenticationRequired => true,
            _ => false,
        },
    }
}

/// The independent transition relation for one lifecycle decision.
pub open spec fn allowed_decision(view: CredentialView, obs: Obs, decision: Decision) -> bool {
    if !is_ready(view.status) {
        prompting_decision(obs.prompting, decision)
    } else if !obs.clock_consistent {
        match decision {
            Decision::FailClosed => true,
            _ => false,
        }
    } else {
        match obs.validation {
            Validation::Transient => match decision {
                Decision::Retryable => true,
                _ => false,
            },
            Validation::Rejected => rejected_decision(view, obs, decision),
            _ => if access_expired(view, obs.now) {
                recovery_decision(view, obs, decision)
            } else if is_releasable(obs) {
                match decision {
                    Decision::Use => true,
                    _ => false,
                }
            } else {
                match decision {
                    Decision::Validate => true,
                    _ => false,
                }
            },
        }
    }
}

/// Returns whether the prompting permission is interactive.
pub open spec fn is_interactive(prompting: Prompting) -> bool {
    match prompting {
        Prompting::Interactive => true,
        _ => false,
    }
}

/// The relation's rejected-validation branch.
///
/// A configured client selects refresh when usable and otherwise the prompt
/// outcome. Without a client, a recovery that would need one rotates the
/// rejected generation instead; an unrefreshable non-interactive rejection can
/// still retire directly.
pub open spec fn rejected_decision(view: CredentialView, obs: Obs, decision: Decision) -> bool {
    if refresh_usable(view, obs.now) {
        if obs.client_configured {
            match decision {
                Decision::Refresh => true,
                _ => false,
            }
        } else {
            match decision {
                Decision::InvalidateRejected => true,
                _ => false,
            }
        }
    } else if !obs.client_configured && is_interactive(obs.prompting) {
        match decision {
            Decision::InvalidateRejected => true,
            _ => false,
        }
    } else {
        prompting_decision(obs.prompting, decision)
    }
}

/// The relation's recovery branch: refresh when usable, otherwise prompt.
pub open spec fn recovery_decision(view: CredentialView, obs: Obs, decision: Decision) -> bool {
    if refresh_usable(view, obs.now) {
        match decision {
            Decision::Refresh => true,
            _ => false,
        }
    } else {
        prompting_decision(obs.prompting, decision)
    }
}

/// The release guard: exactly what a `Use` decision must establish.
///
/// Rejection and transient validation never permit release, even with a
/// witness; an unattempted validation permits release only with a witness.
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

/// The durable invariant: a ready generation is non-zero and unretired.
pub open spec fn release_invariant(store: Store) -> bool {
    is_ready(store.view.status) ==> (store.generation != 0
        && !retired_contains(store.retired, store.generation))
}

/// The independent relation for durable transitions.
pub open spec fn commit_allowed(pre: Store, commit: Commit, post: Store) -> bool {
    match commit {
        Commit::Refreshing => same_credentials(pre.view, post.view)
            && is_ready(pre.view.status)
            && is_refreshing(post.view.status)
            && post.generation == pre.generation
            && post.retired == pre.retired.push(pre.generation),
        Commit::NeedsDeviceFlow => same_credentials(pre.view, post.view)
            && (is_ready(pre.view.status) || is_refreshing(pre.view.status))
            && is_retired_status(post.view.status)
            && post.generation == pre.generation
            && post.retired == pre.retired.push(pre.generation),
        Commit::Ready(generation) => generation != 0
            && generation != pre.generation
            && !retired_contains(pre.retired, generation)
            && is_ready(post.view.status)
            && post.generation == generation
            && post.retired == pre.retired,
        Commit::InvalidateRejected(generation) => is_ready(pre.view.status)
            && generation != 0
            && generation != pre.generation
            && !retired_contains(pre.retired, generation)
            && is_ready(post.view.status)
            && post.generation == generation
            && post.retired == pre.retired
            && post.view.access_deadline == Some(0)
            && post.view.refresh_deadline == pre.view.refresh_deadline
            && post.view.has_refresh == pre.view.has_refresh,
        Commit::Restart => post.generation == pre.generation && (if is_refreshing(pre.view.status) {
            same_credentials(pre.view, post.view)
                && is_retired_status(post.view.status)
                && post.retired == pre.retired.push(pre.generation)
        } else {
            post.view.status == pre.view.status
                && same_credentials(pre.view, post.view)
                && post.retired == pre.retired
        }),
    }
}

/// Returns whether two stores keep the same advertised credential metadata.
pub open spec fn same_credentials(pre: CredentialView, post: CredentialView) -> bool {
    pre.access_deadline == post.access_deadline
        && pre.refresh_deadline == post.refresh_deadline
        && pre.has_refresh == post.has_refresh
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
        }
    } else {
        pre
    }
}

} // verus!
