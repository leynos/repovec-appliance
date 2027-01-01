//! Classified GitHub OAuth error codes for token responses.
//!
//! Only the stable error category is retained; raw server text is discarded so
//! it cannot appear in diagnostics or persisted metadata.

use repovec_core::github_oauth::DeviceFlowErrorCode;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Classified GitHub OAuth error code without the raw server text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GitHubOAuthError {
    /// The operator has not approved the device flow yet.
    AuthorizationPending,
    /// The server asked the client to poll less frequently.
    SlowDown,
    /// The operator denied the authorization request.
    AccessDenied,
    /// The device code expired before approval.
    ExpiredToken,
    /// GitHub's name for an invalid, expired, or rotated refresh credential.
    BadRefreshToken,
    /// RFC 6749 name for a rejected refresh credential.
    InvalidGrant,
    /// Any other code, retained only as an unsupported category.
    Unsupported,
}

impl GitHubOAuthError {
    /// Classifies a raw OAuth error code without retaining its text.
    /// For example, `bad_refresh_token` is terminal for a refresh exchange.
    pub(super) fn classify(raw: &str) -> Self {
        match raw {
            "authorization_pending" => Self::AuthorizationPending,
            "slow_down" => Self::SlowDown,
            "access_denied" => Self::AccessDenied,
            "expired_token" => Self::ExpiredToken,
            "bad_refresh_token" => Self::BadRefreshToken,
            "invalid_grant" => Self::InvalidGrant,
            _ => Self::Unsupported,
        }
    }

    /// Reports whether this code terminates a refresh exchange.
    /// For example, both `bad_refresh_token` and `invalid_grant` do.
    pub(super) const fn is_terminal_refresh(self) -> bool {
        matches!(self, Self::BadRefreshToken | Self::InvalidGrant)
    }

    /// Returns the device-flow category for the poll decision.
    /// For example, `slow_down` maps to the slowdown category.
    pub(super) const fn device_flow_code(self) -> DeviceFlowErrorCode {
        match self {
            Self::AuthorizationPending => DeviceFlowErrorCode::AuthorizationPending,
            Self::SlowDown => DeviceFlowErrorCode::SlowDown,
            Self::AccessDenied => DeviceFlowErrorCode::AccessDenied,
            Self::ExpiredToken => DeviceFlowErrorCode::ExpiredToken,
            Self::BadRefreshToken | Self::InvalidGrant | Self::Unsupported => {
                DeviceFlowErrorCode::Unsupported
            }
        }
    }

    /// Returns the stable wire name used when re-serializing the value.
    const fn wire_name(self) -> &'static str {
        match self {
            Self::AuthorizationPending => "authorization_pending",
            Self::SlowDown => "slow_down",
            Self::AccessDenied => "access_denied",
            Self::ExpiredToken => "expired_token",
            Self::BadRefreshToken => "bad_refresh_token",
            Self::InvalidGrant => "invalid_grant",
            Self::Unsupported => "unsupported",
        }
    }
}

impl Serialize for GitHubOAuthError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.wire_name())
    }
}

impl<'de> Deserialize<'de> for GitHubOAuthError {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::classify(&raw))
    }
}
