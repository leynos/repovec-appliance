//! Unit tests for the lifecycle operation's order of checks and recovery.
//!
//! Submodules group operation, publication, cancellation, and budget cases.

pub(crate) use std::{
    cell::Cell,
    time::{Duration, Instant},
};

pub(crate) use monotony::MonotonicClock;
pub(crate) use repovec_core::github_oauth::{
    ClientId,
    lifecycle::{CredentialGeneration, CredentialStatus, UnixSeconds},
};

pub(crate) use super::{
    EnsureMode,
    LifecycleFailure,
    LifecycleRequest,
    LifecycleRuntime,
    WitnessRegistry,
    report_rejection,
    run_credential_lifecycle,
    run_credential_lifecycle_with_budget,
    session::{
        CommittedCredential,
        CredentialSession,
        HttpError,
        LoadedCredential,
        RefreshOutcome,
        ValidationOutcome,
    },
};
pub(crate) use crate::github_device_flow::DeviceLoginPrompt;

mod fakes;
mod harness;
pub(crate) use fakes::*;
pub(crate) use harness::*;

mod architecture_cases;
mod budget_cases;
mod cancellation_cases;
mod commit_cases;
mod commit_support;
mod emission_cases;
mod event_cases;
mod operation_cases;
mod publication_cases;
mod recovery_cases;
mod rejection_budget_cases;
mod rejection_cases;
mod shared_budget_cases;
mod storage_budget_cases;
