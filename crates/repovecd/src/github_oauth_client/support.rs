//! Response handling and request-shaping helpers for the OAuth adapter.
//!
//! It bounds device-poll bodies, decodes wire types, and shapes scopes.

use std::io::Read;

use oauth2::reqwest::blocking::Response;
use serde::de::DeserializeOwned;

use super::OAuthClientError;

/// Reads a response body through a hard cap.
pub(super) fn read_body(
    response: Response,
    limit: u64,
    endpoint: &'static str,
) -> Result<Vec<u8>, OAuthClientError> {
    if response
        .content_length()
        .is_some_and(|declared| declared > limit)
    {
        return Err(OAuthClientError::ResponseTooLarge { endpoint });
    }
    let mut body = Vec::new();
    response
        .take(limit.saturating_add(1))
        .read_to_end(&mut body)
        .map_err(OAuthClientError::ReadBody)?;
    if u64::try_from(body.len()).unwrap_or(u64::MAX) > limit {
        return Err(OAuthClientError::ResponseTooLarge { endpoint });
    }
    Ok(body)
}

/// Decodes a bounded response body into its wire type.
pub(super) fn decode<T: DeserializeOwned>(
    body: &[u8],
    endpoint: &'static str,
) -> Result<T, OAuthClientError> {
    serde_json::from_slice(body).map_err(|error| OAuthClientError::DecodeResponse {
        endpoint,
        line: error.line(),
        column: error.column(),
    })
}

/// Counts non-empty whitespace-separated scope names for span metadata.
/// For example, `repo read:org` produces the count `2`.
pub(super) fn scope_count(scopes: &str) -> usize {
    scopes
        .split_whitespace()
        .filter(|scope| !scope.is_empty())
        .count()
}

/// Joins scope names with the space separator expected by the request API.
/// For example, scope names `repo` and `read:org` become `repo read:org`.
pub(super) fn join_scopes<I, S>(scopes: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut joined = String::new();
    for scope in scopes {
        if !joined.is_empty() {
            joined.push(' ');
        }
        joined.push_str(scope.as_ref());
    }
    joined
}
