//! Test-only fixtures shared by the token-lifecycle example and probe.
//!
//! These helpers provide a reversible example credential transform for local
//! demonstrations and process-level tests. They provide no cryptographic
//! security and are compiled only for tests or with the `test-support` feature.

use std::time::Duration;

use crate::github_token_store::CredentialEncryptor;

/// Reversible example transform; provides no cryptographic security.
#[derive(Clone, Copy, Debug)]
pub struct ExampleEncryptor;

impl CredentialEncryptor for ExampleEncryptor {
    type Error = std::io::Error;

    fn encrypt(&self, plaintext: &[u8], _timeout: Duration) -> Result<Vec<u8>, Self::Error> {
        let mut ciphertext = b"example-encrypted:".to_vec();
        ciphertext.extend(plaintext.iter().rev());
        Ok(ciphertext)
    }

    fn decrypt(&self, ciphertext: &[u8], _timeout: Duration) -> Result<Vec<u8>, Self::Error> {
        let encrypted = ciphertext
            .strip_prefix(b"example-encrypted:")
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "missing example encryption prefix",
                )
            })?;
        Ok(encrypted.iter().rev().copied().collect())
    }
}
