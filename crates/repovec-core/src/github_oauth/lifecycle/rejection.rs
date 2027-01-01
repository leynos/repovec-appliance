//! Stored identity and outcome types for rejection reports.
//!
//! A rejection report names a generation. The durable record, not the report,
//! determines whether that generation is retired, already retired, or
//! superseded by a newer credential.

use super::{CredentialGeneration, decision::CredentialStatus};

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
/// assert!(identity.is_ready(), "a Ready identity must report ready");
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
    ///     "the stored identity must retain its generation"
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
    ///     "the stored identity must return its recorded status"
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
    ///     "the stored identity must return its recorded generation"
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
    /// assert!(identity.is_ready(), "a Ready identity must report ready");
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
///     "a superseded rejection must equal the Superseded variant"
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
