//! Credential pairs and the value committed for a first login.
//!
//! The wire adapter decodes an [`IssuedCredential`] and the device-flow and
//! lifecycle operations commit a [`ReadyCredential`]. Both carry secrets inside
//! redacting wrappers; neither prints them.

use super::{CredentialLifetime, CredentialMetadata, RefreshToken};
use crate::github_oauth::AccessToken;

/// A credential pair as GitHub issued it, with the lifetimes GitHub reported.
///
/// This is the value the wire adapter decodes and the device-flow and lifecycle
/// operations commit. It contains secrets, so its [`Debug`] output is redacted
/// by its parts rather than by this type.
///
/// # Examples
///
/// ```
/// use std::time::Duration;
///
/// use repovec_core::github_oauth::{
///     AccessToken,
///     IssuedCredential,
///     lifecycle::{CredentialLifetime, RefreshToken},
/// };
///
/// let issued = IssuedCredential {
///     access_token: AccessToken::new("gho_secret", ["repo"]),
///     refresh_token: Some(RefreshToken::new("ghr_secret")),
///     lifetime: CredentialLifetime {
///         access: Some(Duration::from_secs(28_800)),
///         refresh: Some(Duration::from_secs(15_897_600)),
///     },
/// };
///
/// assert!(
///     issued.refresh_token.is_some(),
///     "an issued credential with a refresh token must report it present"
/// );
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IssuedCredential {
    /// Secret access token and the scopes GitHub reported.
    pub access_token: AccessToken,
    /// Secret refresh token, when GitHub issued one.
    pub refresh_token: Option<RefreshToken>,
    /// Advertised lifetimes for both secrets.
    pub lifetime: CredentialLifetime,
}

/// A credential pair committed for the first time as `Ready`.
///
/// The metadata carries the generation assigned at commit and the conservative
/// issuance time captured before the token request.
///
/// # Examples
///
/// ```
/// use std::time::Duration;
///
/// use repovec_core::github_oauth::{
///     AccessToken,
///     IssuedCredential,
///     lifecycle::{
///         CredentialGeneration,
///         CredentialLifetime,
///         CredentialMetadata,
///         ReadyCredential,
///         UnixSeconds,
///     },
/// };
///
/// let lifetime = CredentialLifetime {
///     access: Some(Duration::from_secs(60)),
///     refresh: None,
/// };
/// let credential = IssuedCredential {
///     access_token: AccessToken::new("gho_secret", ["repo"]),
///     refresh_token: None,
///     lifetime,
/// };
/// let metadata = CredentialMetadata::new(
///     CredentialGeneration::from_u128(1),
///     UnixSeconds::new(100),
///     lifetime,
///     false,
/// );
///
/// let ready = ReadyCredential {
///     credential,
///     metadata,
/// };
///
/// assert_eq!(
///     ready.metadata.generation,
///     CredentialGeneration::from_u128(1),
///     "the ready credential must retain its committed generation",
/// );
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReadyCredential {
    /// The issued pair.
    pub credential: IssuedCredential,
    /// Metadata assigned at commit.
    pub metadata: CredentialMetadata,
}
