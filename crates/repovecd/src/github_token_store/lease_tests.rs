//! Rejection reporting and the real `systemd-creds` boundary.

#![expect(
    clippy::panic_in_result_fn,
    reason = "rstest supplies fallible store fixtures; assertion failures are this suite's \
              diagnostics"
)]

use std::error::Error;

#[cfg(unix)]
use cap_std::fs_utf8::PermissionsExt;
#[cfg(unix)]
use cap_std::{ambient_authority, fs_utf8::Dir};
use repovec_core::github_oauth::lifecycle::{CredentialGeneration, CredentialStatus};
use rstest::{fixture, rstest};

use crate::{
    github_token_lifecycle::{
        CredentialSession,
        LifecycleFailure,
        LoadedCredential,
        WitnessRegistry,
        report_rejection_for_store,
    },
    github_token_store::{
        EncryptedGitHubTokenStore,
        SystemCommandRunner,
        SystemdCredsEncryptor,
        SystemdCredsError,
        TokenStoreError,
        support::{
            FixtureError,
            PrefixEncryptor,
            StoreFixture,
            open_store,
            read_root_file,
            stored,
        },
    },
};

#[fixture]
fn store_fixture() -> Result<StoreFixture, FixtureError> {
    // Arrangement is fallible, so the test body receives the error.
    open_store()
}

#[rstest]
fn a_busy_lease_leaves_a_rejection_unrecorded(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let witnesses = WitnessRegistry::new();
    let held = fixture.store.acquire_lease()?;

    let result = report_rejection_for_store(
        &fixture.store,
        &witnesses,
        CredentialGeneration::from_u128(1),
    );

    assert!(
        matches!(result, Err(LifecycleFailure::Busy)),
        "a report while another operation holds the lease must be classified busy"
    );
    drop(held);
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn the_real_systemd_creds_boundary_round_trips_or_fails_closed() {
    let directory = tempfile::tempdir().expect("a temporary directory should be created");
    let root = camino::Utf8Path::from_path(directory.path()).expect("the temporary path is UTF-8");
    let encryptor = SystemdCredsEncryptor::new(SystemCommandRunner);
    let store =
        EncryptedGitHubTokenStore::open(root, encryptor).expect("the token store should open");
    let lease = store.acquire_lease().expect("the lease should be free");

    match lease.commit_record(&stored(CredentialStatus::Ready, "gho_host_secret", 1, 100)) {
        Ok(()) => {
            drop(lease);
            let reloaded = store.acquire_lease().expect("the lease should be free");
            let loaded = reloaded
                .load()
                .expect("the real boundary should decrypt the record");
            assert!(
                matches!(loaded, LoadedCredential::Versioned { .. }),
                "the real systemd-creds round trip must return the committed record"
            );
        }
        Err(TokenStoreError::Encrypt(SystemdCredsError::CommandFailed { stderr, .. })) => {
            let diagnostic = format!("{stderr:?}");
            assert!(
                !diagnostic.contains("gho_host_secret"),
                "systemd-creds diagnostics must stay redacted: {diagnostic}"
            );
        }
        Err(other) => panic!("unexpected systemd-creds failure: {other:?}"),
    }
}

#[cfg(unix)]
#[rstest]
fn the_credential_file_is_owner_only_and_encrypted(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let lease = fixture.store.acquire_lease()?;
    lease.commit_record(&stored(CredentialStatus::Ready, "gho_secret", 1, 100))?;
    drop(lease);

    let name = EncryptedGitHubTokenStore::<PrefixEncryptor>::credential_file();
    let readable = Dir::open_ambient_dir(&fixture.root, ambient_authority())?;
    let metadata = readable.metadata(name)?;
    let mode = metadata.permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "the credential file must be owner-only");

    let contents = read_root_file(&fixture.root, name)?;
    assert!(
        contents.starts_with(b"encrypted:"),
        "the stored bytes must be ciphertext"
    );
    assert!(
        !String::from_utf8_lossy(&contents).contains("gho_secret"),
        "the stored bytes must not contain the plaintext secret"
    );
    Ok(())
}
