//! Public request, mode, result, and runtime types for the lifecycle operation.
//!
//! They group the inputs and injected adapters one invocation needs.

use monotony::MonotonicClock;
use repovec_core::github_oauth::{
    AccessToken,
    ClientId,
    lifecycle::{CredentialGeneration, GenerationSource, Prompting, WallClock},
};

use super::super::{session::Cancellation, witness::WitnessRegistry};
use crate::github_device_flow::DeviceLoginPrompt;

/// One request to obtain a usable stored user credential.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LifecycleRequest {
    /// GitHub OAuth client identifier. A refresh exchange or a device
    /// authorization requires it; without one, an expired credential reports
    /// reauthentication required instead.
    pub client_id: Option<ClientId>,
    /// Requested scopes, used only when the device flow must run.
    pub scopes: Vec<String>,
}

/// Whether the invocation may present the device-login prompt.
pub enum EnsureMode<'a> {
    /// Present the prompt through this callback, then run one device flow.
    Interactive(&'a dyn Fn(&DeviceLoginPrompt)),
    /// Never prompt; report reauthentication required instead.
    NonInteractive,
}

impl EnsureMode<'_> {
    /// Returns the prompting permission the pure policy receives.
    pub(super) const fn prompting(&self) -> Prompting {
        match self {
            Self::Interactive(_) => Prompting::Interactive,
            Self::NonInteractive => Prompting::NonInteractive,
        }
    }
}

/// A released user credential and its generation.
#[derive(Clone, Eq, PartialEq)]
pub struct IssuedUserToken {
    /// Secret access token for the caller's operation.
    pub token: AccessToken,
    /// Generation to quote when reporting a rejection.
    pub generation: CredentialGeneration,
}

impl std::fmt::Debug for IssuedUserToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IssuedUserToken")
            .field("token", &"REDACTED")
            .field("generation", &self.generation)
            .finish()
    }
}

/// Injected adapters for one lifecycle invocation.
pub struct LifecycleRuntime<'a, H, A, S> {
    /// HTTP boundary for refresh and validation.
    pub http: &'a H,
    /// Device-flow adapter used only for the one fallback authorization.
    pub device_api: &'a A,
    /// Sleeper used between device-flow polls.
    pub sleeper: &'a S,
    /// Monotonic clock for the operation budget.
    pub clock: &'a dyn MonotonicClock,
    /// Wall clock for conservative issuance and deadline evidence.
    pub wall: &'a dyn WallClock,
    /// Random source for committed generations.
    pub generations: &'a dyn GenerationSource,
    /// In-process witness registry.
    pub witnesses: &'a WitnessRegistry,
    /// Cancellation signal checked between steps.
    pub cancellation: &'a dyn Cancellation,
}
