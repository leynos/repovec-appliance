//! Unit tests for OAuth adapter helpers.
//!
//! They cover endpoint validation, response mapping, and error redaction.

use oauth2::reqwest::StatusCode;
use repovec_core::github_oauth::TokenPollOutcome;
use serde_json::json;

use super::{
    DeviceFlowEndpoints,
    GitHubOAuthClient,
    OAuthClientError,
    RefreshResponse,
    join_scopes,
    token::{GitHubErrorResponse, GitHubTokenResponse},
    token_outcomes::{
        device_poll_outcome,
        refresh_outcome_from_error,
        refresh_outcome_from_success,
    },
};

/// Parses a token response body from JSON text.
fn token_response(value: serde_json::Value) -> GitHubTokenResponse {
    serde_json::from_value(value).expect("the test token body must decode")
}

/// Builds a bearer token body with the supplied access and error fields.
fn assert_token_body(access_token: Option<&str>, error: Option<&str>) -> serde_json::Value {
    let mut body = serde_json::Map::new();
    body.insert("token_type".to_owned(), json!("bearer"));
    if let Some(access) = access_token {
        body.insert("access_token".to_owned(), json!(access));
        body.insert("expires_in".to_owned(), json!(60));
    }
    if let Some(code) = error {
        body.insert("error".to_owned(), json!(code));
    }
    serde_json::Value::Object(body)
}

#[test]
fn scopes_are_joined_with_spaces() {
    assert_eq!(
        join_scopes(["repo", "read:org"]),
        "repo read:org",
        "scopes must be joined with a single space"
    );
}

#[rstest::rstest]
#[case::device_code(
    GitHubOAuthClient::new(DeviceFlowEndpoints::new("not a URL", "https://example.test/token",)),
    ExpectedEndpointError::DeviceCode
)]
#[case::token(
    GitHubOAuthClient::new(DeviceFlowEndpoints::new("https://example.test/device", "not a URL",)),
    ExpectedEndpointError::Token
)]
fn invalid_endpoint_url_is_rejected(
    #[case] result: Result<GitHubOAuthClient, OAuthClientError>,
    #[case] expected: ExpectedEndpointError,
) {
    let matches_expected = match expected {
        ExpectedEndpointError::DeviceCode => {
            matches!(result, Err(OAuthClientError::InvalidDeviceCodeUrl(_)))
        }
        ExpectedEndpointError::Token => matches!(result, Err(OAuthClientError::InvalidTokenUrl(_))),
    };

    assert!(matches_expected, "expected {expected:?}, got {result:?}");
}

#[derive(Clone, Copy, Debug)]
enum ExpectedEndpointError {
    DeviceCode,
    Token,
}

#[rstest::rstest]
#[case::authorization_pending("authorization_pending", TokenPollOutcome::AuthorizationPending)]
#[case::slow_down("slow_down", TokenPollOutcome::SlowDown)]
#[case::access_denied("access_denied", TokenPollOutcome::AccessDenied)]
#[case::expired_token("expired_token", TokenPollOutcome::ExpiredToken)]
fn token_poll_maps_device_flow_error_codes(
    #[case] error: &str,
    #[case] expected: TokenPollOutcome,
) {
    let body = token_response(assert_token_body(None, Some(error)));
    let outcome =
        device_poll_outcome(body, false).expect("known device-flow error should map to an outcome");

    assert_eq!(
        outcome, expected,
        "each known OAuth error code must map to its expected poll outcome"
    );
}

#[derive(Clone, Copy, Debug)]
enum ExpectedPollError {
    UnsupportedError,
    MissingErrorField,
    MissingAccessToken,
    MissingTokenType,
    UnsupportedTokenType,
    RefreshLifetimeWithoutToken,
    UnrepresentableLifetime,
    ConflictingFields,
}

impl ExpectedPollError {
    fn assert_matches(self, error: &OAuthClientError) {
        let matches_expected = match self {
            Self::UnsupportedError => matches!(error, OAuthClientError::UnsupportedOAuthError),
            Self::MissingErrorField => {
                matches!(error, OAuthClientError::ReadTokenErrorWithoutErrorField)
            }
            Self::MissingAccessToken => matches!(error, OAuthClientError::MissingAccessToken),
            Self::MissingTokenType => matches!(error, OAuthClientError::MissingTokenType),
            Self::UnsupportedTokenType => {
                matches!(error, OAuthClientError::UnsupportedTokenType)
            }
            Self::RefreshLifetimeWithoutToken => {
                matches!(error, OAuthClientError::RefreshLifetimeWithoutToken)
            }
            Self::UnrepresentableLifetime => {
                matches!(error, OAuthClientError::UnrepresentableLifetime { .. })
            }
            Self::ConflictingFields => {
                matches!(error, OAuthClientError::ConflictingTokenResponse)
            }
        };

        assert!(matches_expected, "expected {self:?}, got {error:?}");
    }
}

#[rstest::rstest]
#[case::unsupported_error_code(
    assert_token_body(None, Some("invalid_grant")),
    false,
    ExpectedPollError::UnsupportedError
)]
#[case::missing_error_code(
    json!({}),
    false,
    ExpectedPollError::MissingErrorField
)]
#[case::empty_access_token(
    assert_token_body(Some(""), None),
    true,
    ExpectedPollError::MissingAccessToken
)]
#[case::missing_access_token(
    json!({ "token_type": "bearer" }),
    true,
    ExpectedPollError::MissingAccessToken
)]
#[case::missing_token_type(
    json!({ "access_token": "gho_token" }),
    true,
    ExpectedPollError::MissingTokenType
)]
#[case::unsupported_token_type(
    json!({ "access_token": "gho_token", "token_type": "mac" }),
    true,
    ExpectedPollError::UnsupportedTokenType
)]
#[case::refresh_lifetime_without_token(
    json!({
        "access_token": "gho_token",
        "token_type": "bearer",
        "expires_in": 60,
        "refresh_token_expires_in": 600
    }),
    true,
    ExpectedPollError::RefreshLifetimeWithoutToken
)]
#[case::unrepresentable_lifetime(
    json!({
        "access_token": "gho_token",
        "token_type": "bearer",
        "expires_in": u64::MAX
    }),
    true,
    ExpectedPollError::UnrepresentableLifetime
)]
#[case::conflicting_fields(
    json!({
        "access_token": "gho_token",
        "token_type": "bearer",
        "error": "authorization_pending"
    }),
    true,
    ExpectedPollError::ConflictingFields
)]
fn token_poll_rejects_invalid_responses(
    #[case] body: serde_json::Value,
    #[case] is_success: bool,
    #[case] expected_error: ExpectedPollError,
) {
    let result = device_poll_outcome(token_response(body), is_success);

    let Err(error) = result else {
        panic!("invalid token response should be rejected");
    };
    expected_error.assert_matches(&error);
}

#[test]
fn a_refresh_credential_is_rejected_only_by_a_classifiable_status() {
    for status in [
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::FORBIDDEN,
        StatusCode::TOO_MANY_REQUESTS,
    ] {
        let error: GitHubErrorResponse = serde_json::from_value(json!({
            "error": "invalid_grant"
        }))
        .expect("the error body must decode");
        let result = refresh_outcome_from_error(&error, status);
        assert!(
            matches!(result, Err(OAuthClientError::UnexpectedStatus { .. })),
            "{status} must stay uncertain instead of retiring the credential"
        );
    }
    for status in [StatusCode::BAD_REQUEST, StatusCode::UNAUTHORIZED] {
        let error: GitHubErrorResponse = serde_json::from_value(json!({
            "error": "invalid_grant"
        }))
        .expect("the error body must decode");
        let result = refresh_outcome_from_error(&error, status);
        assert!(
            matches!(result, Ok(RefreshResponse::Rejected)),
            "{status} with invalid_grant must reject the refresh credential"
        );
    }
    let github_rejection = token_response(assert_token_body(None, Some("invalid_grant")));
    assert!(
        matches!(
            refresh_outcome_from_success(github_rejection, StatusCode::OK),
            Ok(RefreshResponse::Rejected)
        ),
        "a GitHub 200 rejection body with invalid_grant must reject the refresh credential"
    );
}

#[test]
fn a_successful_refresh_returns_the_rotated_pair() {
    let refreshed = refresh_outcome_from_success(
        token_response(json!({
            "access_token": "gho_new",
            "token_type": "bearer",
            "expires_in": 60,
            "refresh_token": "ghr_replacement"
        })),
        StatusCode::OK,
    )
    .expect("a complete rotating refresh body must publish the replacement");
    let RefreshResponse::Refreshed(issued) = refreshed else {
        panic!("a successful refresh body must publish the replacement");
    };
    assert_eq!(
        issued.access_token.secret(),
        "gho_new",
        "the replacement carries the new access token"
    );
    assert_eq!(
        issued
            .refresh_token
            .as_ref()
            .map(repovec_core::github_oauth::lifecycle::RefreshToken::secret),
        Some("ghr_replacement"),
        "the replacement carries the newly issued refresh token"
    );
}

#[test]
fn an_expiring_refresh_response_requires_a_new_refresh_token() {
    let missing = token_response(assert_token_body(Some("gho_new"), None));
    let missing_result = refresh_outcome_from_success(missing, StatusCode::OK);
    assert!(
        matches!(
            missing_result,
            Err(OAuthClientError::ExpiringRefreshWithoutToken)
        ),
        "an expiring replacement without a refresh token must be rejected, got {missing_result:?}"
    );

    let empty = token_response(json!({
        "access_token": "gho_new",
        "token_type": "bearer",
        "expires_in": 60,
        "refresh_token": ""
    }));
    let empty_result = refresh_outcome_from_success(empty, StatusCode::OK);
    assert!(
        matches!(
            empty_result,
            Err(OAuthClientError::ExpiringRefreshWithoutToken)
        ),
        "an empty replacement refresh token must be rejected, got {empty_result:?}"
    );
}

#[test]
fn a_non_expiring_refresh_response_needs_no_refresh_token() {
    let non_expiring = token_response(json!({
        "access_token": "gho_static",
        "token_type": "bearer"
    }));
    let refreshed = refresh_outcome_from_success(non_expiring, StatusCode::OK)
        .expect("a non-expiring refresh response is valid without a refresh token");
    let RefreshResponse::Refreshed(issued) = refreshed else {
        panic!("a successful non-expiring refresh must publish the replacement");
    };
    assert!(
        issued.lifetime.access.is_none(),
        "a non-expiring replacement keeps its absent access deadline"
    );
    assert!(
        issued.refresh_token.is_none(),
        "a non-expiring replacement does not invent a refresh token"
    );
}

#[test]
fn a_braced_token_type_is_accepted_case_insensitively() {
    let body = token_response(json!({
        "access_token": "gho_token",
        "token_type": "Bearer"
    }));

    let outcome = device_poll_outcome(body, true).expect("a bearer token type should be accepted");

    assert!(
        matches!(outcome, TokenPollOutcome::Authorized(_)),
        "a bearer token type should authorize the flow"
    );
}
