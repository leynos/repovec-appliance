//! Application ports and the inbound MCP protocol adapter for `repovec-mcpd`.
//!
//! The daemon serves Model Context Protocol (MCP) requests over the Streamable
//! HTTP transport defined by revision 2026-07-28, answering earlier Streamable
//! HTTP revisions through `initialize` without protocol sessions. ADR 0003
//! records the transport decision.
//!
//! The crate is arranged around two boundaries:
//!
//! - [`application`] owns the ports the transport delegates to and the vocabulary those ports use.
//!   HTTP, Tower, and Axum types do not appear there; RMCP's protocol model is the shared MCP
//!   vocabulary ADR 0003 permits.
//! - [`server`] is the inbound protocol adapter. It implements RMCP's `ServerHandler` over a
//!   [`application::ToolBackend`], advertises tools only, and reads the caller that admission
//!   placed on the request.
//!
//! The shipped composition is fail-closed. [`application::ClosedAdmission`]
//! refuses every request as unavailable until authentication, Origin policy,
//! and a real backend are wired by their owning roadmap items.

pub mod application;
pub mod composition;
pub mod server;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod transport;
