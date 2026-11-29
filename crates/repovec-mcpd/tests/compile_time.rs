//! Compile-time contracts for the application port boundaries.
//!
//! A caller may be produced only by admission. These fixtures prove that an
//! external crate cannot forge one with a struct literal, reach the
//! crate-private constructor, or call the test-only constructor when the
//! `test-support` feature is off.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

#[test]
fn callers_cannot_be_forged_outside_admission() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/caller_struct_literal.rs");
    tests.compile_fail("tests/ui/caller_admitted_is_private.rs");
}

/// Returns the feature-disabled fixture's manifest.
fn no_test_support_manifest() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("no-test-support")
        .join("Cargo.toml")
}

/// Returns the repository target directory the fixture shares.
fn shared_target_directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
}

/// Scenario: an external crate builds against `repovec-mcpd` without the
/// `test-support` feature.
///
/// Invariant: `Caller::for_test` is unavailable, so the test-only constructor
/// cannot become part of the shipped API surface. The fixture is its own
/// workspace root, so the dev-dependency that enables `test-support` for this
/// package's own tests cannot leak into the fixture's build.
///
/// The fixture shares the repository target directory, so the dependencies it
/// resolves are the ones the surrounding test build already compiled.
#[test]
fn for_test_is_unavailable_without_test_support() -> Result<(), String> {
    let output = Command::new(env!("CARGO"))
        .arg("check")
        .arg("--quiet")
        .arg("--manifest-path")
        .arg(no_test_support_manifest())
        .env("CARGO_TARGET_DIR", shared_target_directory())
        .env("CARGO_TERM_COLOR", "never")
        .env("CARGO_NET_OFFLINE", "true")
        .output()
        .map_err(|error| format!("cargo check should run: {error}"))?;

    if output.status.success() {
        return Err(
            "cargo check accepted `Caller::for_test` without the `test-support` feature".to_owned(),
        );
    }
    let stderr = String::from_utf8(output.stderr)
        .map_err(|error| format!("the compiler output should be UTF-8: {error}"))?;
    if !stderr.contains("no associated function or constant named `for_test`") {
        return Err(format!(
            "the fixture failed for a reason other than the missing constructor:\n{stderr}"
        ));
    }
    Ok(())
}
