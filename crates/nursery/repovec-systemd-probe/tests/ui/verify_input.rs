//! The verify port must reject the other stage's input.

use repovec_systemd_probe::{QuadletSource, SystemdVerifier};

fn wrong_stage(port: &impl SystemdVerifier, inputs: &[QuadletSource<'_>]) {
    let _ = port.verify(inputs);
}

fn main() {}
