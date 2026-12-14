//! Typed failures returned by the token lifecycle operation.
//!
//! Every failure is a category the caller can act on: busy asks for a retry
//! after the active operation; retryable asks for a later attempt without a
//! login; reauthentication-required means device authorization is needed; a
//! storage or policy failure changed nothing that could be released; and a
//! cancelled or budget-exceeded invocation released nothing.

use repovec_core::github_oauth::{
    TerminalDeviceFlowError,
    lifecycle::{ClockError, GenerationError, LifecycleError},
};
use thiserror::Error;

/// Configuration failures from the lifecycle's injected adapters.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::ClockError;
/// use repovecd::github_token_lifecycle::ConfigurationError;
///
/// assert_eq!(
///     ConfigurationError::Clock(ClockError::BeforeEpoch).to_string(),
///     "the system clock is unusable",
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum ConfigurationError {
    /// The wall clock cannot supply a representable instant.
    #[error("the system clock is unusable")]
    Clock(#[source] ClockError),
    /// The random source cannot supply a generation.
    #[error("a credential generation could not be generated")]
    Generation(#[source] GenerationError),
    /// The request configuration was rejected without consuming a credential.
    #[error("the GitHub request configuration was rejected: {reason}")]
    Request {
        /// Stable, secret-free reason.
        reason: &'static str,
    },
}

/// Failure categories returned by one lifecycle invocation.
///
/// # Examples
///
/// ```
/// use std::convert::Infallible;
///
/// use repovecd::github_token_lifecycle::LifecycleFailure;
///
/// let failure: LifecycleFailure<Infallible, Infallible> = LifecycleFailure::Busy;
///
/// assert_eq!(
///     failure.to_string(),
///     "another GitHub credential operation holds the lease",
/// );
/// ```
#[derive(Debug, Error)]
pub enum LifecycleFailure<StoreError, OAuthError>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
{
    /// Another operation holds the exclusive lease.
    #[error("another GitHub credential operation holds the lease")]
    Busy,
    /// The stored credential requires a fresh device authorization.
    #[error("the stored GitHub credential requires reauthentication")]
    ReauthenticationRequired,
    /// A transient failure changed nothing; retry later.
    #[error("the GitHub credential could not be validated; retry later")]
    Retryable,
    /// The durable credential record could not be read or written.
    #[error("the GitHub credential could not be stored")]
    Storage(#[source] StoreError),
    /// The pure policy failed closed.
    #[error("the GitHub token lifecycle policy failed closed")]
    Policy(#[source] LifecycleError),
    /// The device flow reached a terminal response without a token.
    #[error("the GitHub device flow ended without a token")]
    Terminal(#[source] TerminalDeviceFlowError),
    /// The device-flow HTTP adapter failed.
    #[error("the GitHub device-flow request failed")]
    DeviceFlowOAuth(#[source] OAuthError),
    /// An injected adapter is unusable.
    #[error("the GitHub credential configuration is unusable")]
    Configuration(#[source] ConfigurationError),
    /// The caller's cancellation signal fired at a step boundary.
    #[error("the operation was cancelled")]
    Cancelled,
    /// The operation budget was exhausted before a step could start.
    #[error("the operation budget was exhausted")]
    BudgetExceeded,
}
