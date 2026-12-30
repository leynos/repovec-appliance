//! Unit tests for OAuth adapter helpers.
//!
//! They cover endpoint validation, response mapping, and error redaction.

use oauth2::reqwest::StatusCode;
use repovec_core::github_oauth::TokenPollOutcome;

use super::{
    DeviceFlowEndpoints,
    GitHubOAuthClient,
    OAuthClientError,
    RefreshResponse,
    join_scopes,
    support::refresh_outcome,
    token_poll_outcome,
    wire::TokenResponseWire,
};

/// Builds a token response with the supplied success and error fields.
fn token_response(access_token: Option<&str>, error: Option<&str>) -> TokenResponseWire {
    TokenResponseWire {
        access_token: access_token.map(str::to_owned),
        token_type: access_token.map(|_| "bearer".to_owned()),
        expires_in: access_token.map(|_| 60),
        refresh_token: None,
        refresh_token_expires_in: None,
        error: error.map(str::to_owned),
        scope: None,
    }
}

/// Builds a complete rotating refresh response.
fn refresh_response(access_token: Option<&str>, error: Option<&str>) -> TokenResponseWire {
    TokenResponseWire {
        refresh_token: access_token.map(|_| "ghr_replacement".to_owned()),
        ..token_response(access_token, error)
    }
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
    let outcome = token_poll_outcome(token_response(None, Some(error)), false)
        .expect("known device-flow error should map to an outcome");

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
    token_response(None, Some("invalid_grant")),
    false,
    ExpectedPollError::UnsupportedError
)]
#[case::missing_error_code(
    token_response(None, None),
    false,
    ExpectedPollError::MissingErrorField
)]
#[case::empty_access_token(
    token_response(Some(""), None),
    true,
    ExpectedPollError::MissingAccessToken
)]
#[case::missing_access_token(
    TokenResponseWire {
        access_token: None,
        token_type: Some("bearer".to_owned()),
        expires_in: None,
        refresh_token: None,
        refresh_token_expires_in: None,
        error: None,
        scope: None,
    },
    true,
    ExpectedPollError::MissingAccessToken,
)]
#[case::missing_token_type(
    TokenResponseWire {
        access_token: Some("gho_token".to_owned()),
        token_type: None,
        expires_in: None,
        refresh_token: None,
        refresh_token_expires_in: None,
        error: None,
        scope: None,
    },
    true,
    ExpectedPollError::MissingTokenType,
)]
#[case::unsupported_token_type(
    TokenResponseWire {
        access_token: Some("gho_token".to_owned()),
        token_type: Some("mac".to_owned()),
        expires_in: None,
        refresh_token: None,
        refresh_token_expires_in: None,
        error: None,
        scope: None,
    },
    true,
    ExpectedPollError::UnsupportedTokenType,
)]
#[case::refresh_lifetime_without_token(
    TokenResponseWire {
        access_token: Some("gho_token".to_owned()),
        token_type: Some("bearer".to_owned()),
        expires_in: Some(60),
        refresh_token: None,
        refresh_token_expires_in: Some(600),
        error: None,
        scope: None,
    },
    true,
    ExpectedPollError::RefreshLifetimeWithoutToken,
)]
#[case::unrepresentable_lifetime(
    TokenResponseWire {
        access_token: Some("gho_token".to_owned()),
        token_type: Some("bearer".to_owned()),
        expires_in: Some(u64::MAX),
        refresh_token: None,
        refresh_token_expires_in: None,
        error: None,
        scope: None,
    },
    true,
    ExpectedPollError::UnrepresentableLifetime,
)]
#[case::conflicting_fields(
    token_response(Some("gho_token"), Some("authorization_pending")),
    true,
    ExpectedPollError::ConflictingFields
)]
fn token_poll_rejects_invalid_responses(
    #[case] body: TokenResponseWire,
    #[case] is_success: bool,
    #[case] expected_error: ExpectedPollError,
) {
    let result = token_poll_outcome(body, is_success);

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
        let result = refresh_outcome(token_response(None, Some("invalid_grant")), status);
        assert!(
            matches!(result, Err(OAuthClientError::UnexpectedStatus { .. })),
            "{status} must stay uncertain instead of retiring the credential"
        );
    }
    for status in [
        StatusCode::OK,
        StatusCode::BAD_REQUEST,
        StatusCode::UNAUTHORIZED,
    ] {
        let result = refresh_outcome(refresh_response(None, Some("invalid_grant")), status);
        assert!(
            matches!(result, Ok(RefreshResponse::Rejected)),
            "{status} with invalid_grant must reject the refresh credential"
        );
    }
    let refreshed = refresh_outcome(refresh_response(Some("gho_new"), None), StatusCode::OK)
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
    let missing = token_response(Some("gho_new"), None);
    let missing_result = refresh_outcome(missing, StatusCode::OK);
    assert!(
        matches!(
            missing_result,
            Err(OAuthClientError::ExpiringRefreshWithoutToken)
        ),
        "an expiring replacement without a refresh token must be rejected, got {missing_result:?}"
    );

    let mut empty = refresh_response(Some("gho_new"), None);
    empty.refresh_token = Some(String::new());
    let empty_result = refresh_outcome(empty, StatusCode::OK);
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
    let mut non_expiring = token_response(Some("gho_static"), None);
    non_expiring.expires_in = None;
    let refreshed = refresh_outcome(non_expiring, StatusCode::OK)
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
    let mut body = token_response(Some("gho_token"), None);
    body.token_type = Some("Bearer".to_owned());

    let outcome = token_poll_outcome(body, true).expect("a bearer token type should be accepted");

    assert!(
        matches!(outcome, TokenPollOutcome::Authorized(_)),
        "a bearer token type should authorize the flow"
    );
}

#[test]
fn non_success_device_code_status_is_rejected() {
    let result = super::ensure_device_code_status(StatusCode::BAD_GATEWAY, &tracing::Span::none());

    assert!(
        matches!(result, Err(OAuthClientError::UnexpectedStatus { .. })),
        "a non-success device-code status must be rejected"
    );
}
