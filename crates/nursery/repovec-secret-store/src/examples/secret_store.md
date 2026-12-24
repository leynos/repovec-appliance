# Examples

## Store and recover a test value

The single-slot test double below uses a fixed marker for a known fixture. It
provides no protection or durability. Production adapters supply both.

```rust
use std::{cell::RefCell, convert::Infallible};

use repovec_secret_store::*;

struct Fixture;
impl SecretCodec for Fixture {
    type Error = Infallible;

    fn protect(
        &self,
        name: &SecretName,
        input: &SecretBytes,
        policy: ProtectionPolicy,
    ) -> Result<ProtectedSecret, Self::Error> {
        assert_eq!(name.as_str(), "example", "codec receives the secret name");
        assert_eq!(input.expose(), b"fixture", "codec receives plaintext");
        assert_eq!(policy, ProtectionPolicy::Host, "codec receives protection policy");
        Ok(ProtectedSecret::new(b"marker".to_vec()))
    }

    fn unprotect(
        &self,
        _: &SecretName,
        input: &ProtectedSecret,
    ) -> Result<SecretBytes, Self::Error> {
        assert_eq!(input.expose(), b"marker", "codec receives protected bytes");
        Ok(SecretBytes::new(b"fixture".to_vec()))
    }
}

#[derive(Default)]
struct Slot(RefCell<Option<ProtectedSecret>>);
impl SecretRepository for Slot {
    type Error = Infallible;

    fn replace(&self, _: &SecretName, value: &ProtectedSecret) -> Result<(), Self::Error> {
        let _previous = self.0.replace(Some(value.clone()));
        Ok(())
    }

    fn load(&self, _: &SecretName) -> Result<Option<ProtectedSecret>, Self::Error> {
        Ok(self.0.borrow().clone())
    }

    fn remove(&self, _: &SecretName) -> Result<(), Self::Error> {
        self.0.take();
        Ok(())
    }
}

let store = CodecBackedSecretStore::new(Fixture, Slot::default());
let name = SecretName::new("example");
assert_eq!(name.as_str(), "example", "name accessor returns its text");
let value = SecretBytes::new(b"fixture".to_vec());
assert_eq!(value.expose(), b"fixture", "plaintext accessor exposes bytes");
let policy = ProtectionPolicy::Host;
let marker = store.codec().protect(&name, &value, policy)?;
let recovered_directly = store.codec().unprotect(&name, &marker)?;
assert_eq!(recovered_directly, value, "codec round-trips the fixture");
let exposed_marker = marker.clone().into_exposed();
assert_eq!(exposed_marker, b"marker", "protected bytes can be consumed");
let protected = ProtectedSecret::new(exposed_marker);
assert_eq!(protected.expose(), b"marker", "protected accessor exposes bytes");
store.repository().replace(&name, &protected)?;
assert_eq!(
    store.repository().load(&name)?,
    Some(protected.clone()),
    "repository returns the stored protected value",
);
store.repository().remove(&name)?;
assert_eq!(store.repository().load(&name)?, None, "repository removes a value");
store.store(&name, &value, policy)?;
let loaded = store.load(&name)?.expect("stored fixture");
assert_eq!(loaded.expose(), b"fixture", "store recovers plaintext");
assert_eq!(loaded.into_exposed(), b"fixture", "plaintext can be consumed");
store.remove(&name)?;
assert_eq!(store.load(&name)?, None, "store reports absence after removal");
# Ok::<(), Box<dyn std::error::Error>>(())
```
