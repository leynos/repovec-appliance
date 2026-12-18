//! Time-based usability predicates for committed credential metadata.
//!
//! These are the only definitions of "expired" in the lifecycle policy. Every
//! decision that could release, refresh, or publish a credential asks them, so
//! a change to the comparison applies everywhere at once. Equality with a
//! deadline counts as expiry; a lifetime that cannot be added to the issuance
//! time is invalid metadata, never an unlimited lifetime.

use super::{CredentialMetadata, LifecycleError, TimeEvidence};

impl CredentialMetadata {
    /// Checks the wall clock against recorded evidence.
    ///
    /// A wall time earlier than the recorded issuance or last observation is
    /// an inconsistent clock: no deadline computed from it can be trusted.
    ///
    /// # Errors
    ///
    /// Returns [`LifecycleError::ClockInconsistent`] when the wall clock
    /// precedes recorded evidence.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::{
    ///     CredentialGeneration,
    ///     CredentialLifetime,
    ///     CredentialMetadata,
    ///     LifecycleError,
    ///     TimeEvidence,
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
    ///     metadata.check_clock(TimeEvidence::at(UnixSeconds::new(99))),
    ///     Err(LifecycleError::ClockInconsistent),
    ///     "the usability predicate must report the documented result",
    /// );
    /// ```
    pub fn check_clock(&self, time: TimeEvidence) -> Result<(), LifecycleError> {
        if time.now < self.issued_at || time.now < self.observed_at {
            return Err(LifecycleError::ClockInconsistent);
        }
        Ok(())
    }

    /// Returns whether the access token may be used at the supplied evidence.
    ///
    /// A credential with no advertised access lifetime is usable until an
    /// authoritative rejection. A reached wall deadline, or a monotonic
    /// elapsed time that has reached the advertised lifetime, makes it
    /// unusable.
    ///
    /// # Errors
    ///
    /// Returns [`LifecycleError::InvalidMetadata`] when the advertised
    /// lifetime cannot be added to the issuance time.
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
    ///     TimeEvidence,
    ///     UnixSeconds,
    /// };
    ///
    /// let metadata = CredentialMetadata::new(
    ///     CredentialGeneration::from_u128(1),
    ///     UnixSeconds::new(100),
    ///     CredentialLifetime {
    ///         access: Some(Duration::from_secs(10)),
    ///         refresh: None,
    ///     },
    ///     false,
    /// );
    ///
    /// // Equality with the deadline counts as expiry.
    /// assert_eq!(
    ///     metadata.access_usable(TimeEvidence::at(UnixSeconds::new(110))),
    ///     Ok(false),
    ///     "the usability predicate must report the documented result",
    /// );
    /// ```
    pub fn access_usable(&self, time: TimeEvidence) -> Result<bool, LifecycleError> {
        self.deadline_reached(time, self.lifetime.access)
            .map(|reached| !reached)
    }

    /// Returns whether the refresh credential may be exchanged now.
    ///
    /// A record without a refresh credential is never refreshable. Deadlines
    /// are compared exactly as for the access token, including equality.
    ///
    /// # Errors
    ///
    /// Returns [`LifecycleError::InvalidMetadata`] when the advertised
    /// refresh lifetime cannot be added to the issuance time.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_core::github_oauth::lifecycle::{
    ///     CredentialGeneration,
    ///     CredentialLifetime,
    ///     CredentialMetadata,
    ///     TimeEvidence,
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
    ///     metadata.refresh_usable(TimeEvidence::at(UnixSeconds::new(100))),
    ///     Ok(false),
    ///     "the usability predicate must report the documented result",
    /// );
    /// ```
    pub fn refresh_usable(&self, time: TimeEvidence) -> Result<bool, LifecycleError> {
        if !self.has_refresh {
            return Ok(false);
        }
        self.deadline_reached(time, self.lifetime.refresh)
            .map(|reached| !reached)
    }

    /// Returns whether either advertised lifetime has been reached.
    ///
    /// A refresh lifetime is considered only when a refresh credential is
    /// present, because an absent refresh capability has no deadline of its
    /// own.
    ///
    /// # Errors
    ///
    /// Returns [`LifecycleError::InvalidMetadata`] when an advertised lifetime
    /// cannot be added to the issuance time.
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
    ///     TimeEvidence,
    ///     UnixSeconds,
    /// };
    ///
    /// let metadata = CredentialMetadata::new(
    ///     CredentialGeneration::from_u128(1),
    ///     UnixSeconds::new(100),
    ///     CredentialLifetime {
    ///         access: None,
    ///         refresh: Some(Duration::from_secs(10)),
    ///     },
    ///     true,
    /// );
    ///
    /// assert_eq!(
    ///     metadata.any_lifetime_reached(TimeEvidence::at(UnixSeconds::new(110))),
    ///     Ok(true),
    ///     "the usability predicate must report the documented result",
    /// );
    /// ```
    pub fn any_lifetime_reached(&self, time: TimeEvidence) -> Result<bool, LifecycleError> {
        let access_reached = self.deadline_reached(time, self.lifetime.access)?;
        if access_reached {
            return Ok(true);
        }
        if !self.has_refresh {
            return Ok(false);
        }
        self.deadline_reached(time, self.lifetime.refresh)
    }

    /// Decides whether one advertised lifetime has been reached.
    ///
    /// The wall deadline is the issuance time plus the lifetime, computed with
    /// checked addition. The monotonic bound compares the process-local
    /// elapsed time with the same lifetime. Both use "reached" rather than
    /// "past", so equality counts as expiry.
    fn deadline_reached(
        &self,
        time: TimeEvidence,
        lifetime: Option<std::time::Duration>,
    ) -> Result<bool, LifecycleError> {
        let Some(lifetime_duration) = lifetime else {
            return Ok(false);
        };
        let deadline = self
            .issued_at
            .checked_add(lifetime_duration)
            .ok_or(LifecycleError::InvalidMetadata)?;
        if time.now >= deadline {
            return Ok(true);
        }
        Ok(time
            .elapsed_since_issue
            .is_some_and(|elapsed| elapsed >= lifetime_duration))
    }
}
