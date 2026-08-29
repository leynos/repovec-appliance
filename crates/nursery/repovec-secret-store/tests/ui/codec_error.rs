//! A codec must expose a typed error.

use repovec_secret_store::{
    ProtectedSecret, ProtectionPolicy, SecretBytes, SecretCodec, SecretName,
};

struct InvalidCodec;
impl SecretCodec for InvalidCodec {
    type Error = ();

    fn protect(
        &self,
        _: &SecretName,
        _: &SecretBytes,
        _: ProtectionPolicy,
    ) -> Result<ProtectedSecret, Self::Error> {
        unimplemented!()
    }

    fn unprotect(
        &self,
        _: &SecretName,
        _: &ProtectedSecret,
    ) -> Result<SecretBytes, Self::Error> {
        unimplemented!()
    }
}

fn main() {}
