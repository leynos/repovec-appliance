//! Tests for encrypted credential persistence and the writer lease.
//!
//! They cover atomic writes, backups, lock contention, and record statuses.

use std::{error::Error, thread, time::Duration};

use repovec_core::github_oauth::lifecycle::CredentialStatus;
use rstest::{fixture, rstest};

#[cfg(target_os = "linux")]
use super::support::HolderProcess;
use super::{
    CredentialEncryptor,
    EncryptedGitHubTokenStore,
    LOCK_FILE,
    LeaseError,
    LeaseSession,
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
        test_deadline,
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
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn a_committed_record_round_trips(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let credential = ready("gho_secret", 7, 100);
    let lease = fixture.store.acquire_lease()?;
    lease.store(&credential, test_deadline())?;
    let loaded = lease.load_record_by(test_deadline())?;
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
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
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
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn the_lease_is_exclusive_across_threads(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    use std::sync::mpsc;

    let fixture = store_fixture?;
    let (acquired_tx, acquired_rx) = mpsc::channel();
    let (release_sender, release_rx) = mpsc::channel();
    let store = &fixture.store;

    thread::scope(|scope| {
        // Move the sender into the closure so returning or unwinding
        // disconnects the channel and releases the holder.
        let release_tx = release_sender;
        let holder = scope.spawn(move || {
            let lease = match store.acquire_lease() {
                Ok(lease) => lease,
                Err(error) => {
                    let _sent_error = acquired_tx.send(Err(error.to_string()));
                    return;
                }
            };
            let _sent_acquired = acquired_tx.send(Ok(()));
            let _waited = release_rx.recv();
            drop(lease);
        });

        let acquired = acquired_rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| "the holder should report acquisition within the bound")?;
        if acquired.is_err() {
            let _released_on_error = release_tx.send(());
            let _joined_on_error = holder.join();
            return Err(format!("the holder should acquire the lease: {acquired:?}").into());
        }
        let contender = store.acquire_lease();
        let _released = release_tx.send(());
        let _joined = holder.join();
        let outcome = match &contender {
            Ok(_) => "acquired".to_owned(),
            Err(error) => error.to_string(),
        };
        assert!(
            matches!(contender, Err(LeaseError::Busy)),
            "another thread must not acquire a held lease, got {outcome}"
        );
        Ok::<(), Box<dyn Error>>(())
    })
}

#[cfg(target_os = "linux")]
#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn a_second_process_cannot_hold_the_lease(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    {
        let lease = fixture.store.acquire_lease()?;
        drop(lease);
    }
    let mut holder = HolderProcess::spawn(&fixture.root)?;
    let ready = holder.wait_ready()?;
    assert!(
        ready,
        "the holder process should announce it acquired the credential lock"
    );

    let contender = fixture.store.acquire_lease();
    holder.release()?;
    let outcome = match &contender {
        Ok(_) => "acquired".to_owned(),
        Err(error) => error.to_string(),
    };
    assert!(
        matches!(contender, Err(LeaseError::Busy)),
        "a lease held by another process must be reported busy, got {outcome}"
    );
    Ok(())
}

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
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
    lease.commit_record_by(&record, test_deadline())?;
    match LeaseSession::new(&lease).load(test_deadline())? {
        LoadedCredential::Versioned {
            status: loaded_status,
            ..
        } if loaded_status == status => Ok(()),
        LoadedCredential::Versioned {
            status: loaded_status,
            ..
        } => Err(format!(
            concat!(
                "the retired status must round-trip through storage: ",
                "expected {:?}, got {:?}"
            ),
            status, loaded_status
        )
        .into()),
        other => Err(format!("a committed record must load as versioned, got {other:?}").into()),
    }
}

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn a_missing_record_is_reported_separately(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    let lease = fixture.store.acquire_lease()?;

    assert!(
        matches!(
            LeaseSession::new(&lease).load(test_deadline())?,
            LoadedCredential::Missing
        ),
        "an absent credential must be reported as missing"
    );
    Ok(())
}

/// Writes `plaintext` as the encrypted credential of `fixture`.
fn write_plaintext_record(fixture: &StoreFixture, plaintext: &[u8]) -> Result<(), Box<dyn Error>> {
    let ciphertext = PrefixEncryptor.encrypt(plaintext, test_deadline())?;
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
    let loaded = lease.load_record_by(test_deadline());

    match expected {
        DecodeExpectation::Legacy => {
            if matches!(loaded, Ok(LoadedRecord::Legacy(_))) {
                Ok(())
            } else {
                Err("an unprefixed bearer must decode as a legacy record".into())
            }
        }
        DecodeExpectation::Corrupt => {
            if matches!(loaded, Err(TokenStoreError::RecordDecode(_))) {
                Ok(())
            } else {
                Err("a corrupt prefixed record must fail closed, not fall back to legacy".into())
            }
        }
    }
}

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
fn an_unsupported_record_version_fails_closed(
    store_fixture: Result<StoreFixture, FixtureError>,
) -> Result<(), Box<dyn Error>> {
    let fixture = store_fixture?;
    write_plaintext_record(&fixture, b"repovec-github-token-v9\n{}")?;

    let lease = fixture.store.acquire_lease()?;
    assert!(
        matches!(
            LeaseSession::new(&lease).load(test_deadline()),
            Err(TokenStoreError::UnsupportedRecordVersion(9))
        ),
        "an unknown schema version must be reported as unsupported"
    );
    Ok(())
}

#[rstest]
#[expect(
    clippy::panic_in_result_fn,
    reason = "fallible fixture setup reports through assertion diagnostics"
)]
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
        matches!(
            LeaseSession::new(&lease).load(test_deadline()),
            Err(TokenStoreError::Decrypt(_))
        ),
        "a decrypt failure must be a storage error"
    );
    Ok(())
}
