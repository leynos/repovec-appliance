//! Scripted responses and request checks for the token-lifecycle workflow.
//!
//! The workflow exercises the real lifecycle operation against a local
//! loopback server. Keeping the scripted OAuth responses and the request
//! contract here lets the example driver and the process-level integration
//! test share one sequence without coupling either to a live GitHub account.

use std::error::Error;

use crate::recording_http::{RecordedRequest, ScriptedResponse};

/// OAuth client identifier used by the local workflow.
pub const CLIENT_ID: &str = "repovec-lifecycle-test";

/// Builds the scripted responses for every workflow step.
///
/// The sequence covers one interactive login, one refresh exchange, the
/// restart validation, a rejected refresh, the interactive reauthentication
/// device flow, and the final validation of the reauthenticated credential.
#[must_use]
pub fn scripted_responses() -> Vec<ScriptedResponse> {
    vec![
        ScriptedResponse::new(200).with_body(concat!(
            r#"{"device_code":"device-login","user_code":"USER-LOGIN","#,
            r#""verification_uri":"https://github.com/login/device","#,
            r#""expires_in":900,"interval":0}"#
        )),
        ScriptedResponse::new(200).with_body(concat!(
            r#"{"access_token":"gho_login_access","token_type":"bearer","#,
            r#""scope":"repo","refresh_token":"ghr_login_refresh","#,
            r#""expires_in":60,"refresh_token_expires_in":7200}"#
        )),
        ScriptedResponse::new(200).with_body(concat!(
            r#"{"access_token":"gho_refresh_access","token_type":"bearer","#,
            r#""scope":"repo","refresh_token":"ghr_refresh_refresh","#,
            r#""expires_in":3600,"refresh_token_expires_in":7200}"#
        )),
        ScriptedResponse::new(200).with_body(r#"{"login":"octocat"}"#),
        ScriptedResponse::new(200).with_body(r#"{"error":"bad_refresh_token"}"#),
        ScriptedResponse::new(200).with_body(concat!(
            r#"{"device_code":"device-reauth","user_code":"USER-REAUTH","#,
            r#""verification_uri":"https://github.com/login/device","#,
            r#""expires_in":900,"interval":0}"#
        )),
        ScriptedResponse::new(200).with_body(concat!(
            r#"{"access_token":"gho_reauth_access","token_type":"bearer","#,
            r#""scope":"repo","refresh_token":"ghr_reauth_refresh","#,
            r#""expires_in":3600,"refresh_token_expires_in":7200}"#
        )),
        ScriptedResponse::new(200).with_body(r#"{"login":"octocat"}"#),
    ]
}

/// Returns the scripted request at `index` or names the missing step.
fn request_at(
    requests: &[RecordedRequest],
    index: usize,
) -> Result<&RecordedRequest, Box<dyn Error>> {
    requests
        .get(index)
        .ok_or_else(|| std::io::Error::other(format!("missing scripted request {index}")).into())
}

/// Verifies every scripted request's method, path, and secret-free target.
///
/// # Errors
///
/// Returns an error naming the first request or body that violates the
/// workflow contract.
pub fn require_requests(requests: &[RecordedRequest]) -> Result<(), Box<dyn Error>> {
    require_paths(requests)?;
    require_secret_free_targets(requests)?;
    require_body(
        requests,
        0,
        &["client_id=repovec-lifecycle-test", "scope=repo"],
        "the device-code body must carry client and scope",
    )?;
    require_body(
        requests,
        1,
        &[
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code",
            "device_code=device-login",
        ],
        "the poll body must carry the device grant",
    )?;
    require_body(
        requests,
        2,
        &[
            "grant_type=refresh_token",
            "refresh_token=ghr_login_refresh",
        ],
        "the refresh must submit the login refresh token",
    )?;
    require_token_validation(
        requests,
        3,
        "Bearer gho_refresh_access",
        "the restart validation must send the refreshed access token to GET /user",
    )?;
    require_body(
        requests,
        4,
        &["refresh_token=ghr_refresh_refresh"],
        "the rejected refresh must submit the rotated token",
    )?;
    require_body(
        requests,
        5,
        &["client_id=repovec-lifecycle-test", "scope=repo"],
        "the reauthentication device-code body must carry client and scope",
    )?;
    require_body(
        requests,
        6,
        &["device_code=device-reauth"],
        "the reauthentication poll must submit the new device code",
    )?;
    require_token_validation(
        requests,
        7,
        "Bearer gho_reauth_access",
        "the final validation must send the reauthenticated access token to GET /user",
    )?;
    Ok(())
}

/// Requires the workflow's eight requests to follow the scripted paths.
fn require_paths(requests: &[RecordedRequest]) -> Result<(), Box<dyn Error>> {
    let paths: Vec<&str> = requests.iter().map(RecordedRequest::path).collect();
    let expected = [
        "/login/device/code",
        "/login/oauth/access_token",
        "/login/oauth/access_token",
        "/user",
        "/login/oauth/access_token",
        "/login/device/code",
        "/login/oauth/access_token",
        "/user",
    ];
    require(
        paths == expected,
        &format!("unexpected request paths: {paths:?}"),
    )
}

/// Requires no credential or device code to appear in any request target.
fn require_secret_free_targets(requests: &[RecordedRequest]) -> Result<(), Box<dyn Error>> {
    for request in requests {
        let leaked = ["gho_", "ghr_", "device-login", "device-reauth"]
            .iter()
            .any(|marker| request.target.contains(marker));
        require(
            !leaked,
            &format!(
                "a credential or device code appeared in a URL: {}",
                request.target
            ),
        )?;
    }
    Ok(())
}

/// Requires `index` to be an authenticated GET /user with `authorization`.
fn require_token_validation(
    requests: &[RecordedRequest],
    index: usize,
    authorization: &str,
    message: &str,
) -> Result<(), Box<dyn Error>> {
    let validation = request_at(requests, index)?;
    require(
        validation.method == "GET" && validation.header("authorization") == Some(authorization),
        message,
    )
}

/// Requires `condition` to hold, otherwise names `message`.
///
/// # Errors
///
/// Returns an error carrying `message` when `condition` is false.
pub fn require(condition: bool, message: &str) -> Result<(), Box<dyn Error>> {
    if condition {
        Ok(())
    } else {
        Err(std::io::Error::other(message.to_owned()).into())
    }
}

/// Verifies stored ciphertext does not contain any plaintext secret.
///
/// # Errors
///
/// Returns an error naming the first plaintext secret found in `ciphertext`.
pub fn require_ciphertext_has_no_plaintext(
    ciphertext: &[u8],
    secrets: &[&str],
) -> Result<(), Box<dyn Error>> {
    for secret in secrets {
        let needle = secret.as_bytes();
        let leaked = !needle.is_empty()
            && ciphertext
                .windows(needle.len())
                .any(|window| window == needle);
        require(
            !leaked,
            &format!("the stored ciphertext must not contain plaintext {secret:?}"),
        )?;
    }
    Ok(())
}

/// Requires the request at `index` to contain every `part` in its body.
fn require_body(
    requests: &[RecordedRequest],
    index: usize,
    parts: &[&str],
    message: &str,
) -> Result<(), Box<dyn Error>> {
    let body = request_at(requests, index)?.body_text();
    if parts.iter().all(|part| body.contains(part)) {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("{message}: {body}")).into())
    }
}
