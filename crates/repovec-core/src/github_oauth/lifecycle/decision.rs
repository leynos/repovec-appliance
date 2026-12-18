//! Evidence, state, and outcome types for a lifecycle decision.
//!
//! A decision receives what the operation already knows (the loaded record and
//! any in-process witness) and the evidence gathered at one step (clock
//! readings, a validation result, and whether prompting is permitted). It
//! returns the next action; it never performs one.

use thiserror::Error;

use super::{CredentialGeneration, CredentialMetadata, TimeEvidence};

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
///     "must match"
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
/// assert_eq!(Witness::Witnessed, Witness::Witnessed, "witness must match");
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
/// assert_eq!(Prompting::Interactive, Prompting::Interactive, "must match");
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
///     "the value must match"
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
/// };
///
/// assert_eq!(
///     observation.prompting,
///     Prompting::NonInteractive,
///     "must match"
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
///     "the documented lifecycle decision or state must match"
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
    ///     "the documented lifecycle decision or state must match",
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
/// likewise commits `NeedsDeviceFlow` before returning.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::LifecycleDecision;
///
/// assert_eq!(LifecycleDecision::Use, LifecycleDecision::Use, "must match");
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
///     "the documented lifecycle decision or state must match",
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

/// Persisted status and identity a rejection report is compared with.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::{
///     CredentialGeneration,
///     CredentialStatus,
///     StoredIdentity,
/// };
///
/// let identity = StoredIdentity::new(CredentialStatus::Ready, CredentialGeneration::from_u128(1));
///
/// assert!(
///     identity.is_ready(),
///     "the documented lifecycle decision or state must match"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StoredIdentity {
    /// Status of the durable record.
    status: CredentialStatus,
    /// Generation currently recorded, whatever the status.
    generation: CredentialGeneration,
}

impl StoredIdentity {
    /// Creates the identity a rejection report is compared with.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::{
    ///     CredentialGeneration,
    ///     CredentialStatus,
    ///     StoredIdentity,
    /// };
    ///
    /// let identity = StoredIdentity::new(
    ///     CredentialStatus::Refreshing,
    ///     CredentialGeneration::from_u128(2),
    /// );
    ///
    /// assert_eq!(
    ///     identity.generation(),
    ///     CredentialGeneration::from_u128(2),
    ///     "the documented lifecycle decision or state must match"
    /// );
    /// ```
    #[must_use]
    pub const fn new(status: CredentialStatus, generation: CredentialGeneration) -> Self {
        Self { status, generation }
    }

    /// Returns the status of the durable record.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::{
    ///     CredentialGeneration,
    ///     CredentialStatus,
    ///     StoredIdentity,
    /// };
    ///
    /// let identity = StoredIdentity::new(
    ///     CredentialStatus::NeedsDeviceFlow,
    ///     CredentialGeneration::from_u128(3),
    /// );
    ///
    /// assert_eq!(
    ///     identity.status(),
    ///     CredentialStatus::NeedsDeviceFlow,
    ///     "the value must match"
    /// );
    /// ```
    #[must_use]
    pub const fn status(self) -> CredentialStatus { self.status }

    /// Returns the generation currently recorded.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::{
    ///     CredentialGeneration,
    ///     CredentialStatus,
    ///     StoredIdentity,
    /// };
    ///
    /// let identity = StoredIdentity::new(CredentialStatus::Ready, CredentialGeneration::from_u128(4));
    ///
    /// assert_eq!(
    ///     identity.generation(),
    ///     CredentialGeneration::from_u128(4),
    ///     "the documented lifecycle decision or state must match"
    /// );
    /// ```
    #[must_use]
    pub const fn generation(self) -> CredentialGeneration { self.generation }

    /// Returns whether the record currently holds a releasable credential.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::{
    ///     CredentialGeneration,
    ///     CredentialStatus,
    ///     StoredIdentity,
    /// };
    ///
    /// let identity = StoredIdentity::new(CredentialStatus::Ready, CredentialGeneration::from_u128(5));
    ///
    /// assert!(
    ///     identity.is_ready(),
    ///     "the documented lifecycle decision or state must match"
    /// );
    /// ```
    #[must_use]
    pub const fn is_ready(self) -> bool { matches!(self.status, CredentialStatus::Ready) }
}

/// How a rejection report applies to the stored record.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::RejectionDecision;
///
/// assert_eq!(
///     RejectionDecision::Superseded,
///     RejectionDecision::Superseded,
///     "the documented lifecycle decision or state must match"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RejectionDecision {
    /// Retire the stored credential by committing `NeedsDeviceFlow`.
    Retire,
    /// The named credential is already retired; commit nothing.
    AlreadyRetired,
    /// The named credential is not the stored one; leave the record unchanged.
    Superseded,
}
