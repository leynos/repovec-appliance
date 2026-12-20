//! Machine-checked safety model of the GitHub token lifecycle.
//!
//! This standalone Verus proof models the pure policy in
//! `repovec_core::github_oauth::lifecycle`. It is not the production code; the
//! abstraction relation maps the production types onto this model:
//!
//! - `Status` maps to `CredentialStatus`: `Empty` is a missing record, and the
//!   three stored statuses are `Ready`, `Refreshing`, and `NeedsDeviceFlow`.
//! - `View::access_deadline` and `View::refresh_deadline` are the instants
//!   `issued_at + lifetime`, computed by the production kernel with checked
//!   addition; `None` means no advertised deadline. The kernel returns
//!   `InvalidMetadata` instead of producing a non-representable deadline, and
//!   `checked_deadline_refines_math` states that correspondence.
//! - `Obs` maps to `LifecycleObservation`: `now` is the wall-clock observation,
//!   `clock_consistent` is false when the wall clock precedes recorded
//!   evidence, `validation` is the live validation evidence, `prompting`
//!   distinguishes the interactive and non-interactive invocation modes,
//!   `client_configured` is whether refresh or device authorization has the
//!   OAuth client identifier it needs, and `witnessed` is whether this process
//!   committed or validated the generation.
//! - `Store` adds the credential generation and the retired generations the
//!   application records. The generation is an opaque label; only equality and
//!   freshness matter.
//! - `TimeEvidence::elapsed_since_issue` has no separate `Obs` input. The proof
//!   checks the wall-clock deadline only; production also treats a monotonic
//!   elapsed time at or past the access lifetime as expired. That extra check
//!   can only move a permitted release to recovery, never turn a forbidden
//!   release into `Use`, so the guarded wall deadline remains necessary for any
//!   production release.
//!
//! `allowed_decision` is the independent transition relation for one decision.
//! `mirror_decide` is the executable mirror of the production kernel's branch
//! structure; its postcondition proves that every action it returns is one the
//! relation permits. `rejected_decision` covers rejection recovery, including
//! `InvalidateRejected` when an absent client identifier blocks refresh or
//! device authorization. The transition relation for durable commits is
//! `commit_allowed`, which includes `Commit::InvalidateRejected` rotating to a
//! fresh generation with an already-reached access deadline; the rejection
//! report relation is `apply_rejection`.
//!
//! Safety is stated as an invariant plus a per-decision guard. The invariant
//! holds initially (an empty record, or a decoded record whose generation is
//! non-zero and unretired) and `commits_preserve_invariant` shows every
//! permitted durable transition preserves it; induction over a finite history
//! therefore establishes it for every reachable store. `use_is_safe` shows that
//! a `Use` decision, taken in a store satisfying the invariant, releases only
//! the current committed credential at a wall time strictly before its
//! deadline. `stale_rejection_preserves_store` shows that a rejection naming
//! any other generation cannot change the store, so a rotation is never undone
//! by a rejection of its predecessor.
//!
//! The model does not describe HTTP, TLS, cryptography, file durability, or
//! journald. Its external assumptions are GitHub's token and rotation
//! semantics, truthful clock adapters, exclusive-lock semantics, and fresh
//! random generations. The production bridge is exercised by the Rust tests in
//! `repovec_core::github_oauth::lifecycle`.

mod github_token_lifecycle_model;
mod github_token_lifecycle_proof;

fn main() {}
