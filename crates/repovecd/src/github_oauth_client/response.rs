//! Refresh-exchange outcome exposed by the OAuth adapter.

use repovec_core::github_oauth::IssuedCredential;

/// Outcome of one refresh exchange.
///
/// # Examples
///
/// ```
/// use repovecd::github_oauth_client::RefreshResponse;
///
/// assert_eq!(RefreshResponse::Rejected, RefreshResponse::Rejected);
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RefreshResponse {
    /// GitHub returned a replacement credential pair.
    Refreshed(IssuedCredential),
    /// GitHub rejected the refresh credential as invalid or expired.
    Rejected,
}
