//! Refresh-exchange outcome exposed by the OAuth adapter.
//!
//! It distinguishes a replacement pair from a terminal rejection.

use repovec_core::github_oauth::IssuedCredential;

/// Outcome of one refresh exchange.
///
/// # Examples
///
/// ```
/// use repovec_core::github_oauth::{
///     AccessToken,
///     IssuedCredential,
///     lifecycle::CredentialLifetime,
/// };
/// use repovecd::github_oauth_client::RefreshResponse;
///
/// fn label(response: RefreshResponse) -> &'static str {
///     match response {
///         RefreshResponse::Refreshed(_) => "replaced",
///         RefreshResponse::Rejected => "rejected",
///     }
/// }
///
/// let replacement = RefreshResponse::Refreshed(IssuedCredential {
///     access_token: AccessToken::new("gho_new", ["repo"]),
///     refresh_token: None,
///     lifetime: CredentialLifetime {
///         access: None,
///         refresh: None,
///     },
/// });
/// assert_eq!(
///     label(replacement),
///     "replaced",
///     "a successful refresh yields the replacement pair"
/// );
/// assert_eq!(
///     label(RefreshResponse::Rejected),
///     "rejected",
///     "a terminal rejection is reported without a replacement"
/// );
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RefreshResponse {
    /// GitHub returned a replacement credential pair.
    Refreshed(IssuedCredential),
    /// GitHub rejected the refresh credential as invalid or expired.
    Rejected,
}
