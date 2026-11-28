//! Inbound Streamable HTTP transport for the MCP endpoint.
//!
//! The transport owns the Axum router, the admission middleware that runs
//! before any request body is read, the RMCP Streamable HTTP service, and the
//! loopback listener. Application ports stay free of HTTP, Tower, and Axum
//! types; this module is where those types live.
//!
//! One `/mcp` route answers POST. GET and DELETE are refused by RMCP with 405;
//! no second route or standalone stream exists.

mod router;
mod serve;

pub use serve::{Endpoint, ServeError, ServeSettings, serve};
