//! Scripted clocks, responses, and assertions for the local-server workflow.
//!
//! The workflow driver advances these clocks explicitly so expiry and
//! reauthentication are deterministic. The scripted responses and request
//! assertions keep the loopback server contract visible without coupling the
//! driver to a live GitHub account.

use std::{
    error::Error,
    sync::atomic::{AtomicI64, AtomicU64, Ordering},
    time::{Duration, Instant},
};

use monotony::MonotonicClock;
use repovec_core::github_oauth::lifecycle::{ClockError, UnixSeconds, WallClock};
pub(super) use repovec_test_helpers::github_token_workflow::{
    CLIENT_ID,
    require,
    require_ciphertext_has_no_plaintext,
    require_requests,
    scripted_responses,
};
use repovecd::github_device_flow::Sleeper;
pub use repovecd::test_support::ExampleEncryptor;

/// Initial wall-clock observation for the workflow.
const START_SECONDS: i64 = 1_700_000_000;

/// A wall clock advanced explicitly between workflow invocations.
pub(super) struct ScriptedWall {
    /// Current wall-clock observation.
    now: AtomicI64,
}

impl ScriptedWall {
    /// Creates a wall clock at the initial workflow observation.
    pub(super) const fn new() -> Self {
        Self {
            now: AtomicI64::new(START_SECONDS),
        }
    }
}

impl WallClock for ScriptedWall {
    fn now(&self) -> Result<UnixSeconds, ClockError> {
        Ok(UnixSeconds::new(self.now.load(Ordering::SeqCst)))
    }
}

/// A monotonic clock advanced explicitly between workflow invocations.
pub(super) struct ScriptedClock {
    /// Instant from which elapsed time is measured.
    base: Instant,
    /// Whole elapsed seconds added to the base.
    elapsed_seconds: AtomicU64,
}

impl ScriptedClock {
    /// Creates a monotonic clock at the monotonic base.
    pub(super) fn new() -> Self {
        Self {
            base: Instant::now(),
            elapsed_seconds: AtomicU64::new(0),
        }
    }
}

impl MonotonicClock for ScriptedClock {
    fn now(&self) -> Instant {
        self.base + Duration::from_secs(self.elapsed_seconds.load(Ordering::SeqCst))
    }
}

/// A sleeper that returns immediately so poll intervals never delay the run.
pub(super) struct NoSleep;

impl Sleeper for NoSleep {
    fn sleep(&self, _duration: Duration) {}
}

/// Advances both workflow clocks by `by`.
pub(super) fn advance(
    clock: &ScriptedClock,
    wall: &ScriptedWall,
    by: Duration,
) -> Result<(), Box<dyn Error>> {
    let seconds = i64::try_from(by.as_secs())
        .map_err(|_| std::io::Error::other("workflow advance exceeds i64 seconds"))?;
    clock
        .elapsed_seconds
        .fetch_add(by.as_secs(), Ordering::SeqCst);
    wall.now.fetch_add(seconds, Ordering::SeqCst);
    Ok(())
}

/// Verifies the encrypted file does not contain any plaintext sentinel.
pub(super) fn require_ciphertext_opaque(
    root: &camino::Utf8Path,
    secrets: &[&str],
) -> Result<(), Box<dyn Error>> {
    let directory = cap_std::fs_utf8::Dir::open_ambient_dir(root, cap_std::ambient_authority())?;
    let ciphertext = directory.read(repovec_core::GITHUB_OAUTH_TOKEN_CREDENTIAL_FILE)?;
    require_ciphertext_has_no_plaintext(&ciphertext, secrets)
}
