//! HTTP boundary for the lifecycle operation.
//!
//! Refresh reuses the OAuth adapter and identity validation uses one minimal
//! authenticated `GET /user` request. Both apply the caller's step timeout,
//! send no token in a URL, and read the response through a cap.

use std::{io::Read, time::Duration};

use repovec_core::github_oauth::{AccessToken, ClientId, lifecycle::RefreshToken};
use reqwest::{
    blocking::{Client, Response},
    header::{ACCEPT, AUTHORIZATION, HeaderValue},
    redirect::Policy,
};
use tracing::{Span, info, info_span};

use super::session::{CredentialHttp, HttpError, RefreshOutcome, ValidationOutcome};
use crate::{
    github_oauth_client::{GitHubOAuthClient, OAuthClientError, RefreshResponse},
    github_repository_client::GitHubApiEndpoint,
};

/// Largest identity response body read, in bytes.
const MAX_IDENTITY_BYTES: u64 = 64 * 1024;
/// Connection deadline for identity requests.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Product token identifying this client.
const USER_AGENT: &str = "repovecd";
/// Media type selecting GitHub's stable JSON representation.
const GITHUB_MEDIA_TYPE: &str = "application/vnd.github+json";
/// Identity endpoint path.
const USER_PATH: &str = "/user";

/// Minimal authenticated identity check against GitHub's API.
pub struct GitHubIdentityClient {
    /// Blocking HTTP client with redirects disabled.
    http: Client,
    /// Validated API origin.
    endpoint: GitHubApiEndpoint,
}

impl GitHubIdentityClient {
    /// Creates a client for the supplied API origin.
    ///
    /// # Errors
    ///
    /// Returns a configuration error when the HTTP client cannot be built.
    pub fn new(endpoint: GitHubApiEndpoint) -> Result<Self, HttpError> {
        let http = Client::builder()
            .redirect(Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|_| HttpError::Configuration {
                reason: "identity http client",
            })?;
        Ok(Self { http, endpoint })
    }

    /// Sends one `GET /user` request and classifies the response.
    ///
    /// A `200` accepts the credential and a `401` rejects it. Any other status,
    /// transport failure, or timeout is uncertain and releases nothing.
    ///
    /// # Errors
    ///
    /// Returns a configuration error for an unusable endpoint or header, and
    /// [`HttpError::Uncertain`] for transport failures and unexpected statuses.
    pub fn check(
        &self,
        token: &AccessToken,
        timeout: Duration,
    ) -> Result<ValidationOutcome, HttpError> {
        let span = info_span!("github_token_lifecycle.identity_check");
        let _entered = span.enter();
        let started_at = std::time::Instant::now();
        let result = self.send_check(token, timeout);
        record_check(&span, &result, started_at);
        result
    }

    /// Sends the request and classifies its response, with no tracing of its own.
    fn send_check(
        &self,
        token: &AccessToken,
        timeout: Duration,
    ) -> Result<ValidationOutcome, HttpError> {
        let url =
            self.endpoint
                .request_url(USER_PATH, &[])
                .map_err(|_| HttpError::Configuration {
                    reason: "identity endpoint",
                })?;
        let header =
            HeaderValue::from_str(&format!("Bearer {}", token.secret())).map_err(|_| {
                HttpError::Configuration {
                    reason: "credential header",
                }
            })?;
        let response = self
            .http
            .get(url)
            .timeout(timeout)
            .header(ACCEPT, GITHUB_MEDIA_TYPE)
            .header(AUTHORIZATION, header)
            .header("User-Agent", USER_AGENT)
            .send()
            .map_err(|_| HttpError::Uncertain)?;
        let outcome = match response.status().as_u16() {
            200 => ValidationOutcome::Accepted,
            401 => ValidationOutcome::Rejected,
            _ => return Err(HttpError::Uncertain),
        };
        drain(response)?;
        Ok(outcome)
    }
}

/// Emits one bounded status or outcome event with the request's duration.
///
/// The slug distinguishes accepted, rejected, uncertain, and configuration
/// failures without ever naming a header, status text, or response body.
fn record_check(
    span: &Span,
    result: &Result<ValidationOutcome, HttpError>,
    started_at: std::time::Instant,
) {
    let outcome = match result {
        Ok(ValidationOutcome::Accepted) => "accepted",
        Ok(ValidationOutcome::Rejected) => "rejected",
        Err(HttpError::Uncertain) => "uncertain",
        Err(HttpError::Configuration { .. }) => "configuration",
    };
    info!(
        parent: span,
        outcome,
        elapsed_ms = started_at.elapsed().as_millis(),
        "metric.github_token_lifecycle_identity_check_total",
    );
}

/// Reads and discards a bounded identity response body.
fn drain(response: Response) -> Result<(), HttpError> {
    let mut sink = Vec::new();
    response
        .take(MAX_IDENTITY_BYTES.saturating_add(1))
        .read_to_end(&mut sink)
        .map_err(|_| HttpError::Uncertain)?;
    Ok(())
}

/// Combined refresh and identity boundary for the lifecycle operation.
pub struct GitHubCredentialHttp {
    /// OAuth adapter that owns the token endpoint.
    oauth: GitHubOAuthClient,
    /// Identity adapter that owns the API origin.
    identity: GitHubIdentityClient,
}

impl GitHubCredentialHttp {
    /// Combines the OAuth and identity adapters.
    #[must_use]
    pub const fn new(oauth: GitHubOAuthClient, identity: GitHubIdentityClient) -> Self {
        Self { oauth, identity }
    }
}

impl CredentialHttp for GitHubCredentialHttp {
    fn refresh(
        &self,
        client_id: &ClientId,
        refresh_token: &RefreshToken,
        timeout: Duration,
    ) -> Result<RefreshOutcome, HttpError> {
        match self
            .oauth
            .refresh_credential(client_id, refresh_token, timeout)
        {
            Ok(RefreshResponse::Refreshed(issued)) => Ok(RefreshOutcome::Refreshed(issued)),
            Ok(RefreshResponse::Rejected) => Ok(RefreshOutcome::Rejected),
            Err(OAuthClientError::UnsupportedOAuthError { .. }) => Err(HttpError::Configuration {
                reason: "unsupported OAuth error",
            }),
            Err(_) => Err(HttpError::Uncertain),
        }
    }

    fn validate(
        &self,
        token: &AccessToken,
        timeout: Duration,
    ) -> Result<ValidationOutcome, HttpError> {
        self.identity.check(token, timeout)
    }
}
