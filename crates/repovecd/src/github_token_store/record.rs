//! Versioned plaintext codec for the encrypted credential record.
//!
//! The encrypted file holds a magic-prefixed, versioned JSON document. The
//! prefix makes the format unambiguous: a prefixed record that fails to decode
//! is corrupt and is never retried as a legacy bare bearer, while an unprefixed
//! record is accepted only through the explicit legacy branch. Legacy records
//! carry no lifetime, refresh capability, or generation, so the lifecycle
//! operation must validate and migrate them before releasing a token.

use repovec_core::github_oauth::{
    AccessToken,
    lifecycle::{
        CredentialGeneration,
        CredentialLifetime,
        CredentialMetadata,
        CredentialStatus,
        RefreshToken,
        UnixSeconds,
    },
};
use serde::{Deserialize, Serialize};

use super::TokenStoreError;

/// Prefix shared by every versioned record.
const RECORD_PREFIX: &[u8] = b"repovec-github-token-v";

/// Schema version this binary writes and understands.
const RECORD_VERSION: u32 = 1;

/// Largest plaintext record accepted, in bytes.
pub(crate) const MAX_RECORD_BYTES: usize = 64 * 1024;

/// Allowance for an encryption header and base64 line wrapping beyond the
/// base64 expansion of the largest plaintext record.
pub(crate) const CIPHERTEXT_HEADER_ALLOWANCE: usize = 8 * 1024;

/// Base64 expansion of the largest plaintext record, rounded up to four bytes.
pub(crate) const BASE64_RECORD_BYTES: usize = MAX_RECORD_BYTES.div_ceil(3) * 4;

/// Largest ciphertext accepted from storage, including a standard base64
/// `systemd-creds` output and its header allowance.
pub(crate) const MAX_CIPHERTEXT_BYTES: usize = BASE64_RECORD_BYTES + CIPHERTEXT_HEADER_ALLOWANCE;

/// A credential record loaded from the encrypted store.
pub(crate) enum LoadedRecord {
    /// No credential file exists.
    Missing,
    /// A bare bearer written by a pre-2.1.2 binary.
    Legacy(AccessToken),
    /// A versioned record with lifecycle metadata.
    Versioned(StoredRecord),
}

/// A versioned credential record and its durable status.
#[derive(Clone, Debug)]
pub(crate) struct StoredRecord {
    /// Durable lifecycle status.
    pub(super) status: CredentialStatus,
    /// Secret access token.
    pub(super) access_token: AccessToken,
    /// Secret refresh token, when GitHub issued one.
    pub(super) refresh_token: Option<RefreshToken>,
    /// Metadata persisted beside the secrets.
    pub(super) metadata: CredentialMetadata,
}

/// Wire form of a versioned record.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RecordWire {
    /// Durable status slug.
    status: String,
    /// Generation, as 32 lowercase hexadecimal characters.
    generation: String,
    /// Secret access token.
    access_token: String,
    /// Secret refresh token, when present.
    refresh_token: Option<String>,
    /// Wall-clock time issuance was requested.
    issued_at: i64,
    /// Last wall-clock observation recorded with a commit.
    observed_at: i64,
    /// Advertised access lifetime, in seconds.
    access_expires_in: Option<u64>,
    /// Advertised refresh lifetime, in seconds.
    refresh_expires_in: Option<u64>,
}

/// Decodes encrypted-record plaintext into a loaded record.
///
/// # Errors
///
/// Returns a typed error when a prefixed record is truncated, has an
/// unsupported version, carries malformed or inconsistent fields, or when an
/// unprefixed value is not a usable legacy bearer.
pub(super) fn decode<E>(plaintext: Vec<u8>) -> Result<LoadedRecord, TokenStoreError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
{
    if plaintext.len() > MAX_RECORD_BYTES {
        return Err(TokenStoreError::RecordTooLarge);
    }
    if plaintext.starts_with(RECORD_PREFIX) {
        return decode_versioned(&plaintext).map(LoadedRecord::Versioned);
    }
    decode_legacy(plaintext).map(LoadedRecord::Legacy)
}

/// Encodes a record into its magic-prefixed JSON plaintext.
///
/// # Errors
///
/// Returns a typed error when the record cannot be serialized or would exceed
/// the plaintext limit.
pub(super) fn encode<E>(record: &StoredRecord) -> Result<Vec<u8>, TokenStoreError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
{
    let wire = RecordWire::from_record(record);
    let json = serde_json::to_vec(&wire).map_err(TokenStoreError::Encode)?;
    let mut plaintext = Vec::with_capacity(RECORD_PREFIX.len() + 4 + json.len());
    plaintext.extend_from_slice(RECORD_PREFIX);
    plaintext.extend_from_slice(RECORD_VERSION.to_string().as_bytes());
    plaintext.push(b'\n');
    plaintext.extend_from_slice(&json);
    if plaintext.len() > MAX_RECORD_BYTES {
        return Err(TokenStoreError::RecordTooLarge);
    }
    Ok(plaintext)
}

/// Decodes the body after the shared prefix.
fn decode_versioned<E>(plaintext: &[u8]) -> Result<StoredRecord, TokenStoreError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
{
    let rest = plaintext
        .strip_prefix(RECORD_PREFIX)
        .ok_or(TokenStoreError::RecordMalformed)?;
    let (version, body) = split_version(rest)?;
    if version != RECORD_VERSION {
        return Err(TokenStoreError::UnsupportedRecordVersion(version));
    }
    let wire = serde_json::from_slice::<RecordWire>(body).map_err(TokenStoreError::RecordDecode)?;
    wire.into_record()
}

/// Splits the version digits from the JSON body at the newline.
fn split_version<E>(rest: &[u8]) -> Result<(u32, &[u8]), TokenStoreError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
{
    let newline = rest
        .iter()
        .position(|byte| *byte == b'\n')
        .ok_or(TokenStoreError::RecordMalformed)?;
    let digits = rest
        .get(..newline)
        .ok_or(TokenStoreError::RecordMalformed)?;
    let version = std::str::from_utf8(digits)
        .ok()
        .and_then(|text| text.parse::<u32>().ok())
        .ok_or(TokenStoreError::RecordMalformed)?;
    let body = rest
        .get(newline.saturating_add(1)..)
        .ok_or(TokenStoreError::RecordMalformed)?;
    Ok((version, body))
}

/// Accepts a pre-2.1.2 bare bearer, or rejects the value as corrupt.
fn decode_legacy<E>(plaintext: Vec<u8>) -> Result<AccessToken, TokenStoreError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
{
    if plaintext.is_empty() {
        return Err(TokenStoreError::LegacyRecordInvalid);
    }
    let text = String::from_utf8(plaintext).map_err(|_| TokenStoreError::LegacyRecordInvalid)?;
    if text
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(TokenStoreError::LegacyRecordInvalid);
    }
    Ok(AccessToken::new(text, std::iter::empty::<String>()))
}

impl RecordWire {
    /// Builds the wire form from a record.
    fn from_record(record: &StoredRecord) -> Self {
        let lifetime = record.metadata.lifetime;
        Self {
            status: status_slug(record.status).to_owned(),
            generation: format!("{:032x}", record.metadata.generation.to_u128()),
            access_token: record.access_token.secret().to_owned(),
            refresh_token: record
                .refresh_token
                .as_ref()
                .map(|token| token.secret().to_owned()),
            issued_at: record.metadata.issued_at.get(),
            observed_at: record.metadata.observed_at.get(),
            access_expires_in: lifetime.access.map(|duration| duration.as_secs()),
            refresh_expires_in: lifetime.refresh.map(|duration| duration.as_secs()),
        }
    }

    /// Validates the wire form and converts it into a record.
    fn into_record<E>(self) -> Result<StoredRecord, TokenStoreError<E>>
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        let status = parse_status(&self.status)?;
        let generation = parse_generation(&self.generation)?;
        let refresh_token = self.refresh_token.map(RefreshToken::new);
        if self.refresh_expires_in.is_some() && refresh_token.is_none() {
            return Err(TokenStoreError::RecordInconsistent);
        }
        if status == CredentialStatus::Refreshing && refresh_token.is_none() {
            return Err(TokenStoreError::RecordInconsistent);
        }
        if self.access_token.is_empty() || self.observed_at < self.issued_at {
            return Err(TokenStoreError::RecordInconsistent);
        }
        let lifetime = CredentialLifetime {
            access: self.access_expires_in.map(std::time::Duration::from_secs),
            refresh: self.refresh_expires_in.map(std::time::Duration::from_secs),
        };
        let metadata = CredentialMetadata::new(
            generation,
            UnixSeconds::new(self.issued_at),
            lifetime,
            refresh_token.is_some(),
        )
        .with_observed_at(UnixSeconds::new(self.observed_at));
        Ok(StoredRecord {
            status,
            access_token: AccessToken::new(self.access_token, std::iter::empty::<String>()),
            refresh_token,
            metadata,
        })
    }
}

/// Returns the stable slug persisted for a status.
const fn status_slug(status: CredentialStatus) -> &'static str {
    match status {
        CredentialStatus::Ready => "ready",
        CredentialStatus::Refreshing => "refreshing",
        CredentialStatus::NeedsDeviceFlow => "needs_device_flow",
    }
}

/// Parses a persisted status slug.
fn parse_status<E>(slug: &str) -> Result<CredentialStatus, TokenStoreError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
{
    match slug {
        "ready" => Ok(CredentialStatus::Ready),
        "refreshing" => Ok(CredentialStatus::Refreshing),
        "needs_device_flow" => Ok(CredentialStatus::NeedsDeviceFlow),
        _ => Err(TokenStoreError::RecordInconsistent),
    }
}

/// Parses a 32-character hexadecimal generation.
fn parse_generation<E>(text: &str) -> Result<CredentialGeneration, TokenStoreError<E>>
where
    E: std::error::Error + Send + Sync + 'static,
{
    if text.len() != 32 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(TokenStoreError::RecordInconsistent);
    }
    u128::from_str_radix(text, 16)
        .map(CredentialGeneration::from_u128)
        .map_err(|_| TokenStoreError::RecordInconsistent)
}
