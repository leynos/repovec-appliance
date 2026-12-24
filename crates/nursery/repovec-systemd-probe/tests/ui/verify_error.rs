//! A probe cannot return a thread-local error across the port.

mod support;

use repovec_systemd_probe::{VerificationReport, NativeUnitSource, SystemdVerifier};

struct LocalProbe;

impl SystemdVerifier for LocalProbe {
    type Error = support::LocalError;

    fn verify(&self, _: &[NativeUnitSource<'_>]) -> Result<VerificationReport, Self::Error> {
        unimplemented!()
    }
}

fn main() {}
