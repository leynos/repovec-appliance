//! The opaque caller identity produced by admission.

use std::fmt;

/// The identity of a caller that admission has accepted.
///
/// A `Caller` is opaque outside this crate. Production admission policies
/// construct one with the crate-private `admitted` constructor; test fakes use
/// `Caller::for_test`, which exists only with the `test-support` feature.
///
/// Every backend call receives the caller, so item 4.2.2 can authorize tool
/// arguments instead of trusting them. The subject is deliberately not exposed
/// through `Debug`, so a diagnostic cannot leak a caller identity by accident.
#[derive(Clone, PartialEq, Eq)]
pub struct Caller {
    /// The subject the admission policy assigned to this request.
    subject: String,
}

impl Caller {
    /// Records an admitted caller with the given subject.
    ///
    /// Admission is the only production producer of a `Caller`.
    pub(crate) fn admitted(subject: impl Into<String>) -> Self {
        Self {
            subject: subject.into(),
        }
    }

    /// Creates a caller for a test fake.
    ///
    /// This constructor exists only in test builds or with the `test-support`
    /// feature. It must not be used to bypass admission in production code.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_mcpd::application::Caller;
    ///
    /// let caller = Caller::for_test("alice");
    /// assert_eq!(caller.subject(), "alice");
    /// ```
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn for_test(subject: impl Into<String>) -> Self { Self::admitted(subject) }

    /// Returns the admitted subject, as the admission policy named it.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_mcpd::application::Caller;
    ///
    /// let caller = Caller::for_test("alice");
    /// assert_eq!(caller.subject(), "alice");
    /// ```
    #[must_use]
    pub fn subject(&self) -> &str { &self.subject }
}

impl fmt::Debug for Caller {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Caller").finish_non_exhaustive()
    }
}
