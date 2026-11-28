//! The tool backend port and its semantic failure type.

use std::future::Future;

use rmcp::model::{CallToolRequestParams, CallToolResult, Tool};
use thiserror::Error;

use super::{CallContext, Caller};

/// Supplies the tool catalogue and executes tool calls for one caller.
///
/// Implementations are adapters, such as the grepai bridge of roadmap item
/// 4.2, or test fakes. Every method receives the [`Caller`] admission
/// produced, so an implementation can authorize its work rather than trusting
/// caller-supplied arguments.
///
/// The trait is used through a generic parameter, not a trait object: its async
/// methods are not dyn-compatible, and RMCP's `StreamableHttpService` is
/// generic over its handler.
pub trait ToolBackend: Send + Sync {
    /// Returns the tools this caller may see.
    ///
    /// # Errors
    ///
    /// Returns [`BackendError`] when the catalogue cannot be produced.
    fn catalogue(
        &self,
        caller: &Caller,
    ) -> impl Future<Output = Result<Vec<Tool>, BackendError>> + Send;

    /// Executes one tool call on behalf of this caller.
    ///
    /// # Errors
    ///
    /// Returns [`BackendError`] when the call fails. A failure never becomes a
    /// successful result; the protocol adapter maps it to a JSON-RPC error or
    /// a caller-visible tool error.
    fn call(
        &self,
        caller: &Caller,
        call: CallToolRequestParams,
        context: CallContext,
    ) -> impl Future<Output = Result<CallToolResult, BackendError>> + Send;
}

/// A semantic failure from the tool backend.
///
/// The variants distinguish a caller-correctable request failure from an
/// operational failure, because the protocol adapter reports them differently.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum BackendError {
    /// The backend cannot serve requests right now.
    #[error("the tool backend is unavailable")]
    Unavailable,
    /// The caller's request is invalid and the caller can correct it.
    #[error("invalid tool request: {reason}")]
    InvalidRequest {
        /// Why the request is invalid.
        ///
        /// This text reaches the caller, so it must not contain secrets or
        /// unbounded server state.
        reason: String,
    },
    /// The backend failed while serving a valid request.
    #[error("the tool backend failed")]
    Internal,
}

impl BackendError {
    /// Returns a stable category for logs and metrics.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_mcpd::application::BackendError;
    ///
    /// assert_eq!(BackendError::Unavailable.category(), "unavailable");
    /// assert_eq!(BackendError::Internal.category(), "internal");
    /// ```
    #[must_use]
    pub const fn category(&self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::InvalidRequest { .. } => "invalid_request",
            Self::Internal => "internal",
        }
    }
}
