//! Loopback test harness for the `repovec-mcpd` Streamable HTTP endpoint.
//!
//! The harness starts the real `serve` function on an ephemeral loopback port
//! with an injected admission policy and backend. Requests use `reqwest`, not
//! RMCP's client, so a defect shared by an RMCP client and server cannot cancel
//! itself out.
//!
//! Every fallible setup or wire operation returns [`HarnessError`] so a test
//! can propagate the failure with `?`. The harness never panics on a failed
//! connection, a timed-out readiness signal, or an unparsable response.
//!
//! The crate is a normal library rather than a per-target module tree: every
//! integration-test binary uses a different subset of the helpers, and a
//! public library keeps unused helpers visible instead of hiding them behind a
//! module-wide dead-code suppression.

pub mod partition_support;
pub mod raw;
pub mod requests;
mod server;
pub mod wire;

pub use server::{
    HarnessError,
    HarnessResult,
    TestServer,
    content_type,
    has_session_header,
    wait_for_cancellation,
};
pub use wire::{at, report_ready, wait_for_shutdown};
