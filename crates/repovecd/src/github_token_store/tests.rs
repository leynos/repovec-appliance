//! Tests for encrypted credential persistence and the writer lease.

#![expect(
    clippy::panic_in_result_fn,
    reason = "rstest supplies fallible store fixtures; assertion failures are this suite's \
              diagnostics"
)]

use std::{
    error::Error,
    sync::{Arc, Barrier},
    thread,
};

use repovec_core::github_oauth::lifecycle::CredentialStatus;
use rstest::{fixture, rstest};

use super::{
    CredentialEncryptor,
    EncryptedGitHubTokenStore,
    LOCK_FILE,
    LeaseError,
    LoadedRecord,
    TokenStoreError,
    support::{
        FailingDecryptor,
        FixtureError,
        PrefixEncryptor,
        StoreFixture,
        open_store,
        read_root_file,
        ready,
        stored_with_refresh,
        write_root_file,
    },
};
use crate::{
    github_device_flow::TokenStore,
    github_token_lifecycle::{CredentialSession, LoadedCredential},
};

#[fixture]
fn store_fixture() -> Result<StoreFixture, FixtureError> {
    // Arrangement is fallible, so the test body receives the error.
    open_store()
}

#[rstest]
fn a_committed_record_round_trips(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let credential = ready("gho_secret", 7, 100);
    let lease = fixture.store.acquire_lease()?;
    lease.store(&credential)?;
    let loaded = lease.load_record()?;
    drop(lease);

    match loaded {
        LoadedRecord::Versioned(record) => {
            assert_eq!(
                record.status,
                CredentialStatus::Ready,
                "a stored credential must come back ready"
            );
            assert_eq!(
                record.access_token.secret(),
                "gho_secret",
                "the access secret must round-trip"
            );
            assert_eq!(
                record.metadata, credential.metadata,
                "the lifecycle metadata must round-trip"
            );
        }
        _ => panic!("a committed record must decode as a versioned record"),
    }
    Ok(())
}

#[rstest]
fn the_lease_is_busy_while_held(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let first = fixture.store.acquire_lease()?;

    assert!(
        matches!(fixture.store.acquire_lease(), Err(LeaseError::Busy)),
        "a second lease attempt must report busy while the first is held"
    );

    drop(first);
    let second = fixture.store.acquire_lease()?;
    drop(second);
    Ok(())
}

#[rstest]
fn the_lease_is_exclusive_across_threads(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let held = Arc::new(Barrier::new(2));
    let released = Arc::new(Barrier::new(2));
    let store = &fixture.store;

    thread::scope(|scope| {
        let held_in_thread = Arc::clone(&held);
        let released_in_thread = Arc::clone(&released);
        let holder = scope.spawn(move || {
            let lease = store.acquire_lease().expect("the holder should acquire");
            held_in_thread.wait();
            released_in_thread.wait();
            drop(lease);
        });

        held.wait();
        assert!(
            matches!(store.acquire_lease(), Err(LeaseError::Busy)),
            "another thread must not acquire a held lease"
        );
        released.wait();
        holder.join().expect("the holder thread should finish");
    });

    Ok(())
}

#[cfg(target_os = "linux")]
#[rstest]
fn a_second_process_cannot_hold_the_lease(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    {
        let lease = fixture.store.acquire_lease()?;
        drop(lease);
    }
    let mut holder = std::process::Command::new("sh")
        .arg("-c")
        .arg("exec 9>\"$1\"; flock -n 9 || exit 9; echo ready > ready; sleep 5 9>&-")
        .arg("sh")
        .arg(LOCK_FILE)
        .current_dir(&fixture.root)
        .spawn()?;
    let mut acquired = false;
    for _ in 0..100 {
        if read_root_file(&fixture.root, "ready").is_ok() {
            acquired = true;
            break;
        }
        thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        acquired,
        "the holder process should acquire the credential lock"
    );
    assert!(
        matches!(fixture.store.acquire_lease(), Err(LeaseError::Busy)),
        "a lease held by another process must be reported busy"
    );
    holder.kill()?;
    holder.wait()?;
    Ok(())
}

#[rstest]
fn the_lock_file_is_a_stable_sibling(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let lease = fixture.store.acquire_lease()?;
    drop(lease);

    assert!(
        read_root_file(&fixture.root, LOCK_FILE).is_ok(),
        "the lock file must persist after the lease is released"
    );
    assert_ne!(
        LOCK_FILE,
        EncryptedGitHubTokenStore::<PrefixEncryptor>::credential_file(),
        "the lock must not share the replaceable credential file"
    );
    Ok(())
}

#[rstest]
#[case(CredentialStatus::NeedsDeviceFlow)]
#[case(CredentialStatus::Refreshing)]
fn a_retired_record_keeps_its_retired_status(
    store_fixture: Result<StoreFixture, FixtureError>,
    #[case] status: CredentialStatus,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let mut record = stored_with_refresh("gho_secret", 1);
    record.status = status;
    let lease = fixture.store.acquire_lease()?;
    lease.commit_record(&record)?;
    match lease.load()? {
        LoadedCredential::Versioned {
            status: loaded_status,
            ..
        } => assert_eq!(
            loaded_status, status,
            "the retired status must round-trip through storage"
        ),
        other => panic!("a committed record must load as versioned, got {other:?}"),
    }
    Ok(())
}

#[rstest]
fn a_missing_record_is_reported_separately(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let lease = fixture.store.acquire_lease()?;

    assert!(
        matches!(lease.load()?, LoadedCredential::Missing),
        "an absent credential must be reported as missing"
    );
    Ok(())
}

/// Writes `plaintext` as the encrypted credential of `fixture`.
fn write_plaintext_record(fixture: &StoreFixture, plaintext: &[u8]) -> Result<(), Box<dyn Error>> {
    let ciphertext = PrefixEncryptor.encrypt(plaintext)?;
    write_root_file(
        &fixture.root,
        EncryptedGitHubTokenStore::<PrefixEncryptor>::credential_file(),
        &ciphertext,
    )?;
    Ok(())
}

/// How a plaintext record must decode.
enum DecodeExpectation {
    /// The record decodes as a legacy bare bearer.
    Legacy,
    /// The record fails closed rather than fall back to legacy.
    Corrupt,
}

#[rstest]
#[case(b"gho_legacy".as_slice(), DecodeExpectation::Legacy)]
#[case(b"repovec-github-token-v1\n{".as_slice(), DecodeExpectation::Corrupt)]
fn a_plaintext_record_decodes_or_fails_closed(
    store_fixture: Result<StoreFixture, FixtureError>,
    #[case] plaintext: &[u8],
    #[case] expected: DecodeExpectation,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    write_plaintext_record(&fixture, plaintext)?;
    let lease = fixture.store.acquire_lease()?;
    let loaded = lease.load_record();

    match expected {
        DecodeExpectation::Legacy => assert!(
            matches!(loaded, Ok(LoadedRecord::Legacy(_))),
            "an unprefixed bearer must decode as a legacy record"
        ),
        DecodeExpectation::Corrupt => assert!(
            matches!(loaded, Err(TokenStoreError::RecordDecode(_))),
            "a corrupt prefixed record must fail closed, not fall back to legacy"
        ),
    }
    Ok(())
}

#[rstest]
fn an_unsupported_record_version_fails_closed(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    write_plaintext_record(&fixture, b"repovec-github-token-v9\n{}")?;

    let lease = fixture.store.acquire_lease()?;
    assert!(
        matches!(
            lease.load(),
            Err(TokenStoreError::UnsupportedRecordVersion(9))
        ),
        "an unknown schema version must be reported as unsupported"
    );
    Ok(())
}

#[rstest]
fn a_decrypt_failure_is_a_storage_error(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    write_root_file(
        &fixture.root,
        EncryptedGitHubTokenStore::<PrefixEncryptor>::credential_file(),
        b"ciphertext",
    )?;
    let store = EncryptedGitHubTokenStore::open(&fixture.root, FailingDecryptor)?;
    let lease = store.acquire_lease()?;

    assert!(
        matches!(lease.load(), Err(TokenStoreError::Decrypt(_))),
        "a decrypt failure must be a storage error"
    );
    Ok(())
}
