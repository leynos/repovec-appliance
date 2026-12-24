//! Callers must use the redaction-aware message accessor.

use repovec_unit_contract::Diagnostic;

fn bypass_redaction(finding: &Diagnostic) {
    let _ = &finding.message;
}

fn main() {}
