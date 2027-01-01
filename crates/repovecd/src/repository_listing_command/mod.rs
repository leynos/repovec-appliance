//! One-shot composition of a GitHub repository listing run.
//!
//! The listing port and its adapter know nothing about where a credential comes
//! from or where observations go. This module supplies that composition: it
//! acquires exactly one credential, drives one completed traversal, writes one
//! `owner/name` line per observation only after the traversal succeeded, and
//! turns a failure into a sanitized diagnostic and a non-zero exit code.
//!
//! Everything crossing the boundary is injected. Credential loading, the API
//! origin, standard input, standard output, and standard error arrive from the
//! caller, so the runnable example and the offline end-to-end tests execute the
//! same composition without either reaching GitHub or mutating the process
//! environment.
//!
//! The [`cli`] submodule owns the operator command line: it parses the small
//! argument vector, prints the usage text, and maps every outcome to a
//! documented exit status. The runnable example supplies only the process
//! boundary to it, so the command-line behaviour is tested in-process.
//!
//! # Examples
//!
//! ```
//! use std::io::Cursor;
//!
//! use repovecd::{
//!     github_repository_client::{GitHubApiEndpoint, ListingLimits},
//!     repository_listing_command::{
//!         CredentialError,
//!         IssuedUserToken,
//!         LifecycleCategory,
//!         ListingMode,
//!         ListingRun,
//!         UserCredentialSource,
//!         run_listing,
//!     },
//! };
//!
//! struct NoUserStore;
//!
//! impl UserCredentialSource for NoUserStore {
//!     fn run_credential_lifecycle(
//!         &self,
//!         _root: &camino::Utf8Path,
//!     ) -> Result<IssuedUserToken, CredentialError> {
//!         Err(CredentialError::UserStore {
//!             reason: "not configured in this example".to_owned(),
//!             category: LifecycleCategory::ReauthenticationRequired,
//!         })
//!     }
//!
//!     fn report_rejection(
//!         &self,
//!         _root: &camino::Utf8Path,
//!         _generation: repovec_core::github_oauth::lifecycle::CredentialGeneration,
//!     ) -> Result<(), LifecycleCategory> {
//!         Ok(())
//!     }
//! }
//!
//! let mut stdin = Cursor::new(Vec::new());
//! let mut stdout = Vec::new();
//! let mut stderr = Vec::new();
//! let mut run = ListingRun {
//!     mode: ListingMode::InstallationStdin,
//!     endpoint: GitHubApiEndpoint::github(),
//!     limits: ListingLimits::defaults(),
//!     credential_source: &NoUserStore,
//!     stdin: &mut stdin,
//!     stdout: &mut stdout,
//!     stderr: &mut stderr,
//! };
//!
//! // An empty standard input is rejected before any request is attempted.
//! let status = run_listing(&mut run);
//!
//! assert_eq!(status.code(), 3);
//! assert!(stdout.is_empty());
//! ```

pub mod cli;
mod credential;
mod output;
mod production;
mod run;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_budget;
#[cfg(test)]
mod tests_seams;

use std::io::{Read, Write};

use camino::Utf8PathBuf;
pub use credential::{
    CredentialError,
    IssuedUserToken,
    LifecycleCategory,
    MAX_INSTALLATION_TOKEN_BYTES,
    UserCredentialSource,
};
pub use production::{EncryptedUserTokens, UserTokenAdapters, configured_client_id};
use repovec_core::repository_listing::RepositoryListingError;
pub use run::run_listing;

use crate::github_repository_client::{GitHubApiEndpoint, ListingLimits};
pub use crate::github_rest::credential::PrincipalKind;

/// Where one listing run acquires its single credential.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ListingMode {
    /// Obtain the stored user credential below this directory through the
    /// lifecycle operation.
    ///
    /// This is a command, not a read: the operation may take the writer lease,
    /// refresh over the network, validate once against GitHub, migrate a legacy
    /// record, or retire a rejected generation in the encrypted store before it
    /// returns a usable token. A run that presents a rejected token also
    /// reports the rejection, which retires it.
    UserStore {
        /// Directory the encrypted credential is read and written under.
        root: Utf8PathBuf,
    },
    /// Read an already-issued installation token from standard input.
    InstallationStdin,
}

impl ListingMode {
    /// Returns the principal kind this mode authenticates as.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovecd::repository_listing_command::{ListingMode, PrincipalKind};
    ///
    /// assert_eq!(
    ///     ListingMode::InstallationStdin.principal(),
    ///     PrincipalKind::Installation,
    /// );
    /// ```
    #[must_use]
    pub const fn principal(&self) -> PrincipalKind {
        match self {
            Self::UserStore { .. } => PrincipalKind::User,
            Self::InstallationStdin => PrincipalKind::Installation,
        }
    }
}

/// Everything one listing run needs from its composition root.
///
/// The streams are trait objects so a caller can pass the process streams, an
/// in-memory buffer, or a writer that fails on demand.
pub struct ListingRun<'a> {
    /// Credential source the run acquires before any request.
    pub mode: ListingMode,
    /// API origin the listing requests.
    pub endpoint: GitHubApiEndpoint,
    /// Budgets bounding the traversal.
    pub limits: ListingLimits,
    /// Obtains and reports on a provisioned user credential when the mode
    /// names one.
    pub credential_source: &'a dyn UserCredentialSource,
    /// Standard input the installation mode reads its token from.
    pub stdin: &'a mut dyn Read,
    /// Stream that receives one `owner/name` line per observation.
    pub stdout: &'a mut dyn Write,
    /// Stream that receives a sanitized diagnostic on failure.
    pub stderr: &'a mut dyn Write,
}

/// The outcome of one listing run, carrying the process exit code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunStatus {
    /// The traversal completed and every observation was written.
    Success,
    /// No credential could be acquired, so no request was attempted.
    CredentialFailure,
    /// The traversal failed, or the adapter rejected its configuration.
    ListingFailure,
    /// Writing observations failed; stdout may hold a partial prefix.
    OutputFailure,
    /// Writing a diagnostic failed, so the failure was reported only by status.
    DiagnosticFailure,
}

impl RunStatus {
    /// Returns whether the run completed and wrote every observation.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovecd::repository_listing_command::RunStatus;
    ///
    /// assert!(RunStatus::Success.is_success());
    /// assert!(!RunStatus::ListingFailure.is_success());
    /// ```
    #[must_use]
    pub const fn is_success(self) -> bool { matches!(self, Self::Success) }

    /// Returns the process exit code this status maps to.
    ///
    /// Exit code 2 is reserved for a usage error, which
    /// [`cli::run`] decides before it composes a run.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovecd::repository_listing_command::RunStatus;
    ///
    /// assert_eq!(RunStatus::Success.code(), 0);
    /// assert_eq!(RunStatus::ListingFailure.code(), 4);
    /// ```
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::CredentialFailure => 3,
            Self::ListingFailure => 4,
            Self::OutputFailure => 5,
            Self::DiagnosticFailure => 6,
        }
    }
}

/// Why a run did not produce observations.
enum RunFailure {
    /// No credential could be acquired.
    Credential(CredentialError),
    /// The adapter rejected its configuration or the traversal failed.
    Listing(RepositoryListingError),
}

impl RunFailure {
    /// Returns the run status this failure is reported as.
    const fn status(&self) -> RunStatus {
        match self {
            Self::Credential(_) => RunStatus::CredentialFailure,
            Self::Listing(_) => RunStatus::ListingFailure,
        }
    }

    /// Returns the stable category recorded for this failure.
    ///
    /// A credential failure names the lifecycle category it observed, so a
    /// journal reader can tell a transient retry from a required login without
    /// reading source. An installation-input failure is its own category,
    /// because it never reaches the lifecycle operation.
    const fn category(&self) -> &'static str {
        match self {
            Self::Credential(CredentialError::UserStore { category, .. }) => category.as_str(),
            Self::Credential(CredentialError::StandardInput { .. }) => "credential_input",
            Self::Listing(error) => error.category(),
        }
    }
}
