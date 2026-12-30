//! Wire models for OAuth device-flow and refresh HTTP responses.
//!
//! They validate lifetimes, token types, and scopes before domain conversion.

use std::time::Duration;

use repovec_core::github_oauth::{
    AccessToken,
    DeviceAuthorization,
    DeviceCode,
    DeviceFlowErrorCode,
    IssuedCredential,
    UserCode,
    lifecycle::{CredentialLifetime, RefreshToken},
};
use serde::Deserialize;

use super::{DEFAULT_DEVICE_POLL_INTERVAL, OAuthClientError};

/// Largest lifetime the adapter accepts, in whole seconds.
///
/// The domain computes deadlines with signed 64-bit arithmetic, so a lifetime
/// beyond that range is a typed protocol error rather than a wrapped instant.
const MAX_LIFETIME_SECONDS: u64 = i64::MAX.unsigned_abs();

/// Deserializes the server response that starts a device authorization.
#[derive(Deserialize)]
pub(super) struct DeviceCodeWire {
    /// Server-issued device code, converted into the secret-bearing domain type.
    device_code: String,
    /// Short code the user enters at the verification page.
    user_code: String,
    /// Page where the user approves the device authorization.
    verification_uri: String,
    /// Authorization lifetime in seconds from the response.
    expires_in: u64,
    /// Optional polling interval in seconds; absence selects the local default.
    interval: Option<u64>,
}

impl DeviceCodeWire {
    /// Converts response seconds and strings into the domain authorization.
    /// For example, an omitted interval uses the five-second default.
    pub(super) fn into_domain(self) -> DeviceAuthorization {
        DeviceAuthorization {
            device_code: DeviceCode::new(self.device_code),
            user_code: UserCode::new(self.user_code),
            verification_uri: self.verification_uri,
            expires_in: Duration::from_secs(self.expires_in),
            interval: self
                .interval
                .map_or(DEFAULT_DEVICE_POLL_INTERVAL, Duration::from_secs),
        }
    }
}

/// Deserializes the optional fields returned by the token endpoint.
#[derive(Deserialize)]
pub(super) struct TokenResponseWire {
    /// Token returned on success; conversion moves it into the domain type.
    pub(super) access_token: Option<String>,
    /// Token type; GitHub reports `bearer` (case-insensitive per RFC 6749).
    pub(super) token_type: Option<String>,
    /// Access-token lifetime in seconds, when GitHub advertises one.
    pub(super) expires_in: Option<u64>,
    /// Refresh token returned with an expiring access token.
    pub(super) refresh_token: Option<String>,
    /// Refresh-token lifetime in seconds, when GitHub advertises one.
    pub(super) refresh_token_expires_in: Option<u64>,
    /// OAuth error code returned for pending, denied, or expired polls.
    pub(super) error: Option<String>,
    /// Granted scopes, accepted as either comma- or space-separated text.
    pub(super) scope: Option<String>,
}

impl TokenResponseWire {
    /// Classifies the optional OAuth error code.
    /// For example, `slow_down` is classified as the device-flow slowdown.
    pub(super) fn oauth_error(&self) -> Option<TokenErrorWire> {
        self.error.as_deref().map(TokenErrorWire::new)
    }

    /// Returns whether the body carries a success field alongside an error.
    ///
    /// A body holding both is contradictory: it neither completes the flow nor
    /// reports one, so it is rejected rather than guessed at.
    pub(super) const fn is_conflicting(&self) -> bool {
        self.error.is_some() && self.access_token.is_some()
    }

    /// Converts a successful response, requiring a bearer token and type.
    ///
    /// # Errors
    ///
    /// Returns a typed error when the access token is missing or empty, or the
    /// token type or lifetimes are missing or unusable.
    pub(super) fn into_issued(self) -> Result<IssuedCredential, OAuthClientError> {
        if !self
            .token_type
            .as_deref()
            .is_some_and(|token_type| token_type.eq_ignore_ascii_case("bearer"))
        {
            return Err(if self.token_type.is_some() {
                OAuthClientError::UnsupportedTokenType
            } else {
                OAuthClientError::MissingTokenType
            });
        }
        let access_token = self
            .access_token
            .filter(|token| !token.is_empty())
            .ok_or(OAuthClientError::MissingAccessToken)?;
        let lifetime = credential_lifetime(
            self.expires_in,
            self.refresh_token_expires_in,
            self.refresh_token.is_some(),
        )?;
        Ok(IssuedCredential {
            access_token: AccessToken::new(
                access_token,
                split_scopes(self.scope.as_deref().unwrap_or_default()),
            ),
            refresh_token: self.refresh_token.map(RefreshToken::new),
            lifetime,
        })
    }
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

/// The classified device-flow error code, without the raw server text.
pub(super) struct TokenErrorWire {
    /// Device-flow category used to select a polling outcome.
    pub(super) code: DeviceFlowErrorCode,
}

impl TokenErrorWire {
    /// Classifies a raw OAuth error code without retaining its text.
    /// For example, `authorization_pending` maps to its pending category.
    fn new(raw: &str) -> Self {
        let code = match raw {
            "authorization_pending" => DeviceFlowErrorCode::AuthorizationPending,
            "slow_down" => DeviceFlowErrorCode::SlowDown,
            "access_denied" => DeviceFlowErrorCode::AccessDenied,
            "expired_token" => DeviceFlowErrorCode::ExpiredToken,
            _ => DeviceFlowErrorCode::Unsupported,
        };
        Self { code }
    }
}

/// Splits returned scopes on commas or spaces and drops empty entries.
/// For example, `repo,read:org gist` yields three scope names.
fn split_scopes(scopes: &str) -> impl Iterator<Item = String> + '_ {
    scopes
        .split([',', ' '])
        .filter(|scope| !scope.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    //! Unit tests for OAuth wire parsing helpers.

    use super::split_scopes;

    #[test]
    fn returned_scopes_accept_github_commas_and_oauth_spaces() {
        let scopes = split_scopes("repo,read:org gist").collect::<Vec<_>>();

        assert_eq!(
            scopes,
            ["repo", "read:org", "gist"],
            "scopes must split on both commas and spaces"
        );
    }
}
