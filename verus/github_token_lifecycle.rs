//! Machine-checked safety model of the GitHub token lifecycle.
//!
//! This standalone Verus proof models the pure policy and the published output
//! history of `repovec_core::github_oauth::lifecycle` and
//! `repovecd::github_token_lifecycle`. It is not the production code; the
//! abstraction relation maps the production types onto this model:
//!
//! - `Status` maps to `CredentialStatus`: `Empty` is a missing record, and the
//!   three stored statuses are `Ready`, `Refreshing`, and `NeedsDeviceFlow`.
//! - `CredentialView::access_deadline` and `refresh_deadline` are the instants
//!   `issued_at + lifetime`, computed by the production kernel with checked
//!   addition. `None` means the credential advertised no deadline; it is an
//!   explicit observation, not a hidden unknown expiry. The model includes the
//!   Rust `u64`-to-`i64` duration conversion and `i64` range check in
//!   `checked_deadline`; `checked_deadline_refines_math` and
//!   `checked_deadline_rejects_oversized_duration` state the correspondence.
//! - `Obs` maps to `LifecycleObservation`: `now` is the wall-clock observation,
//!   `clock_consistent` is false when the wall clock precedes recorded
//!   evidence, `validation` is the live validation evidence, `prompting`
//!   distinguishes the interactive and non-interactive invocation modes,
//!   `client_configured` is whether refresh or device authorization has the
//!   OAuth client identifier it needs, and `witnessed` is whether this process
//!   committed or validated the generation. `post_commit_refused` is a
//!   model-only input recording that cancellation or an exhausted budget
//!   refused publication after a durable `Ready` commit; it has no field in the
//!   production observation because production checks those conditions
//!   separately after persistence.
//! - `Store` adds the current generation, the retired generations, and every
//!   generation ever issued. A replacement or invalidation requires a fresh,
//!   non-zero label absent from both histories, and invalidation and retirement
//!   both record the old label. The model's assumption is that the production
//!   random generator yields such a fresh 128-bit label; production rejects the
//!   zero fold. A collision with a previously issued label would violate the
//!   freshness premise, and under independent uniform draws its probability per
//!   draw is at most `(labels issued so far) / 2^128`.
//! - `TimeEvidence::elapsed_since_issue` has no separate `Obs` input. The proof
//!   checks the wall-clock deadline only; production also treats a monotonic
//!   elapsed time at or past the access lifetime as expired. That extra check
//!   can only move a permitted release to recovery, never turn a forbidden
//!   release into `Use`, so the guarded wall deadline remains necessary for any
//!   production release.
//!
//! The model is split into focused modules:
//!
//! - `github_token_lifecycle_model` holds the decision relation and the total
//!   `spec_decision` shape. `allowed_decision_iff_spec` and
//!   `allowed_decision_is_unique` prove the relation accepts exactly one
//!   decision. `mirror_decide` in `github_token_lifecycle_mirror` is the
//!   executable mirror of the production branch structure, including the
//!   `ConfigurationRequired` outcome when a client identifier is absent.
//! - `github_token_lifecycle_history` holds durable transitions and the
//!   release, generation, and credential-pair invariants. `applies` covers
//!   applied intents; `Commit::Failed` covers old-or-new complete visible
//!   records after failed persistence, and `commit_allowed` is the independent
//!   relation for both. `commit_allowed` permits a reclaiming invalidation to
//!   move to a fresh generation with an already-reached access deadline; the
//!   rejection report relation is `apply_rejection`.
//! - `github_token_lifecycle_trace` defines abstract events and their emitted
//!   outputs. A direct use names a generation and access identity; a
//!   publication names a generation and one complete access/refresh pair. A
//!   passive `Validate` decision records no witness; a separate
//!   `AcceptValidation` event records the process witness only after an
//!   `Accepted` validation result. A replacement must match the most recent
//!   observed grant (`granted_current`), not merely an older history entry, and
//!   that grant must not already have been consumed by an earlier replacement
//!   (`grant_unconsumed`, tracked in `World::consumed`), so a retired or
//!   rotated pair cannot be re-committed under a fresh generation without a new
//!   external grant. The replacement record's refresh metadata is matched to
//!   the newly granted pair, not the recovered record's metadata, so an initial
//!   login from an empty store can publish a refresh-bearing grant. Grants are
//!   observed only while the store is not `Ready`. A failed replacement commit
//!   emits nothing, and an applied replacement publishes only when the
//!   post-commit freshness check passes and the observation does not record a
//!   post-commit cancellation or budget refusal.
//! - `github_token_lifecycle_proof`, `github_token_lifecycle_history_proof`,
//!   `github_token_lifecycle_step_proof`, and
//!   `github_token_lifecycle_trace_proof` establish the theorems.
//!
//! `commits_preserve_invariant` shows every permitted durable transition,
//! including failed persistence, preserves the release and generation
//! invariants. `step_preserves_invariant` and `step_outputs_safe` establish the
//! single-event obligations; `trace_safety` proves by induction that every
//! event in a valid finite history preserves the invariant and satisfies the
//! output-safety relation. `failed_replacement_emits_nothing` and
//! `post_commit_refusal_leaves_ready_without_output` are immediate corollaries
//! of the replacement transition relation: it already requires `Output::None`
//! for a failed commit and for an applied commit with a refusal, bad clock, or
//! stale post-commit deadline. They are not independent proofs of production
//! persistence behaviour. `publication_is_one_complete_pair` proves a
//! publication never mixes identities, `granted_current_contains` relates
//! the most-recent-grant condition to membership in grant history,
//! `replacement_requires_unconsumed_grant` is the negative control showing a
//! second replacement after intervening retirement is refused without a new
//! grant, and `retired_pair_requires_new_grant` shows a rejected pair cannot be
//! re-used without one.
//! `initial_login_publishes_granted_refresh_presence` gives the conditional
//! metadata binding for any valid applied empty-store replacement, and the
//! concrete witness `initial_login_refresh_grant_publishes` establishes a
//! refresh-bearing grant transition that emits `Output::Publication`.
//! `use_is_safe`
//! proves a `Use` decision under the invariant satisfies the release guard and
//! releases only the current unretired generation. `retirement_is_permanent`
//! and `stale_rejection_preserves_store` establish retirement permanence and
//! stale-rejection non-interference. `invalidation_blocks_release` proves an
//! applied invalidation leaves no permitted release.
//!
//! The model does not describe HTTP, TLS, cryptography, filesystem durability,
//! or journald. Its external assumptions are GitHub's token and rotation
//! semantics, truthful clock adapters, exclusive-lock semantics, fresh random
//! generations as described above, and atomic old-or-new persistence of the
//! complete record, and fresh external grant identities: `step_grant` accepts
//! whatever pair the issuer supplies, so the model proves an observed grant is
//! consumed at most once and cannot be reused without a later grant event, not
//! that the external issuer supplies a distinct pair for each new grant. The
//! grant-provenance condition binds a replacement pair to the most recent grant
//! observed in the model; it does not authenticate that grant or prove
//! production's HTTP exchange. The production bridge is
//! exercised by the Rust tests in `repovec_core::github_oauth::lifecycle` and
//! `repovecd::github_token_lifecycle`, while `model_relation_tests` is only
//! sampled consistency against a separate transcription, not formal
//! equivalence.

mod github_token_lifecycle_model;
mod github_token_lifecycle_history;
mod github_token_lifecycle_trace;
mod github_token_lifecycle_proof;
mod github_token_lifecycle_mirror;
mod github_token_lifecycle_history_proof;
mod github_token_lifecycle_step_proof;
mod github_token_lifecycle_corollaries;
mod github_token_lifecycle_trace_proof;

fn main() {}
