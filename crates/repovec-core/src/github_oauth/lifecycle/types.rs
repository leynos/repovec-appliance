//! Value types for GitHub token lifecycle decisions.
//!
//! The types here carry only what a lifecycle decision needs: wall-clock
//! instants, advertised lifetimes, a random credential identity, and the
//! metadata persisted beside a credential. Secrets live in redacting wrappers
//! so a diagnostic can never print one.

use std::{fmt, time::Duration};

/// Seconds since the Unix epoch, as read from a wall clock.
///
/// The value is signed so a clock can be observed before the epoch and so
/// arithmetic can be checked rather than wrapped.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::UnixSeconds;
///
/// let value = UnixSeconds::new(1_700_000_000);
/// assert_eq!(value.get(), 1_700_000_000, "the seconds must round-trip");
/// ```
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct UnixSeconds(i64);

impl UnixSeconds {
    /// Creates a wall-clock observation from a count of seconds.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::UnixSeconds;
    ///
    /// let zero = UnixSeconds::new(0);
    /// assert_eq!(zero.get(), 0, "UnixSeconds::new must retain zero seconds");
    /// ```
    #[must_use]
    pub const fn new(seconds: i64) -> Self { Self(seconds) }

    /// Returns the number of seconds since the Unix epoch.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::UnixSeconds;
    ///
    /// let seconds = UnixSeconds::new(42);
    /// assert_eq!(seconds.get(), 42, "get must return stored seconds");
    /// ```
    #[must_use]
    pub const fn get(self) -> i64 { self.0 }

    /// Adds a duration, returning `None` when the sum is not representable.
    ///
    /// Whole seconds are used and any sub-second remainder is discarded, which
    /// can only shorten a computed deadline.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    ///
    /// use repovec_core::github_oauth::lifecycle::UnixSeconds;
    ///
    /// let later = UnixSeconds::new(10).checked_add(Duration::from_secs(5));
    /// assert_eq!(later, Some(UnixSeconds::new(15)), "adding must extend");
    /// ```
    #[must_use]
    pub fn checked_add(self, duration: Duration) -> Option<Self> {
        let seconds = i64::try_from(duration.as_secs()).ok()?;
        self.0.checked_add(seconds).map(Self)
    }
}

/// A random identifier for one committed access credential.
///
/// The identifier is drawn from the operating system's random source when a
/// credential is committed. It is not derived from any secret, is compared
/// only for equality, and is safe to record as a correlation field.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::CredentialGeneration;
///
/// let text = CredentialGeneration::from_u128(1).to_string();
/// assert_eq!(text, "00000000000000000000000000000001", "32 digits");
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CredentialGeneration(u128);

impl CredentialGeneration {
    /// Creates a generation identifier from its random 128-bit value.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::CredentialGeneration;
    ///
    /// let value = CredentialGeneration::from_u128(7);
    /// assert_eq!(value.to_u128(), 7, "the generation must round-trip");
    /// ```
    #[must_use]
    pub const fn from_u128(value: u128) -> Self { Self(value) }

    /// Returns the raw 128-bit value.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::CredentialGeneration;
    ///
    /// let value = CredentialGeneration::from_u128(u128::MAX);
    /// assert_eq!(value.to_u128(), u128::MAX, "the maximum must round-trip");
    /// ```
    #[must_use]
    pub const fn to_u128(self) -> u128 { self.0 }
}

impl fmt::Display for CredentialGeneration {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:032x}", self.0)
    }
}

/// Secret refresh credential that redacts itself in diagnostics.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::RefreshToken;
///
/// let token = RefreshToken::new("ghr_secret");
///
/// assert_eq!(token.secret(), "ghr_secret", "secret must round-trip");
/// let rendered = format!("{token:?}");
/// assert_eq!(rendered, "RefreshToken(REDACTED)", "Debug must redact");
/// ```
#[derive(Clone, Eq, PartialEq)]
pub struct RefreshToken(String);

impl RefreshToken {
    /// Creates a refresh credential from the value GitHub issued.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::RefreshToken;
    ///
    /// let token = RefreshToken::new("value");
    /// assert_eq!(token.secret(), "value", "new must store the given value");
    /// ```
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self { Self(value.into()) }

    /// Returns the secret value for the refresh request only.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::RefreshToken;
    ///
    /// let token = RefreshToken::new("value");
    /// assert_eq!(token.secret(), "value", "secret must return the value");
    /// ```
    #[must_use]
    pub fn secret(&self) -> &str { &self.0 }
}

impl fmt::Debug for RefreshToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RefreshToken(REDACTED)")
    }
}

/// Lifetimes advertised with an issued credential pair.
///
/// An absent lifetime means GitHub advertised no deadline, not that the
/// credential cannot be revoked.
///
/// # Examples
///
/// ```
/// use std::time::Duration;
///
/// use repovec_core::github_oauth::lifecycle::CredentialLifetime;
///
/// let lifetime = CredentialLifetime {
///     access: Some(Duration::from_secs(28_800)),
///     refresh: None,
/// };
///
/// let access = lifetime.access;
/// let expected = Some(Duration::from_secs(28_800));
/// assert_eq!(access, expected, "access duration must round-trip");
/// ```
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CredentialLifetime {
    /// Advertised access-token lifetime; `None` means no advertised deadline.
    pub access: Option<Duration>,
    /// Advertised refresh-token lifetime; `None` means no advertised deadline.
    pub refresh: Option<Duration>,
}

/// Clock evidence gathered for one decision.
///
/// The elapsed value is monotonic time measured in this process since the
/// credential pair was issued. It constrains use even when the wall clock
/// moves, and it is absent for a credential loaded from storage, because no
/// process-local evidence then exists.
///
/// # Examples
///
/// ```
/// use std::time::Duration;
///
/// use repovec_core::github_oauth::lifecycle::{TimeEvidence, UnixSeconds};
///
/// let evidence = TimeEvidence {
///     elapsed_since_issue: Some(Duration::from_secs(5)),
///     ..TimeEvidence::at(UnixSeconds::new(100))
/// };
///
/// assert_eq!(evidence.now, UnixSeconds::new(100), "now must be retained");
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimeEvidence {
    /// Wall-clock observation for this decision.
    pub now: UnixSeconds,
    /// Monotonic time elapsed in this process since issuance, when known.
    pub elapsed_since_issue: Option<Duration>,
}

impl TimeEvidence {
    /// Creates evidence from a wall-clock observation alone.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::{TimeEvidence, UnixSeconds};
    ///
    /// let evidence = TimeEvidence::at(UnixSeconds::new(1));
    /// assert_eq!(evidence.elapsed_since_issue, None, "must start absent");
    /// ```
    #[must_use]
    pub const fn at(now: UnixSeconds) -> Self {
        Self {
            now,
            elapsed_since_issue: None,
        }
    }

    /// Adds the monotonic time elapsed since the pair was issued.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    ///
    /// use repovec_core::github_oauth::lifecycle::{TimeEvidence, UnixSeconds};
    ///
    /// let evidence =
    ///     TimeEvidence::at(UnixSeconds::new(1)).with_elapsed_since_issue(Duration::from_secs(2));
    ///
    /// let elapsed = evidence.elapsed_since_issue;
    /// assert_eq!(elapsed, Some(Duration::from_secs(2)), "elapsed must remain");
    /// ```
    #[must_use]
    pub const fn with_elapsed_since_issue(self, elapsed: Duration) -> Self {
        Self {
            now: self.now,
            elapsed_since_issue: Some(elapsed),
        }
    }
}

/// Metadata persisted beside a committed credential.
///
/// The metadata describes when the pair was issued, the last wall-clock
/// observation recorded with a durable commit, the advertised lifetimes, and
/// whether a refresh credential is present. It never contains a secret.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::lifecycle::{
///     CredentialGeneration,
///     CredentialLifetime,
///     CredentialMetadata,
///     UnixSeconds,
/// };
///
/// let metadata = CredentialMetadata::new(
///     CredentialGeneration::from_u128(1),
///     UnixSeconds::new(100),
///     CredentialLifetime::default(),
///     true,
/// );
///
/// assert!(metadata.has_refresh, "a refresh credential must be present");
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CredentialMetadata {
    /// Identity assigned when this credential was committed.
    pub generation: CredentialGeneration,
    /// Wall-clock time captured conservatively when issuance was requested.
    pub issued_at: UnixSeconds,
    /// Last wall-clock observation recorded with a durable commit.
    pub observed_at: UnixSeconds,
    /// Advertised lifetimes for the pair.
    pub lifetime: CredentialLifetime,
    /// Whether a refresh credential accompanies the access token.
    pub has_refresh: bool,
}

impl CredentialMetadata {
    /// Creates metadata for a freshly committed credential.
    ///
    /// The observation evidence starts at the issuance time; a later durable
    /// commit records a later observation through [`Self::with_observed_at`].
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::{
    ///     CredentialGeneration,
    ///     CredentialLifetime,
    ///     CredentialMetadata,
    ///     UnixSeconds,
    /// };
    ///
    /// let metadata = CredentialMetadata::new(
    ///     CredentialGeneration::from_u128(1),
    ///     UnixSeconds::new(100),
    ///     CredentialLifetime::default(),
    ///     false,
    /// );
    ///
    /// assert_eq!(
    ///     metadata.observed_at,
    ///     UnixSeconds::new(100),
    ///     "new metadata must start observing at its issuance time"
    /// );
    /// ```
    #[must_use]
    pub const fn new(
        generation: CredentialGeneration,
        issued_at: UnixSeconds,
        lifetime: CredentialLifetime,
        has_refresh: bool,
    ) -> Self {
        Self {
            generation,
            issued_at,
            observed_at: issued_at,
            lifetime,
            has_refresh,
        }
    }

    /// Records a later wall-clock observation for the next durable commit.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::{
    ///     CredentialGeneration,
    ///     CredentialLifetime,
    ///     CredentialMetadata,
    ///     UnixSeconds,
    /// };
    ///
    /// let metadata = CredentialMetadata::new(
    ///     CredentialGeneration::from_u128(1),
    ///     UnixSeconds::new(100),
    ///     CredentialLifetime::default(),
    ///     false,
    /// )
    /// .with_observed_at(UnixSeconds::new(200));
    ///
    /// assert_eq!(
    ///     metadata.observed_at,
    ///     UnixSeconds::new(200),
    ///     "with_observed_at must replace the recorded observation time"
    /// );
    /// ```
    #[must_use]
    pub const fn with_observed_at(self, observed_at: UnixSeconds) -> Self {
        Self {
            generation: self.generation,
            issued_at: self.issued_at,
            observed_at,
            lifetime: self.lifetime,
            has_refresh: self.has_refresh,
        }
    }
}
