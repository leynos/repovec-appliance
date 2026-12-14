//! Lifecycle events emitted to the journal through `tracing`.
//!
//! Each normal transition emits one event with a stable `event` field and the
//! credential generation as a correlation field. No event carries a token,
//! refresh secret, device code, user code, authorization header, or upstream
//! error body; failures are reported by a bounded category slug instead.

use repovec_core::github_oauth::lifecycle::CredentialGeneration;
use tracing::{info, warn};

/// Emits `token_loaded` after a durable record was read.
pub(super) fn token_loaded(generation: CredentialGeneration, status: &'static str) {
    info!(
        event = "token_loaded",
        credential_generation = %generation,
        status,
        "loaded a stored GitHub credential",
    );
}

/// Emits `token_expired` when a known deadline has been reached locally.
pub(super) fn token_expired(generation: CredentialGeneration, reason: &'static str) {
    info!(
        event = "token_expired",
        credential_generation = %generation,
        reason,
        "the stored GitHub credential reached its known deadline",
    );
}

/// Emits `token_rejected` for an authoritative rejection of the stored credential.
pub(super) fn token_rejected(generation: CredentialGeneration) {
    warn!(
        event = "token_rejected",
        credential_generation = %generation,
        reason = "authentication_rejected",
        "GitHub rejected the stored credential",
    );
}

/// Emits `refresh_started` after the durable refresh intent was committed.
pub(super) fn refresh_started(generation: CredentialGeneration) {
    info!(
        event = "refresh_started",
        credential_generation = %generation,
        "exchanging the stored refresh credential",
    );
}

/// Emits `refresh_succeeded` after the replacement was committed and rechecked.
pub(super) fn refresh_succeeded(generation: CredentialGeneration) {
    info!(
        event = "refresh_succeeded",
        credential_generation = %generation,
        outcome = "committed",
        "GitHub returned a replacement credential",
    );
}

/// Emits `refresh_failed` for a failed or uncertain refresh exchange.
pub(super) fn refresh_failed(generation: CredentialGeneration, reason: &'static str) {
    warn!(
        event = "refresh_failed",
        credential_generation = %generation,
        reason,
        "the refresh exchange did not produce a replacement",
    );
}

/// Emits `validation_uncertain` for a transport, timeout, or unexpected status.
pub(super) fn validation_uncertain(reason: &'static str) {
    warn!(
        event = "validation_uncertain",
        reason, "identity validation did not prove the stored credential usable",
    );
}

/// Emits `validation_accepted` when GitHub accepted the credential.
pub(super) fn validation_accepted(generation: CredentialGeneration) {
    info!(
        event = "validation_accepted",
        credential_generation = %generation,
        "GitHub accepted the stored credential",
    );
}

/// Emits `reauthentication_required` once the credential is retired.
pub(super) fn reauthentication_required(generation: CredentialGeneration, reason: &'static str) {
    info!(
        event = "reauthentication_required",
        credential_generation = %generation,
        reason,
        "a fresh GitHub device authorization is required",
    );
}

/// Emits `token_stored` after a committed credential became usable.
pub(super) fn token_stored(generation: CredentialGeneration, outcome: &'static str) {
    info!(
        event = "token_stored",
        credential_generation = %generation,
        outcome,
        "committed a usable GitHub credential",
    );
}

/// Emits `token_rejection_stale` for a report of a superseded generation.
pub(super) fn token_rejection_stale(
    reported: CredentialGeneration,
    current: Option<CredentialGeneration>,
) {
    info!(
        event = "token_rejection_stale",
        credential_generation = %reported,
        current_generation = current.map(|generation| generation.to_string()).as_deref().unwrap_or("none"),
        "ignored a rejection of a superseded GitHub credential",
    );
}

/// Emits `token_rejection_unrecorded` when the lease was busy for a report.
pub(super) fn token_rejection_unrecorded(reported: CredentialGeneration) {
    warn!(
        event = "token_rejection_unrecorded",
        credential_generation = %reported,
        reason = "lease_busy",
        "a GitHub credential rejection could not be recorded",
    );
}
