//! HTTP adapter for GitHub OAuth device-flow and refresh endpoints.
//!
//! It sends bounded form requests and maps GitHub responses to domain values.

use std::time::{Duration, Instant};

use oauth2::reqwest::{
    blocking::{Client, Response},
    redirect::Policy,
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
mod observability;
mod response;
mod support;
mod wire;

pub use endpoints::DeviceFlowEndpoints;
use endpoints::{validate_device_code_url, validate_token_url};
pub use error::OAuthClientError;
use observability::{info_http_request, info_token_poll, info_token_poll_outcome};
pub use response::RefreshResponse;
use support::{
    decode,
    ensure_device_code_status,
    join_scopes,
    read_body,
    refresh_outcome,
    scope_count,
    token_poll_outcome,
};
use wire::DeviceCodeWire;

/// OAuth grant identifier sent when polling a device authorization.
const DEVICE_CODE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// OAuth grant identifier sent when exchanging a refresh credential.
const REFRESH_GRANT_TYPE: &str = "refresh_token";
/// Polling delay used when GitHub omits the interval from its response.
const DEFAULT_DEVICE_POLL_INTERVAL: Duration = Duration::from_secs(5);
/// Connection deadline applied to requests made by the adapter.
const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Overall deadline applied to each request made by the adapter.
const HTTP_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Largest device-code response body the adapter accepts.
const DEVICE_CODE_RESPONSE_LIMIT: u64 = 16 * 1024;
/// Largest token response body the adapter accepts.
pub(super) const MAX_TOKEN_RESPONSE_BYTES: u64 = 16 * 1024;

/// Blocking OAuth client used by repovecd.
#[derive(Debug)]
pub struct GitHubOAuthClient {
    /// Endpoint pair validated when this client is constructed.
    endpoints: DeviceFlowEndpoints,
    /// Blocking HTTP client with redirects disabled and bounded timeouts.
    http: Client,
}

/// Request metadata shared by the device-code and poll sends.
struct RequestScope<'a> {
    /// Span the send is recorded under.
    span: &'a Span,
    /// OAuth client identifier.
    client_id: &'a ClientId,
    /// Per-request timeout.
    timeout: Duration,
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
        validate_device_code_url(endpoints.device_code_url())?;
        validate_token_url(endpoints.token_url())?;
        let http = Client::builder()
            .redirect(Policy::none())
            .connect_timeout(HTTP_CONNECT_TIMEOUT)
            .timeout(HTTP_REQUEST_TIMEOUT)
            .build()
            .map_err(OAuthClientError::BuildHttpClient)?;
        Ok(Self { endpoints, http })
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
        let scope = join_scopes(scopes);
        let span = info_span!(
            "github_oauth.request_device_code",
            scope_count = scope_count(&scope)
        );
        let started_at = Instant::now();
        let request = RequestScope {
            span: &span,
            client_id,
            timeout,
        };
        let response = self.send_device_code_request(&request, &scope)?;
        info_http_request(&span, response.status(), started_at);
        ensure_device_code_status(response.status(), &span)?;

        let body = read_body(response, DEVICE_CODE_RESPONSE_LIMIT, "device-code")?;
        decode::<DeviceCodeWire>(&body, "device-code").map(DeviceCodeWire::into_domain)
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
        let outcome = token_poll_outcome(decode(&body, "token")?, is_success)?;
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
        let response = span
            .in_scope(|| {
                self.http
                    .post(self.endpoints.token_url())
                    .timeout(timeout)
                    .header("Accept", "application/json")
                    .form(&[
                        ("client_id", client_id.as_str()),
                        ("grant_type", REFRESH_GRANT_TYPE),
                        ("refresh_token", refresh_token.secret()),
                    ])
                    .send()
            })
            .map_err(OAuthClientError::Refresh)?;
        info_http_request(&span, response.status(), started_at);

        let status = response.status();
        let body = read_body(response, MAX_TOKEN_RESPONSE_BYTES, "token")?;
        refresh_outcome(decode(&body, "token")?, status)
    }

    /// Sends the client identifier and joined scopes within the request span.
    /// For example, `repo read:org` is sent as one scope parameter.
    fn send_device_code_request(
        &self,
        request: &RequestScope<'_>,
        scope: &str,
    ) -> Result<Response, OAuthClientError> {
        request
            .span
            .in_scope(|| {
                self.http
                    .post(self.endpoints.device_code_url())
                    .timeout(request.timeout)
                    .header("Accept", "application/json")
                    .form(&[("client_id", request.client_id.as_str()), ("scope", scope)])
                    .send()
            })
            .map_err(OAuthClientError::RequestDeviceCode)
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
            .map_err(OAuthClientError::PollToken)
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
