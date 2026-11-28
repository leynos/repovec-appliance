//! The admission port and its fail-closed production policy.

use super::{Caller, RequestHead};

/// Decides, before a request body is read, whether a request may proceed and
/// on whose behalf.
///
/// The transport adapter calls this before handing a request to the MCP
/// protocol service. A denial short-circuits the request, so admission sees
/// only method, path, and headers and no body.
pub trait Admission: Send + Sync {
    /// Admits the request on behalf of a caller, or refuses it.
    ///
    /// # Errors
    ///
    /// Returns the [`Denial`] the transport adapter maps to an HTTP status.
    fn admit(&self, head: &RequestHead) -> Result<Caller, Denial>;
}

/// Why an admission policy refused a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denial {
    /// The request carries no acceptable credential.
    Unauthorized,
    /// The request is authenticated but not permitted.
    Forbidden,
    /// The service is deliberately unavailable.
    Unavailable,
}

impl Denial {
    /// Returns a stable category for logs and metrics.
    ///
    /// The category is a fixed label, so a dashboard can group refusals
    /// without unbounded cardinality.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_mcpd::application::Denial;
    ///
    /// assert_eq!(Denial::Unauthorized.category(), "unauthorized");
    /// assert_eq!(Denial::Forbidden.category(), "forbidden");
    /// assert_eq!(Denial::Unavailable.category(), "unavailable");
    /// ```
    #[must_use]
    pub const fn category(self) -> &'static str {
        match self {
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::Unavailable => "unavailable",
        }
    }
}

/// The shipped admission policy: refuses every request as unavailable.
///
/// Until roadmap items 4.1.2, 4.1.3, 4.2, and 4.3 wire request ownership,
/// Origin policy, the grepai bridge, and tokens, the production composition
/// substitutes this policy. There is no switch that opens the endpoint.
///
/// # Examples
///
/// ```
/// use repovec_mcpd::application::{Admission, ClosedAdmission, Denial, RequestHead};
///
/// let denial = ClosedAdmission
///     .admit(&RequestHead::default())
///     .expect_err("the shipped composition is closed");
/// assert_eq!(denial, Denial::Unavailable);
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct ClosedAdmission;

impl Admission for ClosedAdmission {
    fn admit(&self, _head: &RequestHead) -> Result<Caller, Denial> { Err(Denial::Unavailable) }
}
