//! Rejection reporting: retire exactly the generation an authenticated
//! rejection named, and ignore every other report.

use repovec_core::github_oauth::lifecycle::{
    CredentialGeneration,
    CredentialStatus,
    RejectionDecision,
    StoredIdentity,
    decide_rejection,
};

use super::{
    super::{
        events,
        session::{CommittedCredential, CredentialSession, LoadedCredential},
        witness::WitnessRegistry,
    },
    support::loaded_generation,
};

/// Reports a rejection of the given generation under the session lease.
///
/// A rejection retires only the generation it names. A report of another
/// generation, of an absent record, or of an already-retired record leaves the
/// store unchanged. Returns whether the stored credential was retired.
///
/// # Errors
///
/// Returns the store failure when the retirement cannot be committed.
pub fn report_rejection<St: CredentialSession>(
    session: &St,
    witnesses: &WitnessRegistry,
    reported: CredentialGeneration,
) -> Result<RejectionDecision, St::Error> {
    // The reporting process saw this generation rejected, so any witness it
    // held for it is no longer evidence of acceptance.
    witnesses.clear(reported);
    let loaded = session.load()?;
    let stored = match &loaded {
        LoadedCredential::Versioned {
            status, metadata, ..
        } => Some(StoredIdentity::new(*status, metadata.generation)),
        LoadedCredential::Legacy(_) | LoadedCredential::Missing => None,
    };
    match decide_rejection(stored, reported) {
        RejectionDecision::Retire => {
            if let LoadedCredential::Versioned {
                credential,
                metadata,
                ..
            } = &loaded
            {
                session.commit(&CommittedCredential {
                    status: CredentialStatus::NeedsDeviceFlow,
                    credential: credential.clone(),
                    metadata: metadata.clone(),
                })?;
            }
            events::token_rejected(reported);
            Ok(RejectionDecision::Retire)
        }
        RejectionDecision::Superseded => {
            events::token_rejection_stale(reported, loaded_generation(&loaded));
            Ok(RejectionDecision::Superseded)
        }
        RejectionDecision::AlreadyRetired => Ok(RejectionDecision::AlreadyRetired),
    }
}

/// Emits the unrecorded-rejection event when a report could not take the lease.
pub fn rejection_unrecorded(reported: CredentialGeneration) {
    events::token_rejection_unrecorded(reported);
}
