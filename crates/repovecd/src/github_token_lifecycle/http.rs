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
    github_oauth_client::{GitHubOAuthClient, RefreshResponse},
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
        match response.status().as_u16() {
            200 => {
                drain(response)?;
                Ok(ValidationOutcome::Accepted)
            }
            401 => {
                // A 401 already carries authenticated rejection evidence; a
                // body-read failure must not turn it into uncertainty.
                let _drained = drain(response);
                Ok(ValidationOutcome::Rejected)
            }
            _ => Err(HttpError::Uncertain),
        }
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
            // The token endpoint answered with an unrecognized error: the
            // exchange may already have consumed the rotating refresh token,
            // so conservatively treat it as uncertain.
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

#[cfg(test)]
mod tests {
    //! Status classification for the identity-validation request.
    //!
    //! Only a `200` accepts and only a `401` rejects the credential; every other
    //! status, including `403`, `429`, and `5xx`, is uncertain and releases
    //! nothing. These cases drive the real client against a loopback server so a
    //! change that widened the reject branch would fail here.

    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };

    use repovec_core::github_oauth::AccessToken;
    use repovec_test_helpers::recording_http::{RecordingServer, ScriptedResponse};

    use super::{GitHubIdentityClient, HttpError, ValidationOutcome};
    use crate::github_repository_client::GitHubApiEndpoint;

    /// A credential value that is header-safe and unmistakably fake.
    const TOKEN: &str = "gho_identity_probe";

    /// Builds a client pointed at `server` and sends one identity request.
    ///
    /// # Errors
    ///
    /// Returns the endpoint or client construction failure, or the request's
    /// [`HttpError`], so a broken fixture is reported as a failed test rather
    /// than a panic.
    fn check_against(
        server: &RecordingServer,
    ) -> Result<Result<ValidationOutcome, HttpError>, Box<dyn std::error::Error>> {
        let endpoint = GitHubApiEndpoint::new(server.origin())?;
        let client = GitHubIdentityClient::new(endpoint)?;
        Ok(client.check(&AccessToken::new(TOKEN, ["repo"]), Duration::from_secs(5)))
    }

    #[test]
    #[expect(
        clippy::panic_in_result_fn,
        reason = "the assertion is the failure report for a test that propagates setup errors"
    )]
    fn a_200_accepts_the_credential() -> Result<(), Box<dyn std::error::Error>> {
        let server = RecordingServer::start(vec![ScriptedResponse::new(200)])?;

        let outcome = check_against(&server)?;

        assert_eq!(
            outcome.ok(),
            Some(ValidationOutcome::Accepted),
            "a 200 must accept the credential"
        );
        assert_eq!(
            server.request_count(),
            1,
            "the check must make exactly one request"
        );
        Ok(())
    }

    #[test]
    #[expect(
        clippy::panic_in_result_fn,
        reason = "the assertion is the failure report for a test that propagates setup errors"
    )]
    fn a_401_rejects_the_credential() -> Result<(), Box<dyn std::error::Error>> {
        let server = RecordingServer::start(vec![ScriptedResponse::new(401)])?;

        let outcome = check_against(&server)?;

        assert_eq!(
            outcome.ok(),
            Some(ValidationOutcome::Rejected),
            "a 401 must reject the credential"
        );
        Ok(())
    }

    #[test]
    #[expect(
        clippy::panic_in_result_fn,
        reason = "the assertion is the failure report for a test that propagates setup errors"
    )]
    fn a_non_401_error_status_is_uncertain_and_never_rejects()
    -> Result<(), Box<dyn std::error::Error>> {
        for status in [403, 429, 500, 502, 503] {
            let server = RecordingServer::start(vec![ScriptedResponse::new(status)])?;

            let outcome = check_against(&server)?;

            assert!(
                matches!(outcome, Err(HttpError::Uncertain)),
                "status {status} must be uncertain, never a rejection, got {outcome:?}"
            );
        }
        Ok(())
    }

    /// Serves one response whose declared body is truncated by an early close.
    fn truncated_body_endpoint(status: u16) -> Result<String, Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut request = [0_u8; 1024];
                let _read = stream.read(&mut request);
                let head = format!(
                    "HTTP/1.1 {status} Response\r\nContent-Length: 64\r\nConnection: close\r\n\r\n"
                );
                let _written = stream.write_all(head.as_bytes());
            }
        });
        Ok(format!("http://{address}"))
    }

    /// Sends one identity request to a raw endpoint origin.
    fn check_origin(
        origin: &str,
    ) -> Result<Result<ValidationOutcome, HttpError>, Box<dyn std::error::Error>> {
        let endpoint = GitHubApiEndpoint::new(origin)?;
        let client = GitHubIdentityClient::new(endpoint)?;
        Ok(client.check(&AccessToken::new(TOKEN, ["repo"]), Duration::from_secs(5)))
    }

    #[test]
    fn a_truncated_401_body_still_rejects_but_a_truncated_200_is_uncertain() {
        let rejected_origin =
            truncated_body_endpoint(401).expect("the truncated 401 server should start");
        let rejected = check_origin(&rejected_origin).expect("401 check should run");
        assert_eq!(
            rejected,
            Ok(ValidationOutcome::Rejected),
            "a truncated 401 body must still reject the credential"
        );

        let accepted_origin =
            truncated_body_endpoint(200).expect("the truncated 200 server should start");
        let accepted = check_origin(&accepted_origin).expect("200 check should run");
        assert!(
            matches!(accepted, Err(HttpError::Uncertain)),
            "a truncated 200 body must stay uncertain, got {accepted:?}"
        );
    }
}
