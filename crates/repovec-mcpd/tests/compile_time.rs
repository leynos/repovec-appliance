//! Compile-time contracts for the application port boundaries.
//!
//! A caller may be produced only by admission. These fixtures prove that an
//! external crate cannot forge one with a struct literal, reach the
//! crate-private constructor, or call the test-only constructor when the
//! `test-support` feature is off.

use std::process::Command;

use camino::{Utf8Path, Utf8PathBuf};
use cap_std::{ambient_authority, fs_utf8::Dir};

/// The fixture source compiled without the crate's `test-support` feature.
const FIXTURE_SOURCE: &str = concat!(
    "fn main() {\n",
    "    let _caller = repovec_mcpd::application::Caller::for_test(\"alice\");\n",
    "}\n"
);

#[test]
fn callers_cannot_be_forged_outside_admission() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/caller_struct_literal.rs");
    tests.compile_fail("tests/ui/caller_admitted_is_private.rs");
}

/// Returns the repository root.
fn repository_root() -> Utf8PathBuf {
    Utf8Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

/// Returns the repository target directory the fixture shares.
fn shared_target_directory() -> Utf8PathBuf { repository_root().join("target") }

/// Returns the fixture manifest, which depends on the crate without features.
fn manifest_text() -> String {
    let crate_directory = repository_root().join("crates").join("repovec-mcpd");
    format!(
        "[workspace]\n\n[package]\nname = \"caller-without-test-support\"\nversion = \
         \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[dependencies]\nrepovec-mcpd = {{ path \
         = \"{crate_directory}\" }}\n\n[profile.dev]\nincremental = false\ndebug = 0\n"
    )
}

/// A throwaway fixture workspace under the repository target.
///
/// It is its own workspace root, so the dev-dependency that enables
/// `test-support` for this package's tests cannot leak into its build. The
/// workspace lives under `target` and is removed on drop, so the tracked tree
/// is never written.
struct FixtureWorkspace {
    /// The workspace directory name under `target`.
    name: String,
    /// The generated manifest.
    manifest: Utf8PathBuf,
}

impl FixtureWorkspace {
    /// Creates the workspace, seeding its lockfile from the workspace lock.
    ///
    /// The seed keeps the offline resolution on the versions the surrounding
    /// build already fetched; a fresh resolution can otherwise select a
    /// version the registry index marks as yanked.
    fn create() -> Result<Self, String> {
        let target = Dir::open_ambient_dir(shared_target_directory(), ambient_authority())
            .map_err(|error| format!("the target directory should open: {error}"))?;
        let name = format!("no-test-support-fixture-{}", std::process::id());
        {
            let relative = Utf8Path::new(&name);
            if target.remove_dir_all(relative).is_err() {
                // No stale workspace from an interrupted run.
            }
            target
                .create_dir_all(relative)
                .map_err(|error| format!("the fixture workspace should be created: {error}"))?;
            let workspace = target
                .open_dir(relative)
                .map_err(|error| format!("the fixture workspace should open: {error}"))?;
            workspace.create_dir_all("src").map_err(|error| {
                format!("the fixture source directory should be created: {error}")
            })?;
            workspace
                .write("Cargo.toml", manifest_text())
                .map_err(|error| format!("the fixture manifest should be written: {error}"))?;
            workspace
                .write("src/main.rs", FIXTURE_SOURCE)
                .map_err(|error| format!("the fixture source should be written: {error}"))?;
            let root = Dir::open_ambient_dir(repository_root(), ambient_authority())
                .map_err(|error| format!("the repository root should open: {error}"))?;
            root.copy("Cargo.lock", &workspace, "Cargo.lock")
                .map_err(|error| format!("the fixture lock should be seeded: {error}"))?;
        }
        let manifest = shared_target_directory().join(&name).join("Cargo.toml");
        Ok(Self { name, manifest })
    }
}

impl Drop for FixtureWorkspace {
    fn drop(&mut self) {
        if let Ok(target) = Dir::open_ambient_dir(shared_target_directory(), ambient_authority())
            && target.remove_dir_all(Utf8Path::new(&self.name)).is_err()
        {
            // The workspace was already removed.
        }
    }
}

/// Scenario: an external crate builds against `repovec-mcpd` without the
/// `test-support` feature.
///
/// Invariant: `Caller::for_test` is unavailable, so the test-only constructor
/// cannot become part of the shipped API surface.
///
/// The fixture shares the repository target directory and the workspace's
/// dependency versions, so the check reuses the surrounding test build's
/// compiled dependencies.
#[test]
fn for_test_is_unavailable_without_test_support() -> Result<(), String> {
    let workspace = FixtureWorkspace::create()?;
    let output = Command::new(env!("CARGO"))
        .arg("check")
        .arg("--quiet")
        .arg("--manifest-path")
        .arg(&workspace.manifest)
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
