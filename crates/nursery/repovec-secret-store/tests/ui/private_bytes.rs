//! Direct field access must fail for both representations.

use repovec_secret_store::{ProtectedSecret, SecretBytes};

fn main() {
    let _ = SecretBytes::new(Vec::new()).0;
    let _ = ProtectedSecret::new(Vec::new()).0;
}
