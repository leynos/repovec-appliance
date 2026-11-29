//! The opaque caller identity produced by admission.

use std::fmt;

/// The identity of a caller that admission has accepted.
///
/// A `Caller` is opaque outside this crate. Until production admission is
/// wired, test fakes construct one with `Caller::for_test`, which exists only
/// with the `test-support` feature; the crate-private constructor it uses
/// shares that gate and reopens when production admission first calls it.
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
    /// Admission is the only production producer of a `Caller`. Until items
    /// 4.1.3 and 4.3 add a production admission policy, the only caller is a
    /// test fake, so this constructor shares the test-support gate. Remove the
    /// gate when production admission first calls it.
    #[cfg(any(test, feature = "test-support"))]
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

#[cfg(test)]
mod tests {
    //! Unit tests for this module.

    use super::Caller;

    #[test]
    fn debug_redacts_the_subject() {
        let debug = format!("{:?}", Caller::for_test("alice"));

        assert!(
            !debug.contains("alice"),
            "the debug representation must not expose the caller subject"
        );
        assert!(
            debug.contains("Caller"),
            "the debug representation still names the type"
        );
    }
}
