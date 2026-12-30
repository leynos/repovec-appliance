//! Errors returned by the GitHub OAuth HTTP adapter.
//!
//! Variants classify transport, status, decode, and protocol failures without
//! exposing request credentials or raw server text.

use oauth2::reqwest::StatusCode;
use thiserror::Error;

/// Errors returned by the OAuth HTTP adapter.
#[derive(Debug, Error)]
pub enum OAuthClientError {
    /// The HTTP client could not be built.
    #[error("failed to build OAuth HTTP client")]
    BuildHttpClient(#[source] oauth2::reqwest::Error),
    /// The device-code URL is invalid.
    #[error("invalid OAuth device-code URL")]
    InvalidDeviceCodeUrl(#[source] oauth2::url::ParseError),
    /// The token URL is invalid.
    #[error("invalid OAuth token URL")]
    InvalidTokenUrl(#[source] oauth2::url::ParseError),
    /// The OAuth HTTP request failed before a response was received.
    #[error("failed to send the GitHub OAuth HTTP request")]
    HttpRequest(#[source] oauth2::reqwest::Error),
    /// The response body could not be read.
    #[error("failed to read the GitHub OAuth response body")]
    ReadBody(#[source] std::io::Error),
    /// The upstream HTTP response could not be assembled from the transport.
    #[error("failed to assemble the GitHub OAuth HTTP response")]
    HttpResponse(#[source] oauth2::http::Error),
    /// The response body exceeded the adapter's limit.
    #[error("GitHub OAuth {endpoint} response exceeded its size limit")]
    ResponseTooLarge {
        /// Logical endpoint name.
        endpoint: &'static str,
    },
    /// The response body did not decode into the expected contract.
    #[error("GitHub OAuth {endpoint} response was malformed at line {line}, column {column}")]
    DecodeResponse {
        /// Logical endpoint name.
        endpoint: &'static str,
        /// One-based line where decoding failed.
        line: usize,
        /// One-based column where decoding failed.
        column: usize,
    },
    /// The server returned an unexpected non-success status.
    #[error("GitHub OAuth {endpoint} endpoint returned unexpected status {status}")]
    UnexpectedStatus {
        /// Logical endpoint name.
        endpoint: &'static str,
        /// HTTP status code returned by the server.
        status: StatusCode,
    },
    /// The server answered in a way the upstream protocol contract rejects.
    #[error("GitHub OAuth {endpoint} response did not satisfy the OAuth protocol contract")]
    UnacceptableResponse {
        /// Logical endpoint name.
        endpoint: &'static str,
    },
    /// The token error response body did not identify an OAuth error.
    #[error("GitHub OAuth token error response did not include an error code")]
    ReadTokenErrorWithoutErrorField,
    /// The response body carried both a success token and an OAuth error.
    #[error("GitHub OAuth token response carried conflicting success and error fields")]
    ConflictingTokenResponse,
    /// The token response body did not include an access token.
    #[error("GitHub OAuth token response did not include an access token")]
    MissingAccessToken,
    /// The token response body did not include a token type.
    #[error("GitHub OAuth token response did not include a token type")]
    MissingTokenType,
    /// The token response body reported a token type other than bearer.
    #[error("GitHub OAuth returned a non-bearer token type")]
    UnsupportedTokenType,
    /// The response reported a refresh lifetime without a refresh token.
    #[error("GitHub OAuth token response reported a refresh lifetime without a refresh token")]
    RefreshLifetimeWithoutToken,
    /// The response advertised a lifetime the domain cannot represent.
    #[error("GitHub OAuth advertised an unrepresentable lifetime of {seconds} seconds")]
    UnrepresentableLifetime {
        /// Advertised lifetime, in seconds.
        seconds: u64,
    },
    /// The OAuth server returned an error code outside the contract.
    ///
    /// The raw server value is deliberately omitted so a malformed or hostile
    /// response cannot place credential text into diagnostics.
    #[error("GitHub OAuth returned an unsupported error code")]
    UnsupportedOAuthError,
    /// A successful refresh that expires must return a new refresh token.
    #[error("GitHub OAuth refresh response expired without a replacement refresh token")]
    ExpiringRefreshWithoutToken,
}
