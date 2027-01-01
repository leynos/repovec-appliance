//! Ports the lifecycle operation needs from the runtime.
//!
//! Both ports are deliberately tiny. The wall clock supplies the only
//! non-monotonic evidence the policy accepts, and the generation source
//! supplies the opaque identity a commit assigns. Production adapters live in
//! `repovecd`; tests supply deterministic implementations.

use thiserror::Error;

use super::{CredentialGeneration, UnixSeconds};

/// Errors returned by a wall-clock adapter.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::ClockError;
///
/// assert_eq!(
///     ClockError::BeforeEpoch.to_string(),
///     "the system clock is set before the Unix epoch",
///     "a before-epoch clock error must display its documented message",
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum ClockError {
    /// The system clock reports a time before the Unix epoch.
    #[error("the system clock is set before the Unix epoch")]
    BeforeEpoch,
    /// The system clock reports a time the domain cannot represent.
    #[error("the system clock is outside the representable range")]
    OutOfRange,
}

/// Wall-clock source for lifecycle decisions.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::{ClockError, UnixSeconds, WallClock};
///
/// struct Fixed;
///
/// impl WallClock for Fixed {
///     fn now(&self) -> Result<UnixSeconds, ClockError> { Ok(UnixSeconds::new(1_700_000_000)) }
/// }
///
/// assert_eq!(
///     Fixed.now().expect("the fixed clock always succeeds"),
///     UnixSeconds::new(1_700_000_000),
///     "the fixed clock must return its configured instant",
/// );
/// ```
pub trait WallClock {
    /// Returns the current wall-clock time.
    ///
    /// # Errors
    ///
    /// Returns a typed error when the system clock cannot supply a
    /// representable instant.
    fn now(&self) -> Result<UnixSeconds, ClockError>;
}

/// Errors returned by a generation source.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::GenerationError;
///
/// assert_eq!(
///     GenerationError::Unavailable.to_string(),
///     "the operating system random source is unavailable",
///     "an unavailable generation source must display its documented message",
/// );
/// ```
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum GenerationError {
    /// The operating system's random source failed.
    #[error("the operating system random source is unavailable")]
    Unavailable,
    /// The random source produced the reserved zero generation.
    #[error("the operating system random source returned an unusable generation")]
    Zero,
}

/// Random source for committed credential generations.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::{
///     CredentialGeneration,
///     GenerationError,
///     GenerationSource,
/// };
///
/// struct One;
///
/// impl GenerationSource for One {
///     fn next_generation(&self) -> Result<CredentialGeneration, GenerationError> {
///         Ok(CredentialGeneration::from_u128(1))
///     }
/// }
///
/// assert_eq!(
///     One.next_generation()
///         .expect("the fixed source always succeeds"),
///     CredentialGeneration::from_u128(1),
///     "the fixed source must return its configured generation",
/// );
/// ```
pub trait GenerationSource {
    /// Returns a fresh non-zero random generation.
    ///
    /// # Errors
    ///
    /// Returns [`GenerationError::Unavailable`] when the operating system's
    /// random source fails, and [`GenerationError::Zero`] when it yields the
    /// reserved zero value.
    fn next_generation(&self) -> Result<CredentialGeneration, GenerationError>;
}
