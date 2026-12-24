//! A probe cannot return a thread-local error across the port.

mod support;

use repovec_systemd_probe::{GenerationReport, QuadletSource, QuadletGenerator};

struct LocalProbe;

impl QuadletGenerator for LocalProbe {
    type Error = support::LocalError;

    fn generate(&self, _: &[QuadletSource<'_>]) -> Result<GenerationReport, Self::Error> {
        unimplemented!()
    }
}

fn main() {}
