//! Pure credential-lifecycle policy for stored GitHub user tokens.
//!
//! The appliance must never release a credential it knows to be expired,
//! rejected, or uncommitted, and a rotation must never be undone by a stale
//! rejection of its predecessor. Those promises are decided here, in a module
//! independent of clocks, HTTP, the filesystem, `serde`, and tracing, so the
//! whole decision surface is exercised directly and mirrored by a
//! machine-checked model.
//!
//! An invocation observes evidence in a fixed order: load the durable record,
//! check recorded clock evidence, apply known deadlines, validate only an
//! unknown but apparently usable credential, and recover by refresh or device
//! authorization. [`decide_lifecycle`] handles one step of that order;
//! [`decide_publication`] rechecks a replacement immediately before it may be
//! released; and [`decide_rejection`] maps an authoritative rejection report
//! onto the stored record.
//!
//! # Examples
//!
//! ```
//! use std::time::Duration;
//!
//! use repovec_core::github_oauth::lifecycle::{
//!     CredentialGeneration,
//!     CredentialLifetime,
//!     CredentialMetadata,
//!     LifecycleDecision,
//!     LifecycleObservation,
//!     LifecycleState,
//!     Prompting,
//!     TimeEvidence,
//!     UnixSeconds,
//!     ValidationEvidence,
//!     Witness,
//!     decide_lifecycle,
//! };
//!
//! let metadata = CredentialMetadata::new(
//!     CredentialGeneration::from_u128(1),
//!     UnixSeconds::new(100),
//!     CredentialLifetime {
//!         access: Some(Duration::from_secs(60)),
//!         refresh: None,
//!     },
//!     false,
//! );
//! let state = LifecycleState::Ready {
//!     metadata,
//!     witness: Witness::Unwitnessed,
//! };
//! let observation = LifecycleObservation {
//!     time: TimeEvidence::at(UnixSeconds::new(200)),
//!     validation: ValidationEvidence::NotAttempted,
//!     prompting: Prompting::NonInteractive,
//!     client_configured: true,
//! };
//!
//! // The known deadline has passed, so no validation request is sent.
//! assert_eq!(
//!     decide_lifecycle(&state, &observation),
//!     LifecycleDecision::ReauthenticationRequired,
//!     "a known-expired credential without refresh requires a fresh login",
//! );
//! ```

mod credentials;
mod decision;
mod ports;
mod rejection;
mod types;
mod usability;

#[cfg(test)]
mod client_availability_tests;
#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod trace_model;

pub use credentials::{IssuedCredential, ReadyCredential};
pub use decision::{
    CredentialStatus,
    LifecycleDecision,
    LifecycleError,
    LifecycleObservation,
    LifecycleState,
    Prompting,
    ValidationEvidence,
    Witness,
};
pub use ports::{ClockError, GenerationError, GenerationSource, WallClock};
pub use rejection::{RejectionDecision, StoredIdentity};
pub use types::{
    CredentialGeneration,
    CredentialLifetime,
    CredentialMetadata,
    RefreshToken,
    TimeEvidence,
    UnixSeconds,
};

/// Decides the next lifecycle step from the state and evidence gathered so far.
///
/// The order of the checks is part of the contract. A stored `Ready` credential
/// has its recorded clock evidence checked before any request could be sent, so
/// a wall clock earlier than stored evidence fails closed. A transient
/// validation failure returns [`LifecycleDecision::Retryable`] and changes
/// nothing. An authoritative
/// rejection, or a known deadline that has been reached, starts recovery; a
/// known-expired credential is never returned for validation. Only a
/// credential with a witness, or one that has just been accepted, is released.
///
/// # Examples
///
/// ```
/// use std::time::Duration;
///
/// use repovec_core::github_oauth::lifecycle::{
///     CredentialGeneration,
///     CredentialLifetime,
///     CredentialMetadata,
///     LifecycleDecision,
///     LifecycleObservation,
///     LifecycleState,
///     Prompting,
///     TimeEvidence,
///     UnixSeconds,
///     ValidationEvidence,
///     Witness,
///     decide_lifecycle,
/// };
///
/// let metadata = CredentialMetadata::new(
///     CredentialGeneration::from_u128(1),
///     UnixSeconds::new(100),
///     CredentialLifetime {
///         access: Some(Duration::from_secs(60)),
///         refresh: None,
///     },
///     false,
/// );
/// let observation = LifecycleObservation {
///     time: TimeEvidence::at(UnixSeconds::new(120)),
///     validation: ValidationEvidence::NotAttempted,
///     prompting: Prompting::Interactive,
///     client_configured: true,
/// };
///
/// // An unwitnessed credential that is not known-expired must be validated.
/// assert_eq!(
///     decide_lifecycle(
///         &LifecycleState::Ready {
///             metadata,
///             witness: Witness::Unwitnessed,
///         },
///         &observation,
///     ),
///     LifecycleDecision::Validate,
///     "an unwitnessed, unexpired credential must be validated",
/// );
/// ```
#[must_use]
pub fn decide_lifecycle(
    state: &LifecycleState,
    observation: &LifecycleObservation,
) -> LifecycleDecision {
    match state {
        LifecycleState::Empty | LifecycleState::NeedsDeviceFlow | LifecycleState::Refreshing => {
            prompt_or_reauth(observation.prompting)
        }
        LifecycleState::Ready { metadata, witness } => {
            decide_ready(metadata, *witness, observation)
        }
    }
}

/// Decides one step for a stored `Ready` credential.
///
/// Clock consistency is checked first, before any request could be sent.
/// Recovery and validation are then selected in the order the contract
/// requires, so an expired credential is never submitted for validation.
fn decide_ready(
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
        Ok(false) => prompt_or_reauth(observation.prompting),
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
        Ok(true) => LifecycleDecision::Refresh,
        Ok(false) => prompt_or_reauth(observation.prompting),
    }
}

/// Maps the prompting permission onto the device-authorization outcomes.
///
/// Adapters that have already established a credential needs recovery use this
/// to apply the same prompt-or-reauthentication choice as
/// [`decide_lifecycle`], instead of duplicating the policy themselves.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::{LifecycleDecision, Prompting, prompt_or_reauth};
///
/// assert_eq!(
///     prompt_or_reauth(Prompting::Interactive),
///     LifecycleDecision::BeginDeviceFlow,
///     "an interactive invocation may start device authorization",
/// );
/// assert_eq!(
///     prompt_or_reauth(Prompting::NonInteractive),
///     LifecycleDecision::ReauthenticationRequired,
///     "a non-interactive invocation must require a fresh login",
/// );
/// ```
#[must_use]
pub const fn prompt_or_reauth(prompting: Prompting) -> LifecycleDecision {
    match prompting {
        Prompting::Interactive => LifecycleDecision::BeginDeviceFlow,
        Prompting::NonInteractive => LifecycleDecision::ReauthenticationRequired,
    }
}

/// Rechecks a freshly committed replacement immediately before release.
///
/// Both advertised lifetimes are rechecked against the latest clock evidence
/// after all network and storage work. A replacement already expired at that
/// point, or one whose metadata cannot be interpreted, is never released.
///
/// # Errors
///
/// Returns [`LifecycleError::ClockInconsistent`] when the wall clock precedes
/// recorded evidence, [`LifecycleError::InvalidMetadata`] when a lifetime
/// cannot be added to the issuance time, and
/// [`LifecycleError::UnusableReplacement`] when either advertised lifetime has
/// been reached.
///
/// # Examples
///
/// ```
/// use std::time::Duration;
///
/// use repovec_core::github_oauth::lifecycle::{
///     CredentialGeneration,
///     CredentialLifetime,
///     CredentialMetadata,
///     LifecycleError,
///     TimeEvidence,
///     UnixSeconds,
///     decide_publication,
/// };
///
/// let metadata = CredentialMetadata::new(
///     CredentialGeneration::from_u128(1),
///     UnixSeconds::new(100),
///     CredentialLifetime {
///         access: Some(Duration::from_secs(60)),
///         refresh: None,
///     },
///     false,
/// );
///
/// assert_eq!(
///     decide_publication(&metadata, TimeEvidence::at(UnixSeconds::new(120))),
///     Ok(()),
///     "an unexpired replacement within its lifetime must publish cleanly",
/// );
/// assert_eq!(
///     decide_publication(&metadata, TimeEvidence::at(UnixSeconds::new(160))),
///     Err(LifecycleError::UnusableReplacement),
///     "a replacement past its deadline must be rejected for publication",
/// );
/// ```
pub fn decide_publication(
    metadata: &CredentialMetadata,
    time: TimeEvidence,
) -> Result<(), LifecycleError> {
    metadata.check_clock(time)?;
    if metadata.any_lifetime_reached(time)? {
        return Err(LifecycleError::UnusableReplacement);
    }
    Ok(())
}

/// Maps an authoritative rejection report onto the stored record.
///
/// A report retires only the generation it names. A different generation is
/// superseded and leaves the record untouched, so a rejection of a rotated-out
/// credential cannot undo the rotation. A named generation that is already
/// retired is an idempotent no-op.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::{
///     CredentialGeneration,
///     CredentialStatus,
///     RejectionDecision,
///     StoredIdentity,
///     decide_rejection,
/// };
///
/// let stored = StoredIdentity::new(CredentialStatus::Ready, CredentialGeneration::from_u128(2));
///
/// // A report naming the previous generation must not retire the current one.
/// assert_eq!(
///     decide_rejection(Some(stored), CredentialGeneration::from_u128(1),),
///     RejectionDecision::Superseded,
///     "a rejection naming another generation must be superseded",
/// );
/// ```
#[must_use]
pub fn decide_rejection(
    stored: Option<StoredIdentity>,
    reported: CredentialGeneration,
) -> RejectionDecision {
    match stored {
        Some(identity) if identity.generation() != reported => RejectionDecision::Superseded,
        Some(identity) if identity.is_ready() => RejectionDecision::Retire,
        Some(_) => RejectionDecision::AlreadyRetired,
        None => RejectionDecision::Superseded,
    }
}
