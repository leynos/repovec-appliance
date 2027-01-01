//! Unit tests for the versioned credential record codec.
//!
//! They cover round trips, legacy input, malformed magic, and truncation.

use std::convert::Infallible;

use repovec_core::github_oauth::lifecycle::{
    CredentialGeneration,
    CredentialLifetime,
    CredentialMetadata,
    CredentialStatus,
    UnixSeconds,
};
use rstest::rstest;

use super::{
    LoadedRecord,
    StoredRecord,
    TokenStoreError,
    record::{decode, encode},
    support::{RecordShape, stored, stored_with_refresh},
};

/// Builds a well-formed versioned plaintext with the supplied JSON body.
fn versioned(json: &str) -> Vec<u8> { format!("repovec-github-token-v1\n{json}").into_bytes() }

/// Returns a valid wire body for mutation by individual cases.
fn valid_json() -> String {
    String::from(concat!(
        r#"{"status":"ready","generation":"#,
        r#""00000000000000000000000000000001","#,
        r#""access_token":"gho_secret","refresh_token":null,"#,
        r#""issued_at":100,"observed_at":100,"#,
        r#""access_expires_in":60,"refresh_expires_in":null}"#,
    ))
}

#[test]
fn a_committed_record_round_trips_through_the_codec() {
    let record = stored_with_refresh("gho_secret", 42);

    let plaintext = encode::<Infallible>(&record).expect("a record should encode");
    let decoded = decode::<Infallible>(plaintext).expect("the record should decode");

    let LoadedRecord::Versioned(decoded_record) = decoded else {
        panic!("an encoded record must decode as versioned");
    };
    assert_eq!(
        decoded_record.status,
        CredentialStatus::Ready,
        "the ready status must round-trip"
    );
    assert_eq!(
        decoded_record.access_token.secret(),
        "gho_secret",
        "the access secret must round-trip"
    );
    assert_eq!(
        decoded_record
            .refresh_token
            .as_ref()
            .map(repovec_core::github_oauth::lifecycle::RefreshToken::secret),
        Some("ghr_secret"),
        "the refresh secret must round-trip"
    );
    assert_eq!(
        decoded_record.metadata, record.metadata,
        "the lifecycle metadata must round-trip"
    );
}

#[rstest]
#[case(CredentialStatus::Ready)]
#[case(CredentialStatus::Refreshing)]
#[case(CredentialStatus::NeedsDeviceFlow)]
fn every_status_round_trips_for_a_refreshable_record(#[case] status: CredentialStatus) {
    let mut record = stored_with_refresh("gho_secret", 7);
    record.status = status;

    let plaintext = encode::<Infallible>(&record).expect("a record should encode");
    let decoded = decode::<Infallible>(plaintext).expect("the record should decode");

    let LoadedRecord::Versioned(decoded_record) = decoded else {
        panic!("an encoded record must decode as versioned");
    };
    assert_eq!(decoded_record.status, status, "the status must round-trip");
}

#[test]
fn a_legacy_bearer_decodes_only_through_the_legacy_branch() {
    let decoded = decode::<Infallible>(b"gho_legacy".to_vec()).expect("the bearer should decode");

    let LoadedRecord::Legacy(token) = decoded else {
        panic!("an unprefixed value must decode as legacy");
    };
    assert_eq!(
        token.secret(),
        "gho_legacy",
        "the legacy bearer must be preserved"
    );
}

#[rstest]
#[case::empty(b"".to_vec())]
#[case::multiline(b"gho\nsecret".to_vec())]
#[case::whitespace(b"gho secret".to_vec())]
#[case::control(b"gho\x01secret".to_vec())]
fn an_unusable_legacy_record_is_rejected(#[case] plaintext: Vec<u8>) {
    assert!(
        matches!(
            decode::<Infallible>(plaintext),
            Err(TokenStoreError::LegacyRecordInvalid)
        ),
        "an unusable legacy value must fail closed"
    );
}

#[test]
fn an_unsupported_version_is_reported() {
    assert!(
        matches!(
            decode::<Infallible>(b"repovec-github-token-v2\n{}".to_vec()),
            Err(TokenStoreError::UnsupportedRecordVersion(2))
        ),
        "an unknown schema version must be reported"
    );
}

#[test]
fn a_prefixed_record_without_a_header_is_malformed() {
    assert!(
        matches!(
            decode::<Infallible>(b"repovec-github-token-v1".to_vec()),
            Err(TokenStoreError::RecordMalformed)
        ),
        "a prefixed record without a version line must be malformed"
    );
}

#[test]
fn corrupt_json_never_falls_back_to_legacy() {
    assert!(
        matches!(
            decode::<Infallible>(b"repovec-github-token-v1\n{".to_vec()),
            Err(TokenStoreError::RecordDecode(_))
        ),
        "a corrupt prefixed record must not be read as a legacy bearer"
    );
}

#[test]
fn an_oversized_record_is_rejected_on_encode() {
    let mut record = stored(
        CredentialStatus::Ready,
        RecordShape::plain("gho_secret", 1, 100),
    );
    record.access_token =
        repovec_core::github_oauth::AccessToken::new("x".repeat(70 * 1024), ["repo"]);

    assert!(
        matches!(
            encode::<Infallible>(&record),
            Err(TokenStoreError::RecordTooLarge)
        ),
        "a plaintext beyond the record limit must be rejected"
    );
}

#[test]
fn an_oversized_plaintext_is_rejected_on_decode() {
    assert!(
        matches!(
            decode::<Infallible>(vec![b'x'; 70 * 1024]),
            Err(TokenStoreError::RecordTooLarge)
        ),
        "a plaintext beyond the record limit must be rejected"
    );
}

#[test]
fn a_refresh_lifetime_without_a_token_is_inconsistent() {
    let metadata = CredentialMetadata::new(
        CredentialGeneration::from_u128(1),
        UnixSeconds::new(100),
        CredentialLifetime {
            access: Some(std::time::Duration::from_secs(60)),
            refresh: Some(std::time::Duration::from_secs(600)),
        },
        false,
    );
    let record = StoredRecord {
        status: CredentialStatus::Ready,
        access_token: repovec_core::github_oauth::AccessToken::new(
            "gho_secret",
            std::iter::empty::<String>(),
        ),
        refresh_token: None,
        metadata,
    };

    let plaintext = encode::<Infallible>(&record).expect("the record should encode");

    assert!(
        matches!(
            decode::<Infallible>(plaintext),
            Err(TokenStoreError::RecordInconsistent)
        ),
        "a refresh lifetime without a refresh token must be inconsistent"
    );
}

#[test]
fn a_refreshing_record_without_a_refresh_token_is_inconsistent() {
    let record = stored(
        CredentialStatus::Refreshing,
        RecordShape::plain("gho_secret", 1, 100),
    );

    let plaintext = encode::<Infallible>(&record).expect("the record should encode");

    assert!(
        matches!(
            decode::<Infallible>(plaintext),
            Err(TokenStoreError::RecordInconsistent)
        ),
        "an unfinished refresh without a refresh token must be inconsistent"
    );
}

#[rstest]
#[case::bad_generation(
    valid_json().replace("00000000000000000000000000000001", "not-hex")
)]
#[case::unknown_status(valid_json().replace("\"ready\"", "\"paused\""))]
#[case::empty_access_token(valid_json().replace("gho_secret", ""))]
#[case::observed_before_issued(
    valid_json().replace("\"observed_at\":100", "\"observed_at\":99")
)]
#[case::unknown_field(valid_json().replace('}', ",\"extra\":1}"))]
fn malformed_or_inconsistent_fields_fail_closed(#[case] json: String) {
    let baseline =
        decode::<Infallible>(versioned(&valid_json())).expect("the unmodified fixture must decode");
    assert!(
        matches!(baseline, LoadedRecord::Versioned(_)),
        "the unmodified fixture must be a valid versioned record"
    );
    assert!(
        matches!(
            decode::<Infallible>(versioned(&json)),
            Err(TokenStoreError::RecordDecode(_) | TokenStoreError::RecordInconsistent)
        ),
        "a malformed or inconsistent record must fail closed: {json}"
    );
}
