//! Contract tests for the pinned Verus proof gate.
//!
//! The proof gate is configuration rather than code: a Makefile target, three
//! pin files, and the proof entry point. These tests read those checked-in
//! files and fail when the gate loses its pin, gains download or unpack logic,
//! or gains a path that skips verification. They do not run the verifier; the
//! proof command remains a separately reported gate.

use std::path::{Path, PathBuf};

/// The repository Makefile, read from the checked-in copy.
const MAKEFILE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Makefile"));

/// Pinned Verus release version.
const VERUS_VERSION: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tools/verus/VERSION"
));

/// Pinned Verus release checksums.
const VERUS_SUMS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tools/verus/SHA256SUMS"
));

/// Pinned `rust-prover-tools` commit.
const PROVER_TOOLS_REF: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tools/rust-prover-tools/REF"
));

/// Returns the repository root of this checkout.
fn repository_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let Ok(resolved) = root.canonicalize() else {
        panic!("the repository root should resolve: {}", root.display());
    };
    resolved
}

#[test]
fn the_verus_version_pin_is_present_and_well_formed() {
    let version = VERUS_VERSION.trim();

    assert!(
        version.starts_with("0."),
        "the Verus pin should name a release version, got {version:?}"
    );
    assert!(
        !version.chars().any(char::is_whitespace),
        "the Verus version must be one token, got {version:?}"
    );
}

#[test]
fn the_checksum_file_names_the_pinned_linux_archive() {
    let version = VERUS_VERSION.trim();
    let archive = format!("verus-{version}-x86-linux.zip");
    let Some(row) = VERUS_SUMS
        .lines()
        .find(|line| !line.trim_start().starts_with('#') && line.contains(&archive))
    else {
        panic!("SHA256SUMS should name {archive}");
    };

    let Some(digest) = row.split_whitespace().next() else {
        panic!("the {archive} row should start with a digest");
    };
    assert_eq!(
        digest.len(),
        64,
        "the {archive} digest should be 64 hex characters, got {digest:?}"
    );
    assert!(
        digest.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "the {archive} digest should be hexadecimal, got {digest:?}"
    );
}

#[test]
fn the_prover_tools_pin_is_a_full_commit() {
    let line = PROVER_TOOLS_REF.trim();
    let reference = line.strip_prefix("ref:").map_or_else(
        || panic!("the prover-tools pin should read `ref: <commit>`, got {line:?}"),
        str::trim,
    );

    assert_eq!(
        reference.len(),
        40,
        "the prover-tools pin should be a full 40-character commit, got {reference:?}"
    );
    assert!(
        reference.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "the prover-tools pin should be hexadecimal, got {reference:?}"
    );
}

#[test]
fn the_makefile_delegates_the_proof_run_to_the_pinned_runner() {
    let expected = "$(PROVER_TOOLS) verus run --repo-root . --proof-file \"$(VERUS_PROOF_FILE)\"";
    assert!(
        MAKEFILE.contains(expected),
        "the verus target should delegate through the pinned runner: {expected}"
    );
    assert!(
        MAKEFILE.contains("$(PROVER_TOOLS_SOURCE)"),
        "the runner source should be derived from the pinned REF file"
    );
    let proof = repository_root().join("verus/github_token_lifecycle.rs");
    assert!(
        proof.is_file(),
        "the proof entry point should exist at {}",
        proof.display()
    );
}

#[test]
fn the_makefile_contains_no_download_unpack_or_skip_logic() {
    for forbidden in [
        "curl",
        "unzip",
        "sha256sum",
        "rustup toolchain install",
        "FORMAL-SKIP",
    ] {
        assert!(
            !MAKEFILE.contains(forbidden),
            "the proof gate must not contain {forbidden:?}; it delegates to the pinned runner"
        );
    }
}
