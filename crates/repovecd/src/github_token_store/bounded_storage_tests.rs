//! Deadline-bounded storage boundary tests.
//!
//! A stalled decrypt or encrypt runs on a detached worker that keeps a
//! duplicate of the exclusive lease descriptor. A timeout before any mutation
//! aborts the worker and releases the lock, while the same lease refuses
//! overlapping operations until that worker actually finishes.

use std::{
    error::Error,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use repovec_core::github_oauth::lifecycle::CredentialStatus;
use rstest::{fixture, rstest};

use super::{
    CredentialEncryptor,
    EncryptedGitHubTokenStore,
    LeaseError,
    TokenStoreError,
    lease::LeaseSession,
    support::{FixtureError, RecordShape, StoreFixture, TEST_TIMEOUT, open_store, ready, stored},
    test_deadline_after as store_deadline,
};
use crate::{
    github_device_flow::TokenStore,
    github_token_lifecycle::{CredentialSession, LoadedCredential},
};

/// Gate that blocks the next armed transform call until released.
#[derive(Default)]
struct StallGate {
    /// Shared state: whether the gate is armed, has been entered, or released.
    state: Mutex<GateState>,
    /// Notified whenever the gate state changes.
    changed: Condvar,
}

/// State of a [`StallGate`].
#[derive(Clone, Copy, Default)]
struct GateState {
    /// Whether the next transform call must block.
    armed: bool,
    /// Whether the blocked worker has reached the gate.
    entered: bool,
    /// Whether the test has released the blocked worker.
    released: bool,
}

impl StallGate {
    /// Arms the gate for the next transform call.
    fn arm(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.armed = true;
        }
    }

    /// Blocks the armed worker until the test releases it.
    fn wait_if_armed(&self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if !state.armed {
            return;
        }
        state.armed = false;
        state.entered = true;
        self.changed.notify_all();
        while !state.released {
            let Ok(next) = self.changed.wait(state) else {
                return;
            };
            state = next;
        }
        state.entered = false;
        self.changed.notify_all();
    }

    /// Waits until the armed worker has entered the gate.
    fn wait_entered(&self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        while state.armed && !state.entered {
            let Ok(next) = self.changed.wait(state) else {
                return;
            };
            state = next;
        }
    }

    /// Releases the blocked worker.
    fn release(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.released = true;
            self.changed.notify_all();
        }
    }
}

/// Encryptor whose armed encrypt or decrypt blocks at a [`StallGate`].
struct StallEncryptor {
    /// Gate blocking the armed direction.
    gate: Arc<StallGate>,
    /// Which direction the gate blocks: `true` for decrypt, `false` for encrypt.
    stall_decrypt: bool,
}

impl StallEncryptor {
    /// Creates an encryptor whose gate blocks the selected direction.
    fn new(stall_decrypt: bool) -> Self {
        Self {
            gate: Arc::new(StallGate::default()),
            stall_decrypt,
        }
    }
}

impl CredentialEncryptor for StallEncryptor {
    type Error = std::convert::Infallible;

    fn encrypt(&self, plaintext: &[u8], _deadline: Instant) -> Result<Vec<u8>, Self::Error> {
        if !self.stall_decrypt {
            self.gate.wait_if_armed();
        }
        let mut encrypted = b"encrypted:".to_vec();
        encrypted.extend(plaintext.iter().rev());
        Ok(encrypted)
    }

    fn decrypt(&self, ciphertext: &[u8], _deadline: Instant) -> Result<Vec<u8>, Self::Error> {
        if self.stall_decrypt {
            self.gate.wait_if_armed();
        }
        let encrypted = ciphertext.strip_prefix(b"encrypted:").unwrap_or(ciphertext);
        Ok(encrypted.iter().rev().copied().collect())
    }
}

#[fixture]
fn base_fixture() -> Result<StoreFixture, FixtureError> {
    // Arrangement is fallible, so the test body receives the error.
    open_store()
}

#[rstest]
#[case::stalled_load(true)]
#[case::stalled_commit(false)]
fn a_stalled_storage_operation_times_out_and_keeps_the_lease(
    base_fixture: Result<StoreFixture, FixtureError>,
    #[case] stalled_load: bool,
) {
    stall_case(base_fixture, stalled_load).expect("the stalled storage case should complete");
}

/// Drives one stalled storage case and reports setup or assertion failures.
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions describe contract violations after fallible setup"
)]
fn stall_case(
    base_fixture: Result<StoreFixture, FixtureError>,
    stalled_load: bool,
) -> Result<(), Box<dyn Error>> {
    let base = base_fixture?;
    let encryptor = StallEncryptor::new(stalled_load);
    let gate = Arc::clone(&encryptor.gate);
    let store = EncryptedGitHubTokenStore::open(&base.root, encryptor)?;

    let seeding = store.acquire_lease()?;
    seeding.commit_record_by(
        &stored(
            CredentialStatus::Ready,
            RecordShape::plain("gho_stalled", 1, 100),
        ),
        store_deadline(TEST_TIMEOUT),
    )?;
    drop(seeding);
    gate.arm();

    let lease = acquire_eventually(&store)?;
    let started = Instant::now();
    let outcome = run_operation(&lease, stalled_load, "gho_replacement");
    let elapsed = started.elapsed();

    assert!(
        matches!(outcome, Err(TokenStoreError::TimedOut(_))),
        "a stalled transform must map to a typed storage timeout"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "the caller must return at its deadline, took {elapsed:?}"
    );
    let reused = run_operation(&lease, stalled_load, "gho_second");
    assert!(
        matches!(reused, Err(TokenStoreError::InFlight)),
        "the same lease must refuse a second operation while its timed-out worker still runs, got \
         {reused:?}"
    );
    drop(lease);
    gate.wait_entered();
    let during = store.acquire_lease();
    assert!(
        matches!(during, Err(LeaseError::Busy)),
        "a fresh lease must stay busy while the timed-out worker is still running, got {during:?}"
    );
    gate.release();
    let after = acquire_eventually(&store)?;
    let matches_original = load_matches_original(&after)?;
    let expectation = if stalled_load {
        "a stalled load must leave the original record in place"
    } else {
        "an aborted commit must leave the original record after the worker finishes"
    };
    assert!(matches_original, "{expectation}");
    Ok(())
}

/// Loads the record after the stalled worker finished and reports whether it
/// still holds the original stall credential.
fn load_matches_original(
    lease: &super::CredentialLease<'_, StallEncryptor>,
) -> Result<bool, Box<dyn Error>> {
    let loaded = LeaseSession::new(lease).load(store_deadline(TEST_TIMEOUT))?;
    let matches_original = matches!(
        loaded,
        LoadedCredential::Versioned {
            status: CredentialStatus::Ready,
            credential,
            ..
        } if credential.access_token.secret() == "gho_stalled"
    );
    Ok(matches_original)
}

/// Polls for the exclusive lease until it is free or the allowance expires.
fn acquire_eventually(
    store: &EncryptedGitHubTokenStore<StallEncryptor>,
) -> Result<super::CredentialLease<'_, StallEncryptor>, Box<dyn Error>> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match store.acquire_lease() {
            Ok(lease) => return Ok(lease),
            Err(LeaseError::Busy) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => {
                return Err(format!("the lease never became free: {error}").into());
            }
        }
    }
}

/// Runs one load or commit with a short timeout against an armed stall.
fn run_operation(
    lease: &super::CredentialLease<'_, StallEncryptor>,
    stalled_load: bool,
    secret: &str,
) -> Result<(), TokenStoreError<std::convert::Infallible>> {
    let timeout = Duration::from_millis(50);
    if stalled_load {
        lease
            .load_record_by(store_deadline(timeout))
            .map(|_loaded| ())
    } else {
        lease.store(&ready(secret, 2, 200), store_deadline(timeout))
    }
}
