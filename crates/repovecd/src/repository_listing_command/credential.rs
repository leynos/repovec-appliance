//! Credential acquisition for one listing run.
//!
//! A run acquires exactly one credential before any request: either a
//! provisioned user credential obtained from the lifecycle operation, or an
//! already-issued installation token read from standard input. The kind is
//! chosen by the caller, never inferred from the token.
//!
//! Standard input is bounded. At most [`MAX_INSTALLATION_TOKEN_BYTES`] plus one
//! sentinel byte is read, one trailing line ending is removed, and the result
//! must be a header-safe bearer value. A literal token argument is not offered,
//! because a command line is visible to every process on the host.

use std::io::Read;

use camino::Utf8Path;
use repovec_core::{
    github_oauth::lifecycle::CredentialGeneration,
    repository_listing::RepositoryListingError,
};
use thiserror::Error;

use super::ListingMode;
use crate::github_repository_client::{GitHubCredential, InstallationAccessToken};
pub use crate::github_token_lifecycle::{IssuedUserToken, LifecycleCategory};

/// Largest installation token accepted from standard input, in bytes.
///
/// The limit keeps a scripted or mistaken input from being buffered without
/// bound. A token is far shorter in practice.
pub const MAX_INSTALLATION_TOKEN_BYTES: usize = 16 * 1024;

/// A credential that could not be acquired before any request was attempted.
///
/// Both variants carry sanitized text only: no token, no store path, and no
/// raw adapter error chain reaches the diagnostic. A user-store failure also
/// carries its bounded lifecycle category, so the diagnostic and the journal
/// distinguish "retry later" from "log in again".
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum CredentialError {
    /// The provisioned user credential could not be obtained.
    #[error("the provisioned user credential could not be loaded: {reason}")]
    UserStore {
        /// Stable reason reported by the credential store or operation.
        reason: String,
        /// Bounded lifecycle category the composition recorded.
        category: LifecycleCategory,
    },
    /// The installation token supplied on standard input was unusable.
    #[error("the installation token on standard input is unusable: {reason}")]
    StandardInput {
        /// Stable description of why the token was rejected.
        reason: &'static str,
    },
}

/// Obtains and reports on one provisioned user credential.
///
/// The composition root supplies the implementation, so the lifecycle
/// operation and its encrypted store stay composition-root concerns. The
/// listing command never reads the store itself.
///
/// Both methods are commands with external effects, not queries:
/// `run_credential_lifecycle` may hold the writer lease, validate over the
/// network, refresh, migrate or retire a durable record, or run one device
/// authorization; `report_rejection` may commit a retirement. The names state
/// those lifecycle side effects.
pub trait UserCredentialSource {
    /// Runs the user credential lifecycle below `root` until a token is usable.
    ///
    /// This command may take the writer lease, validate or refresh over the
    /// network, migrate a legacy record, invalidate a rejected generation,
    /// retire a record, or start one device authorization before returning.
    ///
    /// # Errors
    ///
    /// Returns [`CredentialError::UserStore`] with a stable reason and its
    /// bounded [`LifecycleCategory`] when no usable credential can be obtained.
    fn run_credential_lifecycle(&self, root: &Utf8Path)
    -> Result<IssuedUserToken, CredentialError>;

    /// Reports an authoritative rejection of the generation the run used.
    ///
    /// This is best-effort by design: the caller already has a failed listing
    /// to report, so a failure to record the rejection must not replace it.
    /// The returned error is therefore observed and logged, never propagated
    /// as a second failure.
    ///
    /// # Errors
    ///
    /// Returns the bounded lifecycle category when the retirement could not be
    /// recorded, so a caller can log an actionable reason instead of dropping
    /// it.
    fn report_rejection(
        &self,
        root: &Utf8Path,
        generation: CredentialGeneration,
    ) -> Result<(), LifecycleCategory>;
}

/// The credential one run acquired, with its generation when it has one.
pub(super) struct AcquiredCredential {
    /// Credential presented to the adapter.
    pub(super) credential: GitHubCredential,
    /// Generation to report on a rejection, for user credentials only.
    pub(super) generation: Option<CredentialGeneration>,
}

/// Obtains the credential the mode names through the lifecycle command.
///
/// The caller receives a typed value only after any lease, network exchange,
/// store write, or standard-input read has finished.
pub(super) fn obtain_run_credential(
    mode: &ListingMode,
    source: &dyn UserCredentialSource,
    stdin: &mut dyn Read,
) -> Result<AcquiredCredential, CredentialError> {
    match mode {
        ListingMode::UserStore { root } => {
            let issued = source.run_credential_lifecycle(root)?;
            Ok(AcquiredCredential {
                credential: GitHubCredential::User(issued.token),
                generation: Some(issued.generation),
            })
        }
        ListingMode::InstallationStdin => {
            read_installation_token(stdin).map(|token| AcquiredCredential {
                credential: GitHubCredential::Installation(token),
                generation: None,
            })
        }
    }
}

/// Reads one installation token from a bounded standard input.
pub(super) fn read_installation_token(
    stdin: &mut dyn Read,
) -> Result<InstallationAccessToken, CredentialError> {
    let bytes = read_bounded(stdin)?;
    let text = String::from_utf8(bytes).map_err(|_| invalid_stdin("not valid UTF-8"))?;
    InstallationAccessToken::new(strip_one_line_ending(&text)).map_err(|error| match error {
        RepositoryListingError::InvalidInput { reason, .. } => invalid_stdin(reason),
        _ => invalid_stdin("not a usable bearer value"),
    })
}

/// Reads at most the token limit plus one sentinel byte.
///
/// Reading the extra byte is what distinguishes "exactly at the limit" from
/// "over it" without buffering the rest of the input.
fn read_bounded(stdin: &mut dyn Read) -> Result<Vec<u8>, CredentialError> {
    let sentinel_limit = MAX_INSTALLATION_TOKEN_BYTES.saturating_add(1);
    let mut bytes = Vec::new();
    let mut limited = stdin.take(u64::try_from(sentinel_limit).unwrap_or(u64::MAX));
    limited
        .read_to_end(&mut bytes)
        .map_err(|_| invalid_stdin("could not be read"))?;
    if bytes.len() > MAX_INSTALLATION_TOKEN_BYTES {
        return Err(invalid_stdin("exceeds 16 KiB"));
    }
    Ok(bytes)
}

/// Removes at most one trailing line ending, leaving any other content intact.
fn strip_one_line_ending(text: &str) -> &str {
    text.strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text)
}

/// Builds a sanitized standard-input credential error.
const fn invalid_stdin(reason: &'static str) -> CredentialError {
    CredentialError::StandardInput { reason }
}
