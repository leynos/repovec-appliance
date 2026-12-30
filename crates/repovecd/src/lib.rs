//! Runtime adapters for the repovec control-plane daemon.
//!
//! This crate owns side-effecting runtime code for `repovecd`: HTTP clients,
//! filesystem access, command execution, and application orchestration. Pure
//! domain validation and policy stay in `repovec-core`; I/O enters through
//! small call-boundary adapters here.
//!
//! The `github_oauth_client` module implements the blocking HTTP client for
//! GitHub-compatible OAuth device-flow and refresh endpoints. The
//! `github_token_store` module persists versioned encrypted credential records
//! through the `systemd-creds` boundary and owns the exclusive writer lease.
//! The `github_device_flow` module runs the RFC 8628 flow until a credential is
//! stored or a terminal outcome is reached. The `github_token_lifecycle`
//! module is the one serialized credential source: it evaluates the pure policy
//! from `repovec_core`, refreshes or reauthorizes once, and reports rejections
//! against the generation they name. Intended consumers are `repovecd::main`,
//! runnable examples, and integration tests that need the daemon's runtime
//! boundary without duplicating adapter code.

pub mod github_device_flow;
pub mod github_oauth_client;
pub mod github_repository_client;
mod github_rest;
pub mod github_token_lifecycle;
pub mod github_token_store;
pub mod repository_listing_command;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

#[cfg(test)]
mod tracing_test;
