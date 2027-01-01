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

use super::witness::WitnessRegistryError;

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
///     "a BeforeEpoch clock error must display its unusable-clock message",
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
    /// Refresh or device authorization needs an OAuth client identifier.
    #[error("GitHub OAuth client identifier is not configured")]
    ClientNotConfigured,
    /// The request configuration was rejected without consuming a credential.
    #[error("the GitHub request configuration was rejected: {reason}")]
    Request {
        /// Stable, secret-free reason.
        reason: &'static str,
    },
    /// The in-process witness registry could not be accessed safely.
    #[error("the in-process witness registry is unusable")]
    Witness(#[source] WitnessRegistryError),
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
///     "the Busy failure must display the lease-held message",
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

impl<StoreError, OAuthError> LifecycleFailure<StoreError, OAuthError>
where
    StoreError: std::error::Error + Send + Sync + 'static,
    OAuthError: std::error::Error + Send + Sync + 'static,
{
    /// Returns the stable, bounded category recorded in diagnostics.
    ///
    /// The category is what a journal reader correlates; unlike [`Display`], it
    /// never varies with an adapter's internal message. Operators use it to
    /// tell "retry later" apart from "log in again".
    ///
    /// [`Display`]: std::fmt::Display
    ///
    /// # Examples
    ///
    /// ```
    /// use std::convert::Infallible;
    ///
    /// use repovecd::github_token_lifecycle::{LifecycleCategory, LifecycleFailure};
    ///
    /// let failure: LifecycleFailure<Infallible, Infallible> = LifecycleFailure::Busy;
    ///
    /// assert_eq!(
    ///     failure.category(),
    ///     LifecycleCategory::Busy,
    ///     "the Busy failure must report the Busy category"
    /// );
    /// ```
    #[must_use]
    pub const fn category(&self) -> LifecycleCategory {
        match self {
            Self::Busy => LifecycleCategory::Busy,
            Self::ReauthenticationRequired => LifecycleCategory::ReauthenticationRequired,
            Self::Retryable => LifecycleCategory::Retryable,
            Self::Storage(_) => LifecycleCategory::Storage,
            Self::Policy(_) => LifecycleCategory::Policy,
            Self::Terminal(_) => LifecycleCategory::Terminal,
            Self::DeviceFlowOAuth(_) => LifecycleCategory::DeviceFlowOAuth,
            Self::Configuration(_) => LifecycleCategory::Configuration,
            Self::Cancelled => LifecycleCategory::Cancelled,
            Self::BudgetExceeded => LifecycleCategory::BudgetExceeded,
        }
    }
}

/// Bounded failure categories of one lifecycle invocation.
///
/// A category is a stable, low-cardinality label safe to put in a journal
/// field or a `metrics` label. It carries no adapter text, token, or path.
///
/// # Examples
///
/// ```
/// use repovecd::github_token_lifecycle::LifecycleCategory;
///
/// assert_eq!(
///     LifecycleCategory::Busy.as_str(),
///     "busy",
///     "the Busy category must use the slug 'busy'"
/// );
/// assert!(
///     LifecycleCategory::Retryable.is_retryable(),
///     "the Retryable category must report itself retryable"
/// );
/// assert!(
///     !LifecycleCategory::ReauthenticationRequired.is_retryable(),
///     "the ReauthenticationRequired category must not report itself retryable"
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LifecycleCategory {
    /// Another operation holds the exclusive lease.
    Busy,
    /// The stored credential requires a fresh device authorization.
    ReauthenticationRequired,
    /// A transient failure changed nothing; retry later.
    Retryable,
    /// The durable record could not be read or written.
    Storage,
    /// The pure policy failed closed.
    Policy,
    /// The device flow ended without a token.
    Terminal,
    /// The device-flow adapter failed.
    DeviceFlowOAuth,
    /// An injected adapter is unusable.
    Configuration,
    /// The caller's cancellation signal fired.
    Cancelled,
    /// The operation budget was exhausted.
    BudgetExceeded,
}

impl LifecycleCategory {
    /// Returns the stable slug recorded in diagnostics and the journal.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovecd::github_token_lifecycle::LifecycleCategory;
    ///
    /// assert_eq!(
    ///     LifecycleCategory::ReauthenticationRequired.as_str(),
    ///     "reauthentication_required",
    ///     "the ReauthenticationRequired category must use its documented slug",
    /// );
    /// ```
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::ReauthenticationRequired => "reauthentication_required",
            Self::Retryable => "retryable",
            Self::Storage => "storage",
            Self::Policy => "policy",
            Self::Terminal => "terminal",
            Self::DeviceFlowOAuth => "device_flow_oauth",
            Self::Configuration => "configuration",
            Self::Cancelled => "cancelled",
            Self::BudgetExceeded => "budget_exceeded",
        }
    }

    /// Returns whether retrying later, without logging in again, may succeed.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovecd::github_token_lifecycle::LifecycleCategory;
    ///
    /// assert!(
    ///     LifecycleCategory::Busy.is_retryable(),
    ///     "the Busy category must report itself retryable"
    /// );
    /// assert!(
    ///     !LifecycleCategory::Storage.is_retryable(),
    ///     "the Storage category must not report itself retryable"
    /// );
    /// assert!(
    ///     !LifecycleCategory::DeviceFlowOAuth.is_retryable(),
    ///     "a device-flow OAuth failure needs a fresh authorization, not a retry"
    /// );
    /// ```
    #[must_use]
    pub const fn is_retryable(self) -> bool { matches!(self, Self::Busy | Self::Retryable) }
}

impl std::fmt::Display for LifecycleCategory {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}
