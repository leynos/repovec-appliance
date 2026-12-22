//! Compile-fail fixture: `RefreshToken` must not expose its inner string.
//!
//! A refresh credential is a secret. The wrapper's field is private, so no
//! caller outside `repovec-core` can read, construct, or compare the raw value.

fn main() {
    let token = repovec_core::github_oauth::lifecycle::RefreshToken::new("ghr_secret");
    let _raw: String = token.0;
}
