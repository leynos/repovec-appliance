//! Invariant and emitted-output checks for the abstract trace model.
//!
//! These checks run after every operation. They verify generation history,
//! grant provenance, witness shape, and that a released or published
//! credential names the current committed generation.

use proptest::prelude::*;

use super::{Emitted, GrantPair, Store, model::Model};

impl Model {
    /// Checks the durable and generation invariants after one operation.
    pub(super) fn check_invariants(&self) -> Result<(), TestCaseError> {
        if let Some(generation) = self.store.generation() {
            prop_assert_ne!(
                generation.to_u128(),
                0,
                "a stored generation must be non-zero",
            );
            prop_assert!(
                self.used.contains(&generation),
                "a stored generation must have been issued",
            );
            if matches!(self.store, Store::Ready { .. }) {
                prop_assert!(
                    !self.retired.contains(&generation),
                    "a ready generation must not be retired",
                );
            }
        }
        for generation in &self.retired {
            prop_assert!(
                self.used.contains(generation),
                "every retired generation must have been issued",
            );
        }
        self.check_grant_provenance()?;
        if self.witness_current {
            let Store::Ready { metadata } = &self.store else {
                return Err(TestCaseError::fail(
                    "a witness must name a ready credential",
                ));
            };
            prop_assert_ne!(
                metadata.generation.to_u128(),
                0,
                "a witnessed credential must have a non-zero generation",
            );
        }
        Ok(())
    }

    /// Checks that the stored pair agrees with the observed grant history.
    ///
    /// A ready record must match the most recent grant; a retired or refreshing
    /// record may still carry any previously observed generation.
    fn check_grant_provenance(&self) -> Result<(), TestCaseError> {
        let Some(pair) = current_pair(&self.store) else {
            return Ok(());
        };
        let current_grant = self.granted.last().copied();
        if matches!(self.store, Store::Ready { .. }) {
            prop_assert!(
                current_grant.is_some_and(
                    |grant| grant.access == pair.access && grant.refresh == pair.refresh
                ),
                "a ready stored pair must match the current grant; store={:?}",
                self.store,
            );
        } else {
            prop_assert!(
                self.granted.iter().any(|grant| grant.access == pair.access),
                "a stored access identity must come from an observed grant; store={:?}",
                self.store,
            );
        }
        Ok(())
    }

    /// Checks that an emitted output names the current committed generation.
    pub(super) fn check_emitted(&self) -> Result<(), TestCaseError> {
        match self.emitted {
            Emitted::None => Ok(()),
            Emitted::Use(generation) => {
                let Some(metadata) = self.store.metadata() else {
                    return Err(TestCaseError::fail(
                        "a used output must leave a ready credential",
                    ));
                };
                prop_assert_eq!(
                    metadata.generation,
                    generation,
                    "a used output must name the current generation",
                );
                prop_assert!(
                    !self.retired.contains(&generation),
                    "a used output must not name a retired generation",
                );
                Ok(())
            }
            Emitted::Publication(generation) => {
                let Store::Ready { metadata } = &self.store else {
                    return Err(TestCaseError::fail(
                        "a publication must leave a ready credential",
                    ));
                };
                prop_assert_eq!(
                    metadata.generation,
                    generation,
                    "a publication must name the newly committed generation",
                );
                prop_assert!(
                    self.witness_current,
                    "a publication must mark a current witness",
                );
                prop_assert!(
                    !self.retired.contains(&generation),
                    "a publication must not name a retired generation",
                );
                Ok(())
            }
        }
    }
}

/// Maps a store to the retirement state for its current generation.
pub(super) fn retire(store: &Store) -> Store {
    store
        .generation()
        .map_or(Store::Empty, Store::NeedsDeviceFlow)
}

/// Maps a restart onto the durable record's recovery relation.
///
/// The witness is process-scoped, so a restarted `Ready` record loses it; an
/// interrupted refresh still retires its generation.
pub(super) fn restart(store: Store) -> Store {
    match store {
        Store::Refreshing(generation) => Store::NeedsDeviceFlow(generation),
        other => other,
    }
}

/// Returns the current pair identity implied by the stored metadata, when a
/// credential is recorded.
pub(super) fn current_pair(store: &Store) -> Option<GrantPair> {
    match store {
        Store::Ready { metadata } => Some(GrantPair {
            access: metadata.generation.to_u128(),
            refresh: metadata.has_refresh.then(|| metadata.generation.to_u128()),
        }),
        Store::Refreshing(generation) | Store::NeedsDeviceFlow(generation) => Some(GrantPair {
            access: generation.to_u128(),
            refresh: Some(generation.to_u128()),
        }),
        Store::Empty => None,
    }
}
