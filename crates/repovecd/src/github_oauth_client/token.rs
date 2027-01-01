//! GitHub token responses bound to the upstream `oauth2` token traits.
//!
//! `oauth2` owns OAuth request construction, status rules, and error decoding.
//! This module supplies the `TokenResponse` type that captures GitHub's extra
//! `refresh_token_expires_in` and `200`-status error bodies, and splits GitHub
//! scopes on commas as well as spaces.

use std::time::Duration;

use oauth2::{
    AccessToken as OAuthAccessToken,
    RefreshToken as OAuthRefreshToken,
    Scope,
    TokenResponse,
    TokenType,
};
use repovec_core::github_oauth::{
    AccessToken,
    IssuedCredential,
    lifecycle::{CredentialLifetime, RefreshToken},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::OAuthClientError;

/// Largest lifetime the adapter accepts, in whole seconds.
///
/// The domain computes deadlines with signed 64-bit arithmetic, so a lifetime
/// beyond that range is a typed protocol error rather than a wrapped instant.
const MAX_LIFETIME_SECONDS: u64 = i64::MAX.unsigned_abs();

pub(super) use super::token_errors::GitHubOAuthError;

/// GitHub `token_type` value, compared case-insensitively.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) enum GitHubTokenType {
    /// A bearer token, matching `bearer` in any ASCII case.
    Bearer,
    /// A token type other than bearer.
    Unsupported,
    /// The response omitted `token_type`.
    #[default]
    Missing,
}

impl TokenType for GitHubTokenType {}

impl Serialize for GitHubTokenType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(match self {
            Self::Bearer => "bearer",
            Self::Unsupported => "unsupported",
            Self::Missing => "missing",
        })
    }
}

impl<'de> Deserialize<'de> for GitHubTokenType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(if raw.eq_ignore_ascii_case("bearer") {
            Self::Bearer
        } else {
            Self::Unsupported
        })
    }
}

/// Raw GitHub token body before validation and redaction.
#[derive(Deserialize)]
struct RawGitHubTokenResponse {
    /// Access token text, retained only long enough to build the secret type.
    #[serde(default)]
    access_token: Option<String>,
    /// Raw token type before case-insensitive classification.
    #[serde(default)]
    token_type: Option<String>,
    /// Advertised access lifetime in seconds.
    #[serde(default)]
    expires_in: Option<u64>,
    /// Replacement refresh token text.
    #[serde(default)]
    refresh_token: Option<String>,
    /// Advertised refresh lifetime in seconds.
    #[serde(default)]
    refresh_token_expires_in: Option<u64>,
    /// Raw scope text, comma- or space-separated.
    #[serde(default)]
    scope: Option<String>,
    /// Optional OAuth error code.
    #[serde(default)]
    error: Option<String>,
}

/// GitHub token response parsed by upstream `oauth2` token requests.
///
/// `oauth2` supplies the request body and status rules. This type adds
/// GitHub's `refresh_token_expires_in`, accepts a `200` body carrying `error`,
/// and splits scopes on commas as well as spaces. The upstream trait is the
/// extension point intended for non-compliant providers.
#[derive(Clone, Debug, Serialize)]
pub(super) struct GitHubTokenResponse {
    /// Access token, empty when the response carried only an error.
    access_token: OAuthAccessToken,
    /// Whether the body carried an `access_token` member at all.
    has_access_token: bool,
    /// Classified token type.
    token_type: GitHubTokenType,
    /// Advertised access lifetime in seconds.
    expires_in: Option<u64>,
    /// Replacement refresh token, when rotated.
    refresh_token: Option<OAuthRefreshToken>,
    /// Advertised refresh lifetime in seconds, when GitHub sends it.
    refresh_token_expires_in: Option<u64>,
    /// Granted scopes split on commas or spaces.
    #[serde(rename = "scope", skip_serializing_if = "Option::is_none")]
    scopes: Option<Vec<Scope>>,
    /// Classified OAuth error code carried by the body.
    error: Option<GitHubOAuthError>,
}

impl<'de> Deserialize<'de> for GitHubTokenResponse {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawGitHubTokenResponse::deserialize(deserializer)?;
        Ok(Self::from_raw(raw))
    }
}

impl GitHubTokenResponse {
    /// Converts the raw body without retaining any rejected text.
    fn from_raw(raw: RawGitHubTokenResponse) -> Self {
        let has_access_token = raw.access_token.is_some();
        let access_token = OAuthAccessToken::new(raw.access_token.unwrap_or_default());
        let token_type = match raw.token_type {
            None => GitHubTokenType::Missing,
            Some(kind) if kind.eq_ignore_ascii_case("bearer") => GitHubTokenType::Bearer,
            Some(_) => GitHubTokenType::Unsupported,
        };
        let refresh_token = raw.refresh_token.map(OAuthRefreshToken::new);
        let scopes = raw.scope.map(|text| split_scopes(&text));
        let error = raw.error.map(|code| GitHubOAuthError::classify(&code));
        Self {
            access_token,
            has_access_token,
            token_type,
            expires_in: raw.expires_in,
            refresh_token,
            refresh_token_expires_in: raw.refresh_token_expires_in,
            scopes,
            error,
        }
    }

    /// Returns the classified OAuth error carried by the body.
    pub(super) const fn error(&self) -> Option<GitHubOAuthError> { self.error }

    /// Reports whether the body carried both a token and an error code.
    pub(super) const fn is_conflicting(&self) -> bool {
        self.error.is_some() && self.has_access_token
    }

    /// Converts a successful response into the domain credential pair.
    ///
    /// # Errors
    ///
    /// Returns a typed error when the token type is not bearer, the access
    /// token is missing or empty, or an advertised lifetime is unusable.
    pub(super) fn into_issued(self) -> Result<IssuedCredential, OAuthClientError> {
        match self.token_type {
            GitHubTokenType::Bearer => {}
            GitHubTokenType::Missing => return Err(OAuthClientError::MissingTokenType),
            GitHubTokenType::Unsupported => return Err(OAuthClientError::UnsupportedTokenType),
        }
        if !self.has_access_token || self.access_token.secret().is_empty() {
            return Err(OAuthClientError::MissingAccessToken);
        }
        let has_refresh = self.refresh_token.is_some();
        let refresh = self
            .refresh_token
            .as_ref()
            .map(|token| token.secret().to_owned());
        let lifetime =
            credential_lifetime(self.expires_in, self.refresh_token_expires_in, has_refresh)?;
        let scopes: Vec<String> = self
            .scopes
            .unwrap_or_default()
            .into_iter()
            .map(|scope| scope.as_ref().to_owned())
            .collect();
        Ok(IssuedCredential {
            access_token: AccessToken::new(self.access_token.secret().to_owned(), scopes),
            refresh_token: refresh.map(RefreshToken::new),
            lifetime,
        })
    }
}

impl TokenResponse for GitHubTokenResponse {
    type TokenType = GitHubTokenType;

    fn access_token(&self) -> &OAuthAccessToken { &self.access_token }

    fn token_type(&self) -> &Self::TokenType { &self.token_type }

    fn expires_in(&self) -> Option<Duration> { self.expires_in.map(Duration::from_secs) }

    fn refresh_token(&self) -> Option<&OAuthRefreshToken> { self.refresh_token.as_ref() }

    fn scopes(&self) -> Option<&Vec<Scope>> { self.scopes.as_ref() }
}

/// Validates and converts the advertised lifetimes.
fn credential_lifetime(
    access: Option<u64>,
    refresh: Option<u64>,
    has_refresh: bool,
) -> Result<CredentialLifetime, OAuthClientError> {
    if refresh.is_some() && !has_refresh {
        return Err(OAuthClientError::RefreshLifetimeWithoutToken);
    }
    Ok(CredentialLifetime {
        access: access.map(lifetime).transpose()?,
        refresh: refresh.map(lifetime).transpose()?,
    })
}

/// Converts one advertised lifetime, rejecting an unrepresentable value.
const fn lifetime(seconds: u64) -> Result<Duration, OAuthClientError> {
    if seconds > MAX_LIFETIME_SECONDS {
        return Err(OAuthClientError::UnrepresentableLifetime { seconds });
    }
    Ok(Duration::from_secs(seconds))
}

/// Splits returned scopes on commas or spaces, dropping empty entries.
/// For example, `repo,read:org gist` yields three scope names.
fn split_scopes(scopes: &str) -> Vec<Scope> {
    scopes
        .split([',', ' '])
        .filter(|scope| !scope.is_empty())
        .map(|scope| Scope::new(scope.to_owned()))
        .collect()
}

/// GitHub error body decoded by upstream `oauth2` on a non-`200` response.
///
/// `oauth2` requires a non-`200` error body to decode into an `ErrorResponse`;
/// this type keeps only the classified code and never retains free-form server
/// text, so a hostile response cannot leak into diagnostics.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(super) struct GitHubErrorResponse {
    /// Classified OAuth error code, when the body named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<GitHubOAuthError>,
}

impl GitHubErrorResponse {
    /// Returns the classified OAuth error code, when present.
    pub(super) const fn code(&self) -> Option<GitHubOAuthError> { self.error }
}

impl std::fmt::Display for GitHubErrorResponse {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("GitHub OAuth authorization server returned an error response")
    }
}

impl oauth2::ErrorResponse for GitHubErrorResponse {}

#[cfg(test)]
mod tests {
    //! Unit tests for GitHub token response classification.

    use super::{GitHubOAuthError, GitHubTokenResponse, split_scopes};

    #[test]
    fn returned_scopes_accept_github_commas_and_oauth_spaces() {
        let scopes = split_scopes("repo,read:org gist")
            .into_iter()
            .map(|scope| scope.as_ref().to_owned())
            .collect::<Vec<_>>();

        assert_eq!(
            scopes,
            ["repo", "read:org", "gist"],
            "scopes must split on both commas and spaces"
        );
    }

    #[test]
    fn terminal_refresh_error_codes_are_classified() {
        let bad_refresh = GitHubOAuthError::classify("bad_refresh_token");
        let invalid_grant = GitHubOAuthError::classify("invalid_grant");
        let pending = GitHubOAuthError::classify("authorization_pending");

        assert!(
            bad_refresh.is_terminal_refresh(),
            "bad_refresh_token must terminate a refresh exchange"
        );
        assert!(
            invalid_grant.is_terminal_refresh(),
            "invalid_grant must terminate a refresh exchange"
        );
        assert!(
            !pending.is_terminal_refresh(),
            "a device-flow code must not terminate a refresh exchange"
        );
    }

    #[test]
    fn raw_error_text_is_not_retained_in_the_response() {
        let response: GitHubTokenResponse =
            serde_json::from_str(r#"{"error":"gho_secret_sentinel"}"#)
                .expect("an error body should deserialize");

        assert_eq!(
            response.error(),
            Some(GitHubOAuthError::Unsupported),
            "an unknown code must be retained only as the unsupported category"
        );
    }
}
