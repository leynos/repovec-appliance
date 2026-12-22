//! The generate port must reject the other stage's input.

use repovec_systemd_probe::{NativeUnitSource, QuadletGenerator};

fn wrong_stage(port: &impl QuadletGenerator, inputs: &[NativeUnitSource<'_>]) {
    let _ = port.generate(inputs);
}

fn main() {}
