//! In-process witnesses for credential generations.
//!
//! A witness exists only while this process holds evidence for a generation:
//! it committed the generation, or validated it and has seen no rejection of it
//! since. A witness lets a usable credential skip a second identity request in
//! the same process. It never survives a restart, and losing it only causes a
//! fresh validation.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use repovec_core::github_oauth::lifecycle::CredentialGeneration;
use thiserror::Error;

/// Failure to access the witness registry when its lock is poisoned.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("the in-process witness registry is unusable")]
pub struct WitnessRegistryError;

/// One generation's witness: when it was marked and its age at that mark.
#[derive(Clone, Copy, Debug)]
struct WitnessMark {
    /// Monotonic instant at which the generation became witnessed.
    marked_at: Instant,
    /// Monotonic age already accumulated from issuance to the mark.
    age_at_mark: Duration,
}

/// Tracks the generations this process committed or validated.
///
/// Clones share the same registry, so a source that owns the registry and a
/// caller that checks its state observe the same witnesses.
#[derive(Clone, Debug, Default)]
pub struct WitnessRegistry {
    /// Witness marks keyed by credential generation.
    witnessed: Arc<Mutex<HashMap<CredentialGeneration, WitnessMark>>>,
}

impl WitnessRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self { Self::default() }

    /// Locks the witness map, reporting a poisoned lock instead of ignoring it.
    fn lock(
        &self,
    ) -> Result<MutexGuard<'_, HashMap<CredentialGeneration, WitnessMark>>, WitnessRegistryError>
    {
        self.witnessed.lock().map_err(|_| WitnessRegistryError)
    }

    /// Records a generation as witnessed from `started_at` with no prior age.
    ///
    /// # Errors
    ///
    /// Returns [`WitnessRegistryError`] when the registry lock is poisoned.
    pub fn mark(
        &self,
        generation: CredentialGeneration,
        started_at: Instant,
    ) -> Result<(), WitnessRegistryError> {
        self.mark_with_age(generation, started_at, Duration::ZERO)
    }

    /// Records a generation as witnessed from `started_at`, carrying
    /// `age_at_mark` accumulated since issuance.
    ///
    /// # Errors
    ///
    /// Returns [`WitnessRegistryError`] when the registry lock is poisoned.
    pub fn mark_with_age(
        &self,
        generation: CredentialGeneration,
        started_at: Instant,
        age_at_mark: Duration,
    ) -> Result<(), WitnessRegistryError> {
        let mut witnessed = self.lock()?;
        let mark = WitnessMark {
            marked_at: started_at,
            age_at_mark,
        };
        let _previous = witnessed.insert(generation, mark);
        Ok(())
    }

    /// Returns the instant a generation became witnessed, when it is known.
    ///
    /// # Errors
    ///
    /// Returns [`WitnessRegistryError`] when the registry lock is poisoned.
    pub fn witnessed_at(
        &self,
        generation: CredentialGeneration,
    ) -> Result<Option<Instant>, WitnessRegistryError> {
        Ok(self.lock()?.get(&generation).map(|mark| mark.marked_at))
    }

    /// Returns the monotonic age since issuance at `now`, when witnessed.
    ///
    /// # Errors
    ///
    /// Returns [`WitnessRegistryError`] when the registry lock is poisoned.
    pub fn elapsed_since_issue(
        &self,
        generation: CredentialGeneration,
        now: Instant,
    ) -> Result<Option<Duration>, WitnessRegistryError> {
        Ok(self.lock()?.get(&generation).map(|mark| {
            mark.age_at_mark
                .saturating_add(now.saturating_duration_since(mark.marked_at))
        }))
    }

    /// Removes any witness for a generation that was rejected.
    ///
    /// # Errors
    ///
    /// Returns [`WitnessRegistryError`] when the registry lock is poisoned.
    pub fn clear(&self, generation: CredentialGeneration) -> Result<(), WitnessRegistryError> {
        let mut witnessed = self.lock()?;
        let _removed = witnessed.remove(&generation);
        Ok(())
    }
}

#[cfg(test)]
impl WitnessRegistry {
    /// Poisons the internal lock in a caught panic for failure-path tests.
    pub(crate) fn poison_for_test(&self) -> bool {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Ok(_guard) = self.witnessed.lock() {
                panic!("intentional witness lock poisoning");
            }
        }))
        .is_err()
    }
}

#[cfg(test)]
mod tests {
    //! Unit tests for poisoned witness-registry access.

    use std::time::Instant;

    use repovec_core::github_oauth::lifecycle::CredentialGeneration;

    use super::WitnessRegistry;

    #[test]
    fn a_poisoned_registry_fails_closed_and_clears_nothing_silently() {
        let registry = WitnessRegistry::new();
        let generation = CredentialGeneration::from_u128(1);
        registry
            .mark(generation, Instant::now())
            .expect("an unpoisoned registry must accept a mark");

        assert!(
            registry.poison_for_test(),
            "the test helper must poison the witness lock"
        );
        assert!(
            registry.witnessed_at(generation).is_err(),
            "a poisoned registry must not report a usable witness"
        );
        assert!(
            registry.clear(generation).is_err(),
            "a poisoned registry must not silently report a cleared witness"
        );
        assert!(
            registry.mark(generation, Instant::now()).is_err(),
            "a poisoned registry must reject new witness marks"
        );
    }
}
