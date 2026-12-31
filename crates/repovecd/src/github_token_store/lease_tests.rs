//! Rejection reporting for the lifecycle store adapter.
//!
//! They cover reported-generation retirement and busy or poisoned witnesses.

use std::{
    error::Error,
    time::{Duration, Instant},
};

#[cfg(unix)]
use cap_std::fs_utf8::PermissionsExt;
#[cfg(unix)]
use cap_std::{ambient_authority, fs_utf8::Dir};
use repovec_core::github_oauth::lifecycle::{CredentialGeneration, CredentialStatus};
use rstest::{fixture, rstest};

use crate::{
    github_token_lifecycle::{
        ConfigurationError,
        CredentialSession,
        LifecycleFailure,
        LoadedCredential,
        WitnessRegistry,
        report_rejection_for_store,
    },
    github_token_store::{
        EncryptedGitHubTokenStore,
        LeaseError,
        LeaseSession,
        TokenStoreError,
        support::{
            FixtureError,
            PrefixEncryptor,
            RecordShape,
            StoreFixture,
            open_store,
            read_root_file,
            stored,
            test_deadline,
            write_root_file,
        },
    },
};

#[fixture]
fn store_fixture() -> Result<StoreFixture, FixtureError> {
    // Arrangement is fallible, so the test body receives the error.
    open_store()
}

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn a_busy_lease_leaves_a_rejection_unrecorded(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let witnesses = WitnessRegistry::new();
    witnesses.mark(CredentialGeneration::from_u128(1), Instant::now())?;
    let held = fixture.store.acquire_lease()?;

    let result = report_rejection_for_store(
        &fixture.store,
        &witnesses,
        CredentialGeneration::from_u128(1),
        &monotony::StdMonotonicClock,
    );

    assert!(
        matches!(result, Err(LifecycleFailure::Busy)),
        "a report while another operation holds the lease must be classified busy"
    );
    assert!(
        witnesses
            .witnessed_at(CredentialGeneration::from_u128(1))
            .expect("the witness registry should remain readable")
            .is_none(),
        "a busy report must still clear the in-process witness"
    );
    drop(held);
    Ok(())
}

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions are the failure report for a test that propagates fixture setup errors"
)]
fn a_poisoned_witness_registry_fails_closed_without_retiring(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let generation = CredentialGeneration::from_u128(1);
    let seeding = fixture.store.acquire_lease()?;
    seeding.commit_record_by(
        &stored(
            CredentialStatus::Ready,
            RecordShape::plain("gho_secret", 1, 100),
        ),
        test_deadline(),
    )?;
    drop(seeding);
    let witnesses = WitnessRegistry::new();
    witnesses.mark(generation, Instant::now())?;
    assert!(
        witnesses.poison_for_test(),
        "the test helper must poison the witness lock"
    );

    let result = report_rejection_for_store(
        &fixture.store,
        &witnesses,
        generation,
        &monotony::StdMonotonicClock,
    );

    assert!(
        matches!(
            result,
            Err(LifecycleFailure::Configuration(
                ConfigurationError::Witness(_)
            ))
        ),
        "a poisoned witness registry must fail closed before taking the lease"
    );
    assert!(
        witnesses.witnessed_at(generation).is_err(),
        "a poisoned registry must not expose a rejected generation as witnessed"
    );
    let lease = fixture.store.acquire_lease()?;
    let loaded = LeaseSession::new(&lease).load(test_deadline())?;
    let status = match loaded {
        LoadedCredential::Versioned { status, .. } => Some(status),
        _ => None,
    };
    assert_eq!(
        status,
        Some(CredentialStatus::Ready),
        "failing before the lease must leave the rejected record unretired"
    );
    Ok(())
}

#[cfg(unix)]
#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn the_credential_file_is_owner_only_and_encrypted(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let lease = fixture.store.acquire_lease()?;
    lease.commit_record_by(
        &stored(
            CredentialStatus::Ready,
            RecordShape::plain("gho_secret", 1, 100),
        ),
        test_deadline(),
    )?;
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

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn preserving_a_corrupt_record_renames_it_and_keeps_the_original_name_free(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let credential_file = EncryptedGitHubTokenStore::<PrefixEncryptor>::credential_file();
    write_root_file(&fixture.root, credential_file, b"corrupt")?;

    fixture
        .store
        .acquire_lease()?
        .preserve_corrupt_by(test_deadline())?;

    assert!(
        read_root_file(&fixture.root, credential_file).is_err(),
        "the corrupt record must leave the original name"
    );
    assert_eq!(
        read_root_file(&fixture.root, &format!("{credential_file}.corrupt"))?,
        b"corrupt",
        "the first backup must hold the preserved bytes"
    );
    Ok(())
}

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn a_second_corrupt_record_uses_the_next_free_backup_name(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let credential_file = EncryptedGitHubTokenStore::<PrefixEncryptor>::credential_file();
    write_root_file(&fixture.root, credential_file, b"first")?;
    fixture
        .store
        .acquire_lease()?
        .preserve_corrupt_by(test_deadline())?;
    write_root_file(&fixture.root, credential_file, b"second")?;
    fixture
        .store
        .acquire_lease()?
        .preserve_corrupt_by(test_deadline())?;

    assert_eq!(
        read_root_file(&fixture.root, &format!("{credential_file}.corrupt"))?,
        b"first",
        "the first backup must be untouched"
    );
    assert_eq!(
        read_root_file(&fixture.root, &format!("{credential_file}.corrupt.1"))?,
        b"second",
        "the second backup must not overwrite the first"
    );
    Ok(())
}

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn a_preexisting_backup_is_never_replaced(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let credential_file = EncryptedGitHubTokenStore::<PrefixEncryptor>::credential_file();
    write_root_file(
        &fixture.root,
        &format!("{credential_file}.corrupt"),
        b"older backup",
    )?;
    write_root_file(&fixture.root, credential_file, b"new corrupt record")?;

    fixture
        .store
        .acquire_lease()?
        .preserve_corrupt_by(test_deadline())?;

    assert_eq!(
        read_root_file(&fixture.root, &format!("{credential_file}.corrupt"))?,
        b"older backup",
        "an existing first backup must not be replaced by a no-replace rename"
    );
    assert_eq!(
        read_root_file(&fixture.root, &format!("{credential_file}.corrupt.1"))?,
        b"new corrupt record",
        "the new corrupt record must move to the next free backup name"
    );
    assert!(
        read_root_file(&fixture.root, credential_file).is_err(),
        "the corrupt record must leave the active credential name"
    );
    Ok(())
}

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn an_exhausted_backup_namespace_fails_closed(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let credential_file = EncryptedGitHubTokenStore::<PrefixEncryptor>::credential_file();
    // Fill every backup name the store will consider (0 through 99).
    for index in 0..100 {
        let name = if index == 0 {
            format!("{credential_file}.corrupt")
        } else {
            format!("{credential_file}.corrupt.{index}")
        };
        write_root_file(&fixture.root, &name, b"taken")?;
    }
    write_root_file(&fixture.root, credential_file, b"corrupt")?;

    assert!(
        matches!(
            fixture
                .store
                .acquire_lease()?
                .preserve_corrupt_by(test_deadline()),
            Err(TokenStoreError::BackupUnavailable)
        ),
        "every taken backup name must fail closed instead of overwriting"
    );
    assert_eq!(
        read_root_file(&fixture.root, credential_file)?,
        b"corrupt",
        "a failed preservation must leave the corrupt record in place"
    );
    Ok(())
}

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn bounded_acquisition_returns_busy_when_another_lease_is_held(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let held = fixture.store.acquire_lease()?;

    let contender = fixture.store.acquire_lease_bounded(Duration::from_secs(5));

    assert!(
        matches!(contender, Err(LeaseError::Busy)),
        "a bounded acquisition must report contention rather than waiting, got {:?}",
        contender.map(|_| ())
    );
    drop(held);
    let reacquired = fixture.store.acquire_lease_bounded(Duration::from_secs(5));
    assert!(
        reacquired.is_ok(),
        "releasing the held lease must let the bounded acquisition succeed, got {:?}",
        reacquired.map(|_| ())
    );
    Ok(())
}
