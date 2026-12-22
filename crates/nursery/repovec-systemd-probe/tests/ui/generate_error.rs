//! A probe cannot return a thread-local error across the port.

use repovec_systemd_probe::{GenerationReport, QuadletSource, QuadletGenerator};

struct LocalProbe;

impl QuadletGenerator for LocalProbe {
    type Error = std::sync::PoisonError<std::rc::Rc<()>>;

    fn generate(&self, _: &[QuadletSource<'_>]) -> Result<GenerationReport, Self::Error> {
        unimplemented!()
    }
}

fn main() {}
