//! Application ports for the GitHub token lifecycle operation.
//!
//! A [`CredentialSession`] is a held exclusive lease: the operation never
//! acquires or releases it, so no write can be in flight after the lease is
//! released. [`CredentialHttp`] is the network boundary. [`Cancellation`] is
//! the cooperative stop signal checked between steps.

use std::time::{Duration, Instant};

use repovec_core::github_oauth::{
    AccessToken,
    ClientId,
    IssuedCredential,
    lifecycle::{CredentialMetadata, CredentialStatus, RefreshToken},
};
use thiserror::Error;

/// A durable record loaded under the lease.
///
/// # Examples
///
/// ```
/// use repovecd::github_token_lifecycle::LoadedCredential;
///
/// assert_eq!(
///     LoadedCredential::Missing,
///     LoadedCredential::Missing,
///     "a missing record must equal the Missing variant"
/// );
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LoadedCredential {
    /// No record exists.
    Missing,
    /// A bare bearer written before the versioned record.
    Legacy(AccessToken),
    /// A versioned record and its durable status.
    Versioned {
        /// Durable status.
        status: CredentialStatus,
        /// Secrets and advertised lifetimes.
        credential: IssuedCredential,
        /// Persisted metadata.
        metadata: CredentialMetadata,
    },
}

/// A record the operation commits under the lease.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::{
///     AccessToken,
///     IssuedCredential,
///     lifecycle::{
///         CredentialGeneration,
///         CredentialLifetime,
///         CredentialMetadata,
///         CredentialStatus,
///         UnixSeconds,
///     },
/// };
/// use repovecd::github_token_lifecycle::CommittedCredential;
///
/// let lifetime = CredentialLifetime::default();
/// let committed = CommittedCredential {
///     status: CredentialStatus::Ready,
///     credential: IssuedCredential {
///         access_token: AccessToken::new("gho_secret", ["repo"]),
///         refresh_token: None,
///         lifetime,
///     },
///     metadata: CredentialMetadata::new(
///         CredentialGeneration::from_u128(1),
///         UnixSeconds::new(100),
///         lifetime,
///         false,
///     ),
/// };
///
/// assert_eq!(
///     committed.status,
///     CredentialStatus::Ready,
///     "the committed record must carry the documented Ready status"
/// );
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommittedCredential {
    /// Durable status to record.
    pub status: CredentialStatus,
    /// Secrets to persist.
    pub credential: IssuedCredential,
    /// Metadata to persist.
    pub metadata: CredentialMetadata,
}

/// Durable credential operations available while the lease is held.
///
/// # Examples
///
/// ```
/// use std::convert::Infallible;
///
/// use repovecd::github_token_lifecycle::{
///     CommittedCredential,
///     CredentialSession,
///     LoadedCredential,
/// };
///
/// struct EmptySession;
///
/// impl CredentialSession for EmptySession {
///     type Error = Infallible;
///
///     fn load(&self, _deadline: std::time::Instant) -> Result<LoadedCredential, Self::Error> {
///         Ok(LoadedCredential::Missing)
///     }
///
///     fn commit(
///         &self,
///         _record: &CommittedCredential,
///         _deadline: std::time::Instant,
///     ) -> Result<(), Self::Error> {
///         Ok(())
///     }
///
///     fn preserve_corrupt(&self, _deadline: std::time::Instant) -> Result<(), Self::Error> {
///         Ok(())
///     }
/// }
///
/// assert_eq!(
///     EmptySession
///         .load(std::time::Instant::now())
///         .expect("the empty session always loads"),
///     LoadedCredential::Missing,
///     "an empty session must load as Missing",
/// );
/// ```
pub trait CredentialSession {
    /// Error returned by the store adapter.
    type Error: std::error::Error + Send + Sync + 'static;

    /// Loads the durable record before `deadline`.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when the record cannot be read.
    fn load(&self, deadline: Instant) -> Result<LoadedCredential, Self::Error>;

    /// Commits a record atomically before `deadline`.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when the record cannot be written.
    fn commit(&self, record: &CommittedCredential, deadline: Instant) -> Result<(), Self::Error>;

    /// Preserves a corrupt record under an exclusive sibling backup name
    /// before `deadline`.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when the record cannot be preserved.
    fn preserve_corrupt(&self, deadline: Instant) -> Result<(), Self::Error>;
}

/// Outcome of a refresh exchange the adapter could complete.
///
/// # Examples
///
/// ```
/// use repovecd::github_token_lifecycle::RefreshOutcome;
///
/// assert_eq!(
///     RefreshOutcome::Rejected,
///     RefreshOutcome::Rejected,
///     "a rejected refresh must equal the Rejected variant"
/// );
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RefreshOutcome {
    /// GitHub returned a replacement pair.
    Refreshed(IssuedCredential),
    /// GitHub rejected the refresh credential as invalid or expired.
    Rejected,
}

/// Outcome of one identity validation request.
///
/// # Examples
///
/// ```
/// use repovecd::github_token_lifecycle::ValidationOutcome;
///
/// assert_eq!(
///     ValidationOutcome::Accepted,
///     ValidationOutcome::Accepted,
///     "an accepted validation must equal the Accepted variant"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValidationOutcome {
    /// GitHub accepted the credential.
    Accepted,
    /// GitHub rejected the credential with an authenticated `401`.
    Rejected,
}

/// Errors returned by the HTTP boundary.
///
/// # Examples
///
/// ```
/// use repovecd::github_token_lifecycle::HttpError;
///
/// assert_eq!(
///     HttpError::Configuration {
///         reason: "bad client"
///     }
///     .to_string(),
///     "the GitHub request configuration was rejected: bad client",
///     "a configuration failure must display its reason",
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum HttpError {
    /// The exchange outcome is unknown; the credential pair must be retired.
    #[error("the GitHub request outcome is uncertain")]
    Uncertain,
    /// The request configuration was rejected without consuming a credential.
    #[error("the GitHub request configuration was rejected: {reason}")]
    Configuration {
        /// Stable, secret-free reason.
        reason: &'static str,
    },
}

/// The network operations one lifecycle invocation may perform.
///
/// # Examples
///
/// ```
/// use std::time::{Duration, Instant};
///
/// use repovec_core::github_oauth::{AccessToken, ClientId, lifecycle::RefreshToken};
/// use repovecd::github_token_lifecycle::{
///     CredentialHttp,
///     HttpError,
///     RefreshOutcome,
///     ValidationOutcome,
/// };
///
/// struct Offline;
///
/// impl CredentialHttp for Offline {
///     fn refresh(
///         &self,
///         _client_id: &ClientId,
///         _refresh_token: &RefreshToken,
///         _timeout: Duration,
///     ) -> Result<RefreshOutcome, HttpError> {
///         Err(HttpError::Uncertain)
///     }
///
///     fn validate(
///         &self,
///         _token: &AccessToken,
///         _timeout: Duration,
///     ) -> Result<ValidationOutcome, HttpError> {
///         Err(HttpError::Uncertain)
///     }
/// }
///
/// assert_eq!(
///     Offline.validate(&AccessToken::new("gho", ["repo"]), Duration::from_secs(1)),
///     Err(HttpError::Uncertain),
///     "an offline validation must surface the uncertain outcome",
/// );
/// ```
pub trait CredentialHttp {
    /// Exchanges the refresh credential once within `timeout`.
    ///
    /// # Errors
    ///
    /// Returns [`HttpError`] when the outcome is uncertain or the request is
    /// misconfigured. A terminal rejection is an [`RefreshOutcome`].
    fn refresh(
        &self,
        client_id: &ClientId,
        refresh_token: &RefreshToken,
        timeout: Duration,
    ) -> Result<RefreshOutcome, HttpError>;

    /// Sends one minimal identity request within `timeout`.
    ///
    /// # Errors
    ///
    /// Returns [`HttpError`] when the outcome is uncertain or the request is
    /// misconfigured.
    fn validate(
        &self,
        token: &AccessToken,
        timeout: Duration,
    ) -> Result<ValidationOutcome, HttpError>;
}

/// Cooperative cancellation checked between lifecycle steps.
///
/// # Examples
///
/// ```
/// use repovecd::github_token_lifecycle::{Cancellation, NeverCancelled};
///
/// assert!(
///     !NeverCancelled.is_cancelled(),
///     "the never-cancelled source must report no cancellation"
/// );
/// ```
pub trait Cancellation {
    /// Returns whether the caller has requested cancellation.
    fn is_cancelled(&self) -> bool;
}

/// Cancellation source that never fires.
#[derive(Clone, Copy, Debug, Default)]
pub struct NeverCancelled;

impl Cancellation for NeverCancelled {
    fn is_cancelled(&self) -> bool { false }
}
