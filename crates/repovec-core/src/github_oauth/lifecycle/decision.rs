//! Evidence, state, and outcome types for a lifecycle decision.
//!
//! A decision receives what the operation already knows (the loaded record and
//! any in-process witness) and the evidence gathered at one step (clock
//! readings, a validation result, and whether prompting is permitted). It
//! returns the next action; it never performs one.

use thiserror::Error;

use super::{CredentialMetadata, TimeEvidence};

/// Durable status of the stored credential record.
///
/// `Ready` means durably stored, not necessarily unexpired. `Refreshing` and
/// `NeedsDeviceFlow` both forbid releasing the stored pair; they differ in why
/// recovery was required.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::CredentialStatus;
///
/// assert_eq!(
///     CredentialStatus::Ready,
///     CredentialStatus::Ready,
///     "a stored Ready status must compare equal to Ready"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CredentialStatus {
    /// A durably stored credential that may be usable.
    Ready,
    /// A refresh was durably intended; the stored pair may be unusable.
    Refreshing,
    /// The stored credential was retired; device authorization is required.
    NeedsDeviceFlow,
}

/// In-process evidence that a credential generation was accepted.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::Witness;
///
/// assert_eq!(Witness::Witnessed, Witness::Witnessed, "expected Witnessed");
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Witness {
    /// This process committed or validated the generation and saw no rejection.
    Witnessed,
    /// The credential came from storage and has no in-process evidence yet.
    Unwitnessed,
}

/// Whether an invocation is allowed to prompt for device authorization.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::Prompting;
///
/// assert_eq!(
///     Prompting::Interactive,
///     Prompting::Interactive,
///     "an interactive invocation must compare equal to Interactive"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Prompting {
    /// The invocation may present the existing device-login prompt.
    Interactive,
    /// The invocation must return a typed reauthentication error instead.
    NonInteractive,
}

/// Result of one live identity check in this invocation.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::ValidationEvidence;
///
/// assert_eq!(
///     ValidationEvidence::Rejected,
///     ValidationEvidence::Rejected,
///     "a rejected validation must equal the Rejected variant"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValidationEvidence {
    /// No validation has run in this invocation.
    NotAttempted,
    /// GitHub accepted the credential and established a witness.
    Accepted,
    /// GitHub rejected the credential with an authenticated `401`.
    Rejected,
    /// A transport, timeout, `403`, `429`, or `5xx` failure; nothing is proved.
    TransientFailure,
}

/// Evidence gathered for one lifecycle decision.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::{
///     LifecycleObservation,
///     Prompting,
///     TimeEvidence,
///     UnixSeconds,
///     ValidationEvidence,
/// };
///
/// let observation = LifecycleObservation {
///     time: TimeEvidence::at(UnixSeconds::new(100)),
///     validation: ValidationEvidence::NotAttempted,
///     prompting: Prompting::NonInteractive,
///     client_configured: true,
/// };
///
/// let prompting = observation.prompting;
/// assert_eq!(
///     prompting,
///     Prompting::NonInteractive,
///     "observation keeps prompting mode"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LifecycleObservation {
    /// Clock evidence for this decision.
    pub time: TimeEvidence,
    /// Live validation result, when one has run in this invocation.
    pub validation: ValidationEvidence,
    /// Whether the invocation may prompt for device authorization.
    pub prompting: Prompting,
    /// Whether an OAuth client identifier is configured for recovery.
    ///
    /// Refresh and device authorization cannot run without one. An expired or
    /// rejected credential that would need a client then selects
    /// [`LifecycleDecision::ConfigurationRequired`] or
    /// [`LifecycleDecision::InvalidateRejected`] instead of an impossible
    /// external exchange; a non-interactive run can still report
    /// [`LifecycleDecision::ReauthenticationRequired`].
    pub client_configured: bool,
}

/// What one invocation knows about the stored credential before deciding.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::LifecycleState;
///
/// let state = LifecycleState::Empty;
///
/// assert!(
///     !matches!(state, LifecycleState::Ready { .. }),
///     "an Empty state must not match the Ready variant"
/// );
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LifecycleState {
    /// No stored credential exists.
    Empty,
    /// A stored `Ready` credential with its metadata and witness.
    Ready {
        /// Persisted metadata of the stored credential.
        metadata: CredentialMetadata,
        /// In-process evidence for this generation.
        witness: Witness,
    },
    /// The durable record records an unfinished refresh.
    Refreshing,
    /// The durable record records a retired credential.
    NeedsDeviceFlow,
}

impl LifecycleState {
    /// Returns the state a loaded record's status describes.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::{CredentialStatus, LifecycleState};
    ///
    /// assert_eq!(
    ///     LifecycleState::from_status(CredentialStatus::NeedsDeviceFlow, None),
    ///     Some(LifecycleState::NeedsDeviceFlow),
    ///     "a NeedsDeviceFlow status must map to the NeedsDeviceFlow state",
    /// );
    /// ```
    #[must_use]
    pub const fn from_status(
        status: CredentialStatus,
        ready: Option<CredentialMetadata>,
    ) -> Option<Self> {
        match (status, ready) {
            (CredentialStatus::Ready, Some(metadata)) => Some(Self::Ready {
                metadata,
                witness: Witness::Unwitnessed,
            }),
            (CredentialStatus::Ready, None) => None,
            (CredentialStatus::Refreshing, _) => Some(Self::Refreshing),
            (CredentialStatus::NeedsDeviceFlow, _) => Some(Self::NeedsDeviceFlow),
        }
    }
}

/// Next action the operation must take.
///
/// `Refresh` and `BeginDeviceFlow` each require a durable intent commit before
/// their external effect: `Refreshing` before the refresh request, and
/// `NeedsDeviceFlow` before device authorization. `ReauthenticationRequired`
/// likewise commits `NeedsDeviceFlow` before returning. `InvalidateRejected`
/// rotates a rejected generation to a fresh `Ready` record whose effective
/// access lifetime is zero, keeping any refresh credential for a corrected
/// retry without making the rejected access token releasable.
/// `ConfigurationRequired` reports that refresh or device authorization needs
/// an OAuth client identifier that is not configured, changing nothing.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::LifecycleDecision;
///
/// let decision = LifecycleDecision::Use;
/// assert_eq!(decision, LifecycleDecision::Use, "the decision stays Use");
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LifecycleDecision {
    /// Release the stored credential to the caller.
    Use,
    /// Send one minimal authenticated identity request.
    Validate,
    /// Commit `Refreshing`, then exchange the refresh credential once.
    Refresh,
    /// Commit `NeedsDeviceFlow`, then run one device authorization.
    BeginDeviceFlow,
    /// Commit `NeedsDeviceFlow`, then report that login is required.
    ReauthenticationRequired,
    /// Rotate a rejected generation to a fresh unreleasable `Ready` record.
    InvalidateRejected,
    /// Refresh or device authorization needs an unconfigured OAuth client.
    ConfigurationRequired,
    /// A transient failure changed nothing; retry later.
    Retryable,
    /// Fail closed without releasing or changing anything.
    FailClosed(LifecycleError),
}

/// Typed lifecycle failures that fail closed.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::LifecycleError;
///
/// assert_eq!(
///     LifecycleError::ClockInconsistent.to_string(),
///     "the wall clock precedes recorded credential evidence",
///     "a clock-inconsistent error must display its documented message",
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum LifecycleError {
    /// The wall clock precedes recorded issuance or observation evidence.
    #[error("the wall clock precedes recorded credential evidence")]
    ClockInconsistent,
    /// A stored or advertised lifetime cannot be interpreted.
    #[error("the credential metadata is invalid")]
    InvalidMetadata,
    /// A replacement was already expired at its publication check.
    #[error("the replacement credential was already expired")]
    UnusableReplacement,
}
