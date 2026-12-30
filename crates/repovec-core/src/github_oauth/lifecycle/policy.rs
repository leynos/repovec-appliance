//! Branching rules for the pure lifecycle decision.
//!
//! This module holds the helpers behind [`super::decide_lifecycle`]: clock and
//! validation ordering, deadline checks, recovery selection, and the prompting
//! policy shared by recovery and unreleasable stored states. Each helper is
//! pure and returns a [`LifecycleDecision`] without performing its action.

use super::{
    CredentialMetadata,
    LifecycleDecision,
    LifecycleObservation,
    Prompting,
    ValidationEvidence,
    Witness,
};

/// Decides one step for a stored `Ready` credential.
///
/// Clock consistency is checked first, before any request could be sent.
/// Recovery and validation are then selected in the order the contract
/// requires, so an expired credential is never submitted for validation.
pub(super) fn decide_ready(
    metadata: &CredentialMetadata,
    witness: Witness,
    observation: &LifecycleObservation,
) -> LifecycleDecision {
    if let Err(error) = metadata.check_clock(observation.time) {
        return LifecycleDecision::FailClosed(error);
    }
    match observation.validation {
        ValidationEvidence::TransientFailure => LifecycleDecision::Retryable,
        ValidationEvidence::Rejected => decide_rejected(metadata, observation),
        ValidationEvidence::Accepted | ValidationEvidence::NotAttempted => {
            decide_usable_credential(metadata, witness, observation)
        }
    }
}

/// Selects recovery for an authoritative rejection.
///
/// Without an OAuth client identifier, refresh and device authorization cannot
/// run. A rejection that would otherwise enter recovery then rotates the
/// preserved pair to a fresh `Ready` generation with zero effective access
/// lifetime, so other witnesses for the rejected generation cannot release it
/// while a refresh credential stays available for a corrected invocation. A
/// non-interactive rejection without refresh still retires through
/// `ReauthenticationRequired`, which needs no client identifier.
fn decide_rejected(
    metadata: &CredentialMetadata,
    observation: &LifecycleObservation,
) -> LifecycleDecision {
    match metadata.refresh_usable(observation.time) {
        Err(error) => LifecycleDecision::FailClosed(error),
        Ok(true) if !observation.client_configured => LifecycleDecision::InvalidateRejected,
        Ok(true) => LifecycleDecision::Refresh,
        Ok(false)
            if !observation.client_configured
                && matches!(observation.prompting, Prompting::Interactive) =>
        {
            LifecycleDecision::InvalidateRejected
        }
        Ok(false) => device_or_reauth(observation),
    }
}

/// Decides whether a credential without a known expiry is released or checked.
///
/// A credential uses the local deadline first; only one that is apparently
/// usable is validated, and only when this process has no witness for it.
fn decide_usable_credential(
    metadata: &CredentialMetadata,
    witness: Witness,
    observation: &LifecycleObservation,
) -> LifecycleDecision {
    match metadata.access_usable(observation.time) {
        Err(error) => LifecycleDecision::FailClosed(error),
        Ok(false) => recover(metadata, observation),
        Ok(true) if is_releasable(observation.validation, witness) => LifecycleDecision::Use,
        Ok(true) => LifecycleDecision::Validate,
    }
}

/// Returns whether the evidence permits releasing the credential.
///
/// A just-accepted credential is releasable; an unvalidated one is releasable
/// only while this process holds a witness for its generation.
const fn is_releasable(validation: ValidationEvidence, witness: Witness) -> bool {
    matches!(validation, ValidationEvidence::Accepted) || matches!(witness, Witness::Witnessed)
}

/// Selects recovery for a credential that may not be used.
///
/// A refresh credential is preferred while its own deadline has not been
/// reached; otherwise the invocation either starts device authorization or
/// returns the typed reauthentication error.
fn recover(metadata: &CredentialMetadata, observation: &LifecycleObservation) -> LifecycleDecision {
    match metadata.refresh_usable(observation.time) {
        Err(error) => LifecycleDecision::FailClosed(error),
        Ok(true) if !observation.client_configured => LifecycleDecision::ConfigurationRequired,
        Ok(true) => LifecycleDecision::Refresh,
        Ok(false) => device_or_reauth(observation),
    }
}

/// Maps prompting permission onto device authorization when a client exists.
///
/// Device authorization requires a configured OAuth client; without one an
/// interactive invocation reports a configuration failure instead. A
/// non-interactive invocation reports that reauthentication is required, which
/// needs no client identifier.
pub(super) const fn device_or_reauth(observation: &LifecycleObservation) -> LifecycleDecision {
    match (observation.prompting, observation.client_configured) {
        (Prompting::Interactive, true) => LifecycleDecision::BeginDeviceFlow,
        (Prompting::Interactive, false) => LifecycleDecision::ConfigurationRequired,
        (Prompting::NonInteractive, _) => LifecycleDecision::ReauthenticationRequired,
    }
}
