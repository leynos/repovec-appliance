//! Compile-time contracts for the application port boundaries.
//!
//! A caller may be produced only by admission. These fixtures prove that an
//! external crate cannot forge one with a struct literal, reach the
//! crate-private constructor, or call the test-only constructor when the
//! `test-support` feature is off.

use std::process::Command;

use camino::{Utf8Path, Utf8PathBuf};
use cap_std::{ambient_authority, fs_utf8::Dir};

#[test]
fn callers_cannot_be_forged_outside_admission() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/caller_struct_literal.rs");
    tests.compile_fail("tests/ui/caller_admitted_is_private.rs");
}

/// Returns the feature-disabled fixture's directory.
fn no_test_support_directory() -> Utf8PathBuf {
    Utf8Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("no-test-support")
}

/// Returns the repository root.
fn repository_root() -> Utf8PathBuf {
    Utf8Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

/// Seeds the fixture's lockfile from the workspace lock.
///
/// The fixture is its own workspace, so a fresh resolution could pick a
/// version the registry index now marks as yanked. Seeding from the workspace
/// lock keeps every dependency on the version the surrounding build already
/// fetched, which is what makes the offline check reproducible.
///
/// The copy goes through capability handles so the ambient working directory
/// is never part of the operation.
fn seed_fixture_lock() -> Result<(), String> {
    let root = Dir::open_ambient_dir(repository_root(), ambient_authority())
        .map_err(|error| format!("the repository root should open: {error}"))?;
    let fixture = Dir::open_ambient_dir(no_test_support_directory(), ambient_authority())
        .map_err(|error| format!("the fixture directory should open: {error}"))?;
    root.copy("Cargo.lock", &fixture, "Cargo.lock")
        .map(|_bytes| ())
        .map_err(|error| format!("the fixture lock should be seeded: {error}"))
}

/// Returns the repository target directory the fixture shares.
fn shared_target_directory() -> Utf8PathBuf { repository_root().join("target") }

/// Scenario: an external crate builds against `repovec-mcpd` without the
/// `test-support` feature.
///
/// Invariant: `Caller::for_test` is unavailable, so the test-only constructor
/// cannot become part of the shipped API surface. The fixture is its own
/// workspace root, so the dev-dependency that enables `test-support` for this
/// package's own tests cannot leak into the fixture's build.
///
/// The fixture shares the repository target directory and the workspace's
/// dependency versions, so the check reuses the surrounding test build's
/// compiled dependencies.
#[test]
fn for_test_is_unavailable_without_test_support() -> Result<(), String> {
    seed_fixture_lock()?;
    let output = Command::new(env!("CARGO"))
        .arg("check")
        .arg("--quiet")
        .arg("--manifest-path")
        .arg(no_test_support_directory().join("Cargo.toml"))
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
