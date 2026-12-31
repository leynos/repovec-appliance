//! Deterministic delayed-read tests for credential-storage deadlines.
//!
//! They use a narrow ciphertext-source seam to reproduce a file read that
//! stalls across the storage deadline, proving that a resumed worker never
//! starts decryption after the deadline and that a decrypt starting before
//! the deadline receives the shared absolute deadline.

use std::{
    convert::Infallible,
    error::Error,
    sync::{
        Arc,
        Condvar,
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use repovec_core::github_oauth::lifecycle::CredentialStatus;

use super::{
    CredentialEncryptor,
    LoadedRecord,
    SystemdCredsEncryptor,
    SystemdCredsError,
    TokenStoreError,
    storage::{BoundedCiphertext, CiphertextSource},
    support::{RecordShape, StoreFixture, stored},
};
use crate::github_token_store::{CommandInvocation, CommandOutput, CommandRunner, StdoutCapture};

/// Blocks a storage read until the test releases it.
#[derive(Default)]
struct ReadGate {
    /// Shared gate state.
    state: Mutex<GateState>,
    /// Notified when the state changes.
    changed: Condvar,
}

/// State of a [`ReadGate`].
#[derive(Default)]
struct GateState {
    /// Whether a reader must block.
    armed: bool,
    /// Whether the reader has entered the gate.
    entered: bool,
    /// Whether the test has released readers.
    released: bool,
}

impl ReadGate {
    /// Arms the gate for the next read.
    fn arm(&self) {
        let mut state = self.lock();
        state.armed = true;
        state.entered = false;
        state.released = false;
    }

    /// Blocks the reader until released.
    fn wait_if_armed(&self) {
        let mut state = self.lock();
        if !state.armed {
            return;
        }
        state.armed = false;
        state.entered = true;
        self.changed.notify_all();
        while !state.released {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Waits until the armed reader has entered the gate.
    fn wait_entered(&self) {
        let mut state = self.lock();
        while !state.entered {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Releases every waiting reader.
    fn release(&self) {
        let mut state = self.lock();
        state.released = true;
        self.changed.notify_all();
    }

    /// Locks the gate state, recovering from a poisoned lock.
    fn lock(&self) -> std::sync::MutexGuard<'_, GateState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Ciphertext source that optionally stalls at a gate before returning bytes.
struct TestSource {
    /// Gate controlling the read.
    gate: Arc<ReadGate>,
    /// Shared ciphertext returned after any stall.
    ciphertext: Arc<Vec<u8>>,
}

impl CiphertextSource for TestSource {
    fn read_ciphertext(&self, _root: &cap_std::fs_utf8::Dir) -> std::io::Result<BoundedCiphertext> {
        self.gate.wait_if_armed();
        Ok(BoundedCiphertext::Read(self.ciphertext.as_ref().clone()))
    }
}

/// Encryptor that counts decrypt calls and records their deadlines.
#[derive(Clone, Default)]
struct DecryptSpy {
    /// Number of decrypt calls observed.
    calls: Arc<AtomicUsize>,
    /// Deadlines passed to decrypt.
    deadlines: Arc<Mutex<Vec<Instant>>>,
}

impl DecryptSpy {
    /// Returns the recorded decrypt deadlines.
    fn deadlines(&self) -> Vec<Instant> {
        self.deadlines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl CredentialEncryptor for DecryptSpy {
    type Error = Infallible;

    fn encrypt(&self, plaintext: &[u8], _deadline: Instant) -> Result<Vec<u8>, Self::Error> {
        let mut encrypted = b"encrypted:".to_vec();
        encrypted.extend(plaintext.iter().rev());
        Ok(encrypted)
    }

    fn decrypt(&self, ciphertext: &[u8], deadline: Instant) -> Result<Vec<u8>, Self::Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.deadlines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(deadline);
        let encrypted = ciphertext.strip_prefix(b"encrypted:").unwrap_or(ciphertext);
        Ok(encrypted.iter().rev().copied().collect())
    }
}

/// Recording command runner used to prove deadlines prevent spawning.
#[derive(Clone, Default)]
struct SpyRunner {
    /// Deadlines received by invocations.
    deadlines: Arc<Mutex<Vec<Instant>>>,
    /// Standard output returned for every invocation.
    output: Vec<u8>,
}

impl CommandRunner for SpyRunner {
    type Error = Infallible;

    fn run<I, S>(&self, invocation: CommandInvocation<'_, I>) -> Result<CommandOutput, Self::Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        self.deadlines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(invocation.deadline);
        Ok(CommandOutput {
            status_code: Some(0),
            stderr: Vec::new(),
            stdout: self.output.clone(),
            timed_out: false,
            reaped: true,
            stdout_capture: StdoutCapture::Complete,
        })
    }
}

impl SpyRunner {
    /// Returns how many command invocations reached the runner.
    fn invocation_count(&self) -> usize {
        self.deadlines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}

/// Result of preparing a store, decrypt spy, and seeded ciphertext.
type PreparedStore = Result<
    (
        super::EncryptedGitHubTokenStore<DecryptSpy>,
        DecryptSpy,
        Vec<u8>,
    ),
    Box<dyn Error>,
>;

/// Builds a store with a decrypt spy and one seeded ciphertext.
fn prepare_store(fixture: &StoreFixture) -> PreparedStore {
    let record = stored(
        CredentialStatus::Ready,
        RecordShape::plain("gho_delayed", 1, 100),
    );
    let plaintext = super::record::encode::<Infallible>(&record)?;
    let mut ciphertext = b"encrypted:".to_vec();
    ciphertext.extend(plaintext.iter().rev());
    let spy = DecryptSpy::default();
    let store = super::EncryptedGitHubTokenStore::open(&fixture.root, spy.clone())?;
    Ok((store, spy, ciphertext))
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions describe contract violations after fallible setup"
)]
fn a_read_stalled_past_the_deadline_never_starts_decrypt() -> Result<(), Box<dyn Error>> {
    let fixture = super::support::open_store()?;
    let (store, spy, ciphertext) = prepare_store(&fixture)?;
    let lease = store.acquire_lease()?;
    let gate = Arc::new(ReadGate::default());
    gate.arm();
    let source = TestSource {
        gate: Arc::clone(&gate),
        ciphertext: Arc::new(ciphertext),
    };
    let deadline = Instant::now() + Duration::from_millis(50);
    let guard = lease.worker_guard_for_test()?;
    let outcome = store.read_record_with_source(guard, Arc::new(source), deadline);
    assert!(
        matches!(outcome, Err(TokenStoreError::TimedOut(_))),
        "a read that stalls past the deadline must time out"
    );
    gate.wait_entered();
    gate.release();
    let idle_deadline = Instant::now() + Duration::from_secs(2);
    while store.has_in_flight_worker() {
        assert!(
            Instant::now() < idle_deadline,
            "the stalled read worker must finish within the test allowance"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let calls = spy.calls.load(Ordering::SeqCst);
    assert_eq!(
        calls, 0,
        "a worker that resumes after the deadline must not start decrypt"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions describe contract violations after fallible setup"
)]
fn a_decrypt_started_before_the_deadline_receives_only_the_remaining_time()
-> Result<(), Box<dyn Error>> {
    let fixture = super::support::open_store()?;
    let (store, spy, ciphertext) = prepare_store(&fixture)?;
    let lease = store.acquire_lease()?;
    let gate = Arc::new(ReadGate::default());
    gate.arm();
    let source = TestSource {
        gate: Arc::clone(&gate),
        ciphertext: Arc::new(ciphertext),
    };
    let deadline = Instant::now() + Duration::from_millis(2000);
    let releaser = {
        let gate_clone = Arc::clone(&gate);
        std::thread::spawn(move || {
            gate_clone.wait_entered();
            std::thread::sleep(Duration::from_millis(1700));
            gate_clone.release();
        })
    };
    let guard = lease.worker_guard_for_test()?;
    let loaded = store.read_record_with_source(guard, Arc::new(source), deadline)?;
    releaser
        .join()
        .map_err(|_| std::io::Error::other("the gate releaser thread must not panic"))?;
    assert!(
        matches!(loaded, LoadedRecord::Versioned(_)),
        "a read and decrypt that finish before the deadline must return the record"
    );
    assert_eq!(
        spy.calls.load(Ordering::SeqCst),
        1,
        "a read that completes before the deadline must decrypt once"
    );
    let received = spy
        .deadlines()
        .first()
        .copied()
        .expect("decrypt must receive a deadline");
    assert_eq!(
        received, deadline,
        "decrypt must receive the storage step's shared absolute deadline"
    );
    assert!(
        received < Instant::now() + Duration::from_millis(500),
        "a delayed read must not restart the full original timeout at decrypt time"
    );
    Ok(())
}

#[test]
fn systemd_encryptor_checks_the_deadline_before_starting_a_command() {
    let spy = SpyRunner {
        output: b"ciphertext".to_vec(),
        ..SpyRunner::default()
    };
    let encryptor = SystemdCredsEncryptor::new(spy.clone());
    let original = Instant::now() + Duration::from_millis(20);
    std::thread::sleep(Duration::from_millis(60));
    let result = encryptor.decrypt(b"ciphertext", original);
    assert!(
        matches!(
            result,
            Err(SystemdCredsError::Timeout { reaped: false, .. })
        ),
        "a command invoked after its deadline must time out before spawning, got {result:?}"
    );
    assert_eq!(
        spy.invocation_count(),
        0,
        "the command runner must not be invoked after the deadline"
    );
}

#[test]
fn systemd_encryptor_passes_only_the_remaining_time_to_the_command() {
    let spy = SpyRunner {
        output: b"ciphertext".to_vec(),
        ..SpyRunner::default()
    };
    let encryptor = SystemdCredsEncryptor::new(spy.clone());
    let deadline = Instant::now() + Duration::from_millis(1200);
    encryptor
        .decrypt(b"ciphertext", deadline)
        .expect("a command with time remaining should succeed");
    let deadlines = spy
        .deadlines
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let received = deadlines
        .first()
        .copied()
        .expect("the command runner must receive one deadline");
    assert_eq!(
        received, deadline,
        "the command runner must receive the same absolute deadline as the encryptor"
    );
}
