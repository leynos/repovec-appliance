//! Backend-neutral interfaces for protecting and durably storing secrets.
//!
//! This crate is in the repovec nursery. It separates secret protection from
//! persistence and makes exposure of secret bytes explicit.
//!
//! # Store and recover a test value
//!
//! This single-slot test double uses a fixed marker for a known fixture. It
//! provides no protection or durability. Production adapters supply both.
//!
//! ```
//! use std::{cell::RefCell, convert::Infallible};
//!
//! use repovec_secret_store::*;
//!
//! struct Fixture;
//! impl SecretCodec for Fixture {
//!     type Error = Infallible;
//!
//!     fn protect(
//!         &self,
//!         name: &SecretName,
//!         input: &SecretBytes,
//!         policy: ProtectionPolicy,
//!     ) -> Result<ProtectedSecret, Self::Error> {
//!         assert_eq!(name.as_str(), "example");
//!         assert_eq!(input.expose(), b"fixture");
//!         assert_eq!(policy, ProtectionPolicy::Host);
//!         Ok(ProtectedSecret::new(b"marker".to_vec()))
//!     }
//!
//!     fn unprotect(
//!         &self,
//!         _: &SecretName,
//!         input: &ProtectedSecret,
//!     ) -> Result<SecretBytes, Self::Error> {
//!         assert_eq!(input.expose(), b"marker");
//!         Ok(SecretBytes::new(b"fixture".to_vec()))
//!     }
//! }
//!
//! #[derive(Default)]
//! struct Slot(RefCell<Option<ProtectedSecret>>);
//! impl SecretRepository for Slot {
//!     type Error = Infallible;
//!
//!     fn replace(&self, _: &SecretName, value: &ProtectedSecret) -> Result<(), Self::Error> {
//!         self.0.replace(Some(value.clone()));
//!         Ok(())
//!     }
//!
//!     fn load(&self, _: &SecretName) -> Result<Option<ProtectedSecret>, Self::Error> {
//!         Ok(self.0.borrow().clone())
//!     }
//!
//!     fn remove(&self, _: &SecretName) -> Result<(), Self::Error> {
//!         self.0.take();
//!         Ok(())
//!     }
//! }
//!
//! let store = CodecBackedSecretStore::new(Fixture, Slot::default());
//! let name = SecretName::new("example");
//! let value = SecretBytes::new(b"fixture".to_vec());
//! let policy = ProtectionPolicy::Host;
//! let marker = store.codec().protect(&name, &value, policy)?;
//! assert_eq!(store.codec().unprotect(&name, &marker)?, value);
//! store.store(&name, &value, policy)?;
//! assert_eq!(store.repository().load(&name)?, Some(marker.clone()));
//! assert_eq!(marker.into_exposed(), b"marker");
//! let recovered = store.load(&name)?.expect("stored fixture");
//! assert_eq!(recovered.into_exposed(), b"fixture");
//! store.remove(&name)?;
//! assert_eq!(store.load(&name)?, None);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::{error::Error, fmt};

/// A logical name used to address one secret.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SecretName(String);

impl SecretName {
    /// Creates a secret name.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self { Self(value.into()) }

    /// Returns the name text.
    #[must_use]
    pub fn as_str(&self) -> &str { &self.0 }
}

/// Plaintext secret bytes with a redacted default debug representation.
#[derive(Eq, PartialEq)]
pub struct SecretBytes(Vec<u8>);

impl SecretBytes {
    /// Creates a plaintext secret value.
    #[must_use]
    pub fn new(value: impl Into<Vec<u8>>) -> Self { Self(value.into()) }

    /// Explicitly exposes the plaintext bytes.
    #[must_use]
    pub fn expose(&self) -> &[u8] { &self.0 }

    /// Consumes the wrapper and exposes the plaintext bytes.
    #[must_use]
    pub fn into_exposed(self) -> Vec<u8> { self.0 }
}

impl fmt::Debug for SecretBytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("SecretBytes")
            .field(&"REDACTED")
            .finish()
    }
}

/// Protected secret bytes with a redacted default debug representation.
#[derive(Clone, Eq, PartialEq)]
pub struct ProtectedSecret(Vec<u8>);

impl ProtectedSecret {
    /// Creates a protected secret value.
    #[must_use]
    pub fn new(value: impl Into<Vec<u8>>) -> Self { Self(value.into()) }

    /// Explicitly exposes the protected representation to an adapter.
    #[must_use]
    pub fn expose(&self) -> &[u8] { &self.0 }

    /// Consumes the wrapper and exposes the protected representation.
    #[must_use]
    pub fn into_exposed(self) -> Vec<u8> { self.0 }
}

impl fmt::Debug for ProtectedSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("ProtectedSecret")
            .field(&"REDACTED")
            .finish()
    }
}

/// Requested binding policy for a protected secret.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProtectionPolicy {
    /// Bind protection to host-held key material.
    Host,
    /// Bind protection to a Trusted Platform Module 2.0 device.
    Tpm2,
    /// Require both host-held key material and a Trusted Platform Module.
    HostAndTpm2,
    /// Use the protection backend's documented default policy.
    BackendDefault,
}

/// Protects and recovers secret bytes independently of persistence.
///
/// Adapter errors must implement [`Error`]. They are intentionally converted
/// to category-only [`SecretStoreError`] values by the composed store.
pub trait SecretCodec {
    /// Error returned by the protection adapter.
    type Error: Error + Send + Sync + 'static;

    /// Protects plaintext for durable storage.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when protection fails.
    fn protect(
        &self,
        name: &SecretName,
        plaintext: &SecretBytes,
        policy: ProtectionPolicy,
    ) -> Result<ProtectedSecret, Self::Error>;

    /// Recovers plaintext from a protected representation.
    ///
    /// # Errors
    ///
    /// Returns the adapter error when authentication or recovery fails.
    fn unprotect(
        &self,
        name: &SecretName,
        protected: &ProtectedSecret,
    ) -> Result<SecretBytes, Self::Error>;
}

/// Persists protected secret representations.
///
/// Filesystem implementations of [`replace`](Self::replace) must document
/// whether they provide restrictive creation permissions, same-directory
/// temporary creation, complete writes, file synchronization, atomic rename,
/// and parent-directory synchronization. Implementations must not claim durable
/// replacement when any required guarantee is absent.
pub trait SecretRepository {
    /// Error returned by the persistence adapter.
    type Error: Error + Send + Sync + 'static;

    /// Loads a protected secret when one exists.
    ///
    /// # Errors
    ///
    /// Returns the repository error when the value cannot be read.
    fn load(&self, name: &SecretName) -> Result<Option<ProtectedSecret>, Self::Error>;

    /// Durably replaces a protected secret.
    ///
    /// # Errors
    ///
    /// Returns the repository error when the replacement cannot be committed.
    fn replace(&self, name: &SecretName, protected: &ProtectedSecret) -> Result<(), Self::Error>;

    /// Removes a protected secret when present.
    ///
    /// # Errors
    ///
    /// Returns the repository error when removal cannot be committed.
    fn remove(&self, name: &SecretName) -> Result<(), Self::Error>;
}

/// High-level protected secret storage operations.
pub trait SecretStore {
    /// Error returned by the composed store.
    type Error: Error + Send + Sync + 'static;

    /// Protects and durably stores plaintext bytes.
    ///
    /// # Errors
    ///
    /// Returns a codec or repository error.
    fn store(
        &self,
        name: &SecretName,
        plaintext: &SecretBytes,
        policy: ProtectionPolicy,
    ) -> Result<(), Self::Error>;

    /// Loads and recovers plaintext bytes when a value exists.
    ///
    /// # Errors
    ///
    /// Returns a repository or codec error.
    fn load(&self, name: &SecretName) -> Result<Option<SecretBytes>, Self::Error>;

    /// Removes a protected value when present.
    ///
    /// # Errors
    ///
    /// Returns a repository error.
    fn remove(&self, name: &SecretName) -> Result<(), Self::Error>;
}

/// Composes an independent protection codec and repository.
///
/// Adapter errors are reduced to [`SecretStoreError::Codec`] or
/// [`SecretStoreError::Repository`] categories. Their details are not carried
/// into the public error because adapter messages can contain secret material.
///
/// Secret byte wrappers keep their representation private:
///
/// ```compile_fail
/// use repovec_secret_store::SecretBytes;
///
/// let _plaintext = SecretBytes(vec![1, 2, 3]);
/// ```
#[derive(Clone)]
pub struct CodecBackedSecretStore<C, R> {
    codec: C,
    repository: R,
}

impl<C, R> fmt::Debug for CodecBackedSecretStore<C, R> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CodecBackedSecretStore")
            .field("codec", &"REDACTED")
            .field("repository", &"REDACTED")
            .finish()
    }
}

impl<C, R> CodecBackedSecretStore<C, R> {
    /// Creates a composed secret store.
    #[must_use]
    pub const fn new(codec: C, repository: R) -> Self { Self { codec, repository } }

    /// Returns the protection codec.
    #[must_use]
    pub const fn codec(&self) -> &C { &self.codec }

    /// Returns the protected-secret repository.
    #[must_use]
    pub const fn repository(&self) -> &R { &self.repository }
}

/// Redacted error categories returned by a codec-backed secret store.
///
/// Adapter errors are deliberately discarded after classification. This keeps
/// secret-bearing details out of formatting, logs, telemetry, and error chains.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SecretStoreError {
    /// The protection codec failed.
    Codec,
    /// The protected-secret repository failed.
    Repository,
}

impl fmt::Display for SecretStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Codec => formatter.write_str("secret codec failed"),
            Self::Repository => formatter.write_str("secret repository failed"),
        }
    }
}

impl Error for SecretStoreError {}

impl<C, R> SecretStore for CodecBackedSecretStore<C, R>
where
    C: SecretCodec,
    R: SecretRepository,
{
    type Error = SecretStoreError;

    fn store(
        &self,
        name: &SecretName,
        plaintext: &SecretBytes,
        policy: ProtectionPolicy,
    ) -> Result<(), Self::Error> {
        let protected = self
            .codec
            .protect(name, plaintext, policy)
            .map_err(|_| SecretStoreError::Codec)?;
        self.repository
            .replace(name, &protected)
            .map_err(|_| SecretStoreError::Repository)
    }

    fn load(&self, name: &SecretName) -> Result<Option<SecretBytes>, Self::Error> {
        let protected = self
            .repository
            .load(name)
            .map_err(|_| SecretStoreError::Repository)?;
        protected
            .map(|value| {
                self.codec
                    .unprotect(name, &value)
                    .map_err(|_| SecretStoreError::Codec)
            })
            .transpose()
    }

    fn remove(&self, name: &SecretName) -> Result<(), Self::Error> {
        self.repository
            .remove(name)
            .map_err(|_| SecretStoreError::Repository)
    }
}

#[cfg(test)]
mod tests;
