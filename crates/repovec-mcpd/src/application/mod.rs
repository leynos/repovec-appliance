//! Application ports and vocabulary for the MCP endpoint.
//!
//! A port is a trait owned here and implemented by an adapter or a test fake.
//! The transport adapter in [`crate::server`] depends on these traits; it never
//! depends on a concrete backend.
//!
//! HTTP, Tower, and Axum types stay out of this module. RMCP's protocol model
//! types are the shared MCP vocabulary and may cross the boundary, as ADR 0003
//! permits.
//!
//! - [`Admission`] decides, before a request body is read, whether a request may proceed and on
//!   whose behalf.
//! - [`ToolBackend`] supplies the tool catalogue and executes tool calls for the admitted caller.
//! - [`Caller`] is the opaque identity admission produces; every backend call receives it so item
//!   4.2.2 can authorize tool arguments.
//! - [`CallContext`] carries the request's cancellation signal and progress sink, so item 4.1.2 can
//!   propagate cancellation without changing the port.

mod admission;
mod backend;
mod caller;
mod context;
mod request_head;

pub use admission::{Admission, ClosedAdmission, Denial};
pub use backend::{BackendError, ToolBackend};
pub use caller::Caller;
pub use context::{CallContext, Cancellation, ProgressFuture, ProgressSink, ProgressUpdate};
pub use request_head::RequestHead;
