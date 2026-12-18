//! In-process witnesses for credential generations.
//!
//! A witness exists only while this process holds evidence for a generation:
//! it committed the generation, or validated it and has seen no rejection of it
//! since. A witness lets a usable credential skip a second identity request in
//! the same process. It never survives a restart, and losing it only causes a
//! fresh validation.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Instant,
};

use repovec_core::github_oauth::lifecycle::CredentialGeneration;

/// Tracks the generations this process committed or validated.
///
/// Clones share the same registry, so a source that owns the registry and a
/// caller that checks its state observe the same witnesses.
#[derive(Clone, Debug, Default)]
pub struct WitnessRegistry {
    /// Monotonic instant at which each generation became witnessed.
    witnessed: Arc<Mutex<HashMap<CredentialGeneration, Instant>>>,
}

impl WitnessRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self { Self::default() }

    /// Records a generation as witnessed from `started_at`.
    pub fn mark(&self, generation: CredentialGeneration, started_at: Instant) {
        if let Ok(mut witnessed) = self.witnessed.lock() {
            let _previous = witnessed.insert(generation, started_at);
        }
    }

    /// Returns the instant a generation became witnessed, when it is known.
    #[must_use]
    pub fn witnessed_at(&self, generation: CredentialGeneration) -> Option<Instant> {
        self.witnessed
            .lock()
            .ok()
            .and_then(|witnessed| witnessed.get(&generation).copied())
    }

    /// Removes any witness for a generation that was rejected.
    pub fn clear(&self, generation: CredentialGeneration) {
        if let Ok(mut witnessed) = self.witnessed.lock() {
            let _removed = witnessed.remove(&generation);
        }
    }
}
