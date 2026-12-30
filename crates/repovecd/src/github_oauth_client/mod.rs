//! HTTP adapter for GitHub OAuth device-flow and refresh endpoints.
//!
//! Refresh and device-authorization requests run through the upstream `oauth2`
//! crate, which owns request construction, status rules, and typed responses.
//! This crate supplies GitHub's response and error types, a bounded blocking
//! transport, and the mapping into domain values. The single device-token poll
//! remains a small direct request until roadmap item 1.4.2 retires the
//! handwritten polling state machine.

use std::time::{Duration, Instant};

use oauth2::{
    DeviceAuthorizationUrl,
    TokenUrl,
    reqwest::{
        blocking::{Client, Response},
        redirect::Policy,
    },
};
use repovec_core::github_oauth::{
    ClientId,
    DeviceAuthorization,
    DeviceCode,
    TokenPollOutcome,
    lifecycle::RefreshToken,
};
use tracing::{Span, info_span};

use crate::github_device_flow::DeviceFlowApi;

mod endpoints;
mod error;
mod exchange;
mod observability;
mod response;
mod support;
mod token;
mod token_errors;
mod token_outcomes;
mod transport;

pub use endpoints::DeviceFlowEndpoints;
use endpoints::{device_authorization_url, token_url};
pub use error::OAuthClientError;
use exchange::upstream_client;
use observability::{info_http_request, info_token_poll, info_token_poll_outcome};
pub use response::RefreshResponse;
use support::{decode, join_scopes, read_body, scope_count};
use token::GitHubTokenResponse;
use token_outcomes::device_poll_outcome;
use transport::{OAuthHttpClient, TransportConfig};

/// OAuth grant identifier sent when polling a device authorization.
const DEVICE_CODE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// Connection deadline applied to requests made by the adapter.
const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Overall deadline applied to each request made by the adapter.
const HTTP_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Largest device-code response body the adapter accepts.
pub(super) const DEVICE_CODE_RESPONSE_LIMIT: u64 = 16 * 1024;
/// Largest token response body the adapter accepts.
pub(super) const MAX_TOKEN_RESPONSE_BYTES: u64 = 16 * 1024;

/// Request metadata shared by the device-code and poll sends.
struct RequestScope<'a> {
    /// Span the send is recorded under.
    span: &'a Span,
    /// OAuth client identifier.
    client_id: &'a ClientId,
    /// Per-request timeout.
    timeout: Duration,
}

/// Blocking OAuth client used by repovecd.
#[derive(Debug)]
pub struct GitHubOAuthClient {
    /// Endpoint pair validated when this client is constructed.
    endpoints: DeviceFlowEndpoints,
    /// Validated upstream token endpoint.
    token_url: TokenUrl,
    /// Validated upstream device-authorization endpoint.
    device_code_url: DeviceAuthorizationUrl,
    /// Blocking HTTP client with redirects disabled and bounded timeouts.
    http: Client,
}

impl GitHubOAuthClient {
    /// Creates a client for the supplied endpoints.
    ///
    /// # Errors
    ///
    /// Returns an error if either endpoint URL is invalid or the underlying
    /// HTTP client cannot be constructed.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovecd::github_oauth_client::{DeviceFlowEndpoints, GitHubOAuthClient};
    /// GitHubOAuthClient::new(DeviceFlowEndpoints::github())?;
    ///
    /// # Ok::<(), repovecd::github_oauth_client::OAuthClientError>(())
    /// ```
    pub fn new(endpoints: DeviceFlowEndpoints) -> Result<Self, OAuthClientError> {
        let token_url = token_url(endpoints.token_url())?;
        let device_code_url = device_authorization_url(endpoints.device_code_url())?;
        let http = Client::builder()
            .redirect(Policy::none())
            .connect_timeout(HTTP_CONNECT_TIMEOUT)
            .timeout(HTTP_REQUEST_TIMEOUT)
            .build()
            .map_err(OAuthClientError::BuildHttpClient)?;
        Ok(Self {
            endpoints,
            token_url,
            device_code_url,
            http,
        })
    }

    /// Requests a device code and user code from the authorization server.
    ///
    /// # Errors
    ///
    /// Returns a typed error for transport failures, non-success server
    /// responses, oversized bodies, or malformed response bodies.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// use repovec_core::github_oauth::ClientId;
    /// use repovecd::github_oauth_client::{DeviceFlowEndpoints, GitHubOAuthClient};
    ///
    /// let client = GitHubOAuthClient::new(DeviceFlowEndpoints::github())?;
    /// let authorization = client.request_device_code(
    ///     &ClientId::new("github-client-id"),
    ///     ["repo"],
    ///     std::time::Duration::from_secs(30),
    /// )?;
    /// assert_eq!(authorization.interval.as_secs(), 5);
    ///
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn request_device_code<I, S>(
        &self,
        client_id: &ClientId,
        scopes: I,
        timeout: Duration,
    ) -> Result<DeviceAuthorization, OAuthClientError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let scope_list: Vec<String> = scopes
            .into_iter()
            .map(|scope| scope.as_ref().to_owned())
            .collect();
        let scope_text = join_scopes(&scope_list);
        let span = info_span!(
            "github_oauth.request_device_code",
            scope_count = scope_count(&scope_text)
        );
        let started_at = Instant::now();
        let transport = OAuthHttpClient::new(
            TransportConfig {
                http: &self.http,
                timeout,
                endpoint: "device-code",
                span: &span,
            },
            DEVICE_CODE_RESPONSE_LIMIT,
        );
        let client = upstream_client(
            client_id,
            self.token_url.clone(),
            self.device_code_url.clone(),
        );
        let result =
            span.in_scope(|| exchange::request_device_code(&client, &transport, &scope_list));
        record_http_outcome(&span, &transport, started_at);
        result
    }

    /// Polls the token endpoint exactly once.
    ///
    /// # Errors
    ///
    /// Returns a typed error for transport failures, oversized bodies,
    /// malformed success or error responses, and OAuth errors that are not
    /// part of the device-flow polling contract.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// use repovec_core::github_oauth::{ClientId, DeviceCode, TokenPollOutcome};
    /// use repovecd::github_oauth_client::{DeviceFlowEndpoints, GitHubOAuthClient};
    ///
    /// let client = GitHubOAuthClient::new(DeviceFlowEndpoints::github())?;
    /// let outcome = client.poll_token(
    ///     &ClientId::new("github-client-id"),
    ///     &DeviceCode::new("device-code"),
    ///     std::time::Duration::from_secs(30),
    /// )?;
    /// match outcome {
    ///     TokenPollOutcome::Authorized(issued) => {
    ///         assert!(
    ///             issued
    ///                 .access_token
    ///                 .scopes()
    ///                 .iter()
    ///                 .any(|scope| scope == "repo"),
    ///             "the authorized token retains the granted repository scope"
    ///         );
    ///     }
    ///     TokenPollOutcome::AuthorizationPending => {}
    ///     TokenPollOutcome::SlowDown => {}
    ///     TokenPollOutcome::AccessDenied => {}
    ///     TokenPollOutcome::ExpiredToken => {}
    /// }
    ///
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn poll_token(
        &self,
        client_id: &ClientId,
        device_code: &DeviceCode,
        timeout: Duration,
    ) -> Result<TokenPollOutcome, OAuthClientError> {
        let span = info_span!("github_oauth.poll_token");
        let started_at = Instant::now();
        let request = RequestScope {
            span: &span,
            client_id,
            timeout,
        };
        let response = self.send_token_poll_request(&request, device_code)?;
        info_token_poll(&span, response.status(), started_at);

        let is_success = response.status().is_success();
        let body = read_body(response, MAX_TOKEN_RESPONSE_BYTES, "token")?;
        let wire: GitHubTokenResponse = decode(&body, "token")?;
        let outcome = device_poll_outcome(wire, is_success)?;
        info_token_poll_outcome(&span, &outcome);
        Ok(outcome)
    }

    /// Exchanges a refresh credential for a replacement pair.
    ///
    /// GitHub rotates both credentials: once the refresh succeeds, the previous
    /// refresh token and access token stop working, and an expiring replacement
    /// must carry a new refresh token. A `bad_refresh_token` or `invalid_grant`
    /// response is a terminal rejection; transport, `403`, `429`, and `5xx`
    /// responses remain adapter errors, which the lifecycle treats as uncertain
    /// and never replays. No request carries a client secret, a scope override,
    /// or a token in the URL.
    ///
    /// # Errors
    ///
    /// Returns a typed error for transport failures, oversized bodies,
    /// malformed responses, and OAuth errors outside the refresh contract.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// use repovec_core::github_oauth::{ClientId, lifecycle::RefreshToken};
    /// use repovecd::github_oauth_client::{DeviceFlowEndpoints, GitHubOAuthClient, RefreshResponse};
    ///
    /// let client = GitHubOAuthClient::new(DeviceFlowEndpoints::github())?;
    /// let outcome = client.refresh_credential(
    ///     &ClientId::new("github-client-id"),
    ///     &RefreshToken::new("ghr_refresh"),
    ///     std::time::Duration::from_secs(30),
    /// )?;
    /// match outcome {
    ///     RefreshResponse::Refreshed(issued) => {
    ///         assert!(
    ///             !issued.access_token.secret().is_empty(),
    ///             "a successful refresh returns a replacement access token"
    ///         );
    ///     }
    ///     RefreshResponse::Rejected => {}
    /// }
    ///
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn refresh_credential(
        &self,
        client_id: &ClientId,
        refresh_token: &RefreshToken,
        timeout: Duration,
    ) -> Result<RefreshResponse, OAuthClientError> {
        let span = info_span!("github_oauth.refresh");
        let started_at = Instant::now();
        let transport = OAuthHttpClient::new(
            TransportConfig {
                http: &self.http,
                timeout,
                endpoint: "token",
                span: &span,
            },
            MAX_TOKEN_RESPONSE_BYTES,
        );
        let client = upstream_client(
            client_id,
            self.token_url.clone(),
            self.device_code_url.clone(),
        );
        let result = span.in_scope(|| exchange::refresh(&client, &transport, refresh_token));
        record_http_outcome(&span, &transport, started_at);
        result
    }

    /// Sends one token poll while keeping the device code out of diagnostics.
    /// For example, the form carries the supplied code and the device grant identifier.
    fn send_token_poll_request(
        &self,
        request: &RequestScope<'_>,
        device_code: &DeviceCode,
    ) -> Result<Response, OAuthClientError> {
        request
            .span
            .in_scope(|| {
                self.http
                    .post(self.endpoints.token_url())
                    .timeout(request.timeout)
                    .header("Accept", "application/json")
                    .form(&[
                        ("client_id", request.client_id.as_str()),
                        ("device_code", device_code.secret()),
                        ("grant_type", DEVICE_CODE_GRANT_TYPE),
                    ])
                    .send()
            })
            .map_err(OAuthClientError::HttpRequest)
    }
}

/// Emits status and duration metrics when the transport observed a response.
fn record_http_outcome(span: &Span, transport: &OAuthHttpClient<'_>, started_at: Instant) {
    if let Some(status) = transport.last_status() {
        info_http_request(span, status, started_at);
    }
}

impl DeviceFlowApi for GitHubOAuthClient {
    type Error = OAuthClientError;

    fn request_device_code(
        &self,
        client_id: &ClientId,
        scopes: &[String],
        timeout: Duration,
    ) -> Result<DeviceAuthorization, Self::Error> {
        self.request_device_code(client_id, scopes, timeout)
    }

    fn poll_token(
        &self,
        client_id: &ClientId,
        authorization: &DeviceAuthorization,
        timeout: Duration,
    ) -> Result<TokenPollOutcome, Self::Error> {
        self.poll_token(client_id, &authorization.device_code, timeout)
    }
}

#[cfg(test)]
mod tests;
