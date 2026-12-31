//! Boundary tests for ciphertext size limits and bounded credential reads.
//!
//! They cover near-limit base64 round trips and rejection of oversized files
//! without unbounded allocation.

use std::{convert::Infallible, error::Error, io::Write};

use cap_std::{ambient_authority, fs_utf8::Dir};
use repovec_core::github_oauth::{AccessToken, lifecycle::CredentialStatus};
use rstest::{fixture, rstest};

use super::{
    CredentialEncryptor,
    LoadedRecord,
    TokenStoreError,
    record::{MAX_CIPHERTEXT_BYTES, MAX_RECORD_BYTES, encode},
    support::{
        FixtureError,
        PrefixEncryptor,
        RecordShape,
        StoreFixture,
        open_store,
        stored,
        test_deadline,
    },
};

/// A base64-shaped encryptor that expands ciphertext like `systemd-creds`.
struct Base64Encryptor;

impl CredentialEncryptor for Base64Encryptor {
    type Error = Infallible;

    fn encrypt(
        &self,
        plaintext: &[u8],
        _deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
        Ok(base64_encode(plaintext))
    }

    fn decrypt(
        &self,
        ciphertext: &[u8],
        _deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
        Ok(base64_decode(ciphertext))
    }
}

/// Decodes the test base64 ciphertext produced by [`base64_encode`].
fn base64_decode(input: &[u8]) -> Vec<u8> {
    fn value(byte: u8) -> u8 {
        match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => 0,
        }
    }
    let mut output = Vec::new();
    let (chunks, _) = input.as_chunks::<4>();
    for [first, second, third, fourth] in chunks {
        let a = value(*first);
        let b = value(*second);
        let c = value(*third);
        let d = value(*fourth);
        output.push((a << 2) | (b >> 4));
        if *third != b'=' {
            output.push((b << 4) | (c >> 2));
        }
        if *fourth != b'=' {
            output.push((c << 6) | d);
        }
    }
    output
}

/// A minimal standard-base64 encoder with padding and no line wrapping.
fn base64_encode(input: &[u8]) -> Vec<u8> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    fn symbol(alphabet: &[u8; 64], index: u8) -> u8 {
        alphabet.get(usize::from(index)).copied().unwrap_or(b'A')
    }
    fn encode_chunk(
        alphabet: &[u8; 64],
        first: u8,
        second: Option<u8>,
        third: Option<u8>,
    ) -> [u8; 4] {
        let second_value = second.unwrap_or(0);
        let third_value = third.unwrap_or(0);
        [
            symbol(alphabet, first >> 2),
            symbol(alphabet, ((first & 0x03) << 4) | (second_value >> 4)),
            second.map_or(b'=', |_| {
                symbol(alphabet, ((second_value & 0x0f) << 2) | (third_value >> 6))
            }),
            third.map_or(b'=', |_| symbol(alphabet, third_value & 0x3f)),
        ]
    }
    let mut output = Vec::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let first = chunk.first().copied().unwrap_or(0);
        let second = chunk.get(1).copied();
        let third = chunk.get(2).copied();
        output.extend_from_slice(&encode_chunk(ALPHABET, first, second, third));
    }
    output
}

#[fixture]
fn store_fixture() -> Result<StoreFixture, FixtureError> {
    // Arrangement is fallible, so the test body receives the error.
    open_store()
}

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn a_near_limit_record_round_trips_through_base64_ciphertext(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let mut record = stored(CredentialStatus::Ready, RecordShape::plain("x", 1, 100));
    record.access_token = AccessToken::new("a".repeat(50 * 1024), ["repo"]);
    let plaintext = encode::<Infallible>(&record)?;
    assert!(
        plaintext.len() <= MAX_RECORD_BYTES,
        "the near-limit plaintext must stay within the record limit"
    );
    let store = super::EncryptedGitHubTokenStore::open(&fixture.root, Base64Encryptor)?;
    let lease = store.acquire_lease()?;
    lease.commit_record_by(&record, test_deadline())?;
    let ciphertext = super::support::read_root_file(
        &fixture.root,
        super::EncryptedGitHubTokenStore::<PrefixEncryptor>::credential_file(),
    )?;
    assert!(
        ciphertext.len() <= MAX_CIPHERTEXT_BYTES,
        "the base64 ciphertext must fit the supported limit, got {}",
        ciphertext.len()
    );
    let loaded = lease.load_record_by(test_deadline())?;
    let matches = matches!(
        loaded,
        LoadedRecord::Versioned(ref loaded_record)
            if loaded_record.access_token.secret() == record.access_token.secret()
    );
    assert!(
        matches,
        "a base64 ciphertext within the supported limit must round-trip"
    );
    Ok(())
}

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn a_ciphertext_above_the_limit_is_rejected_at_the_store_boundary(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let root = Dir::open_ambient_dir(&fixture.root, ambient_authority())?;
    let mut file =
        root.create(super::EncryptedGitHubTokenStore::<PrefixEncryptor>::credential_file())?;
    let oversized = MAX_CIPHERTEXT_BYTES + 1;
    file.write_all(&vec![b'x'; oversized])?;
    drop(file);
    let lease = fixture.store.acquire_lease()?;
    let result = lease.load_record_by(test_deadline()).map(|_loaded| ());
    assert!(
        matches!(result, Err(TokenStoreError::RecordTooLarge)),
        "a ciphertext one byte past the limit must be rejected without reading it all, got \
         {result:?}"
    );
    Ok(())
}

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn a_write_whose_ciphertext_exceeds_the_limit_is_rejected(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let record = stored(
        CredentialStatus::Ready,
        RecordShape::plain("gho_secret", 1, 100),
    );
    let oversized = MAX_CIPHERTEXT_BYTES + 1;
    let store =
        super::EncryptedGitHubTokenStore::open(&fixture.root, OversizedEncryptor { oversized })?;
    let lease = store.acquire_lease()?;
    let outcome = lease.commit_record_by(&record, test_deadline());
    assert!(
        matches!(outcome, Err(TokenStoreError::RecordTooLarge)),
        "a ciphertext above the limit must be rejected before writing"
    );
    Ok(())
}

/// Encryptor that always emits an oversized ciphertext.
struct OversizedEncryptor {
    /// Length of the emitted ciphertext.
    oversized: usize,
}

impl CredentialEncryptor for OversizedEncryptor {
    type Error = Infallible;

    fn encrypt(
        &self,
        _plaintext: &[u8],
        _deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
        Ok(vec![b'x'; self.oversized])
    }

    fn decrypt(
        &self,
        _ciphertext: &[u8],
        _deadline: std::time::Instant,
    ) -> Result<Vec<u8>, Self::Error> {
        Ok(Vec::new())
    }
}

#[test]
fn the_ciphertext_limit_covers_a_full_base64_record() {
    let max_plaintext = MAX_RECORD_BYTES;
    let max_base64 = max_plaintext.div_ceil(3) * 4;
    assert!(
        MAX_CIPHERTEXT_BYTES >= max_base64,
        "the ciphertext limit {MAX_CIPHERTEXT_BYTES} must cover the base64 expansion {max_base64}"
    );
}

#[test]
fn the_ciphertext_limit_includes_the_header_allowance() {
    assert_eq!(
        MAX_CIPHERTEXT_BYTES,
        (MAX_RECORD_BYTES.div_ceil(3) * 4) + (8 * 1024),
        "the ciphertext limit must include the base64 expansion and header allowance"
    );
}
