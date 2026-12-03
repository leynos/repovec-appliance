//! Inbound MCP protocol adapter.
//!
//! This module translates RMCP's [`ServerHandler`] calls into the application
//! ports. It is adapter code: RMCP and HTTP extension types stay here, and the
//! [`crate::application`] modules never see them.
//!
//! The handler advertises tools only. It reads the [`Caller`] that admission
//! placed on the HTTP request, so a request that bypasses admission is refused
//! rather than served without an owner.

use std::{borrow::Cow, future::Future, pin::Pin, sync::Arc};

use axum::http::request::Parts;
use rmcp::{
    ErrorData as McpError,
    Peer,
    RoleServer,
    ServerHandler,
    model::{
        CallToolRequestParams,
        CallToolResponse,
        CallToolResult,
        ContentBlock,
        Extensions,
        Implementation,
        ListToolsResult,
        PaginatedRequestParams,
        ProgressNotificationParam,
        ProgressToken,
        ProtocolVersion,
        ServerCapabilities,
        ServerConfig,
    },
    service::{RequestContext, ServiceError},
};
use tokio::{sync::watch, task::JoinHandle};

use crate::application::{
    BackendError,
    CallContext,
    Caller,
    Cancellation,
    ProgressFuture,
    ProgressSink,
    ProgressUpdate,
    ToolBackend,
};

/// The MCP revisions this server offers.
///
/// Revision 2026-07-28 is the stateless foundation. The earlier Streamable
/// HTTP revisions from 2025-03-26 to 2025-11-25 are served through
/// `initialize` without sessions. The deprecated 2024-11-05 HTTP+SSE transport
/// is not offered; an `initialize` naming it is answered with the newest
/// supported handshake version, as MCP's negotiation rule requires.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[ProtocolVersion] = &[
    ProtocolVersion::V_2025_03_26,
    ProtocolVersion::V_2025_06_18,
    ProtocolVersion::V_2025_11_25,
    ProtocolVersion::V_2026_07_28,
];

/// The RMCP server handler over a [`ToolBackend`].
///
/// # Examples
///
/// ```
/// use repovec_mcpd::{server::McpServerHandler, testing::FakeBackend};
///
/// let handler = McpServerHandler::new(FakeBackend::new());
/// assert!(handler.backend().calls().is_empty());
/// ```
pub struct McpServerHandler<B> {
    /// The backend every protocol request delegates to.
    backend: B,
}

impl<B> McpServerHandler<B> {
    /// Creates a handler over the backend.
    #[must_use]
    pub const fn new(backend: B) -> Self { Self { backend } }

    /// Returns the backend.
    #[must_use]
    pub const fn backend(&self) -> &B { &self.backend }
}

impl<B: ToolBackend + 'static> ServerHandler for McpServerHandler<B> {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
        )
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(SUPPORTED_PROTOCOL_VERSIONS)
    }

    #[tracing::instrument(skip(self, _request, context), fields(protocol_version = ?context.protocol_version()))]
    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let caller = admitted_caller(&context.extensions)?;
        list_tools_for(&self.backend, &caller).await
    }

    #[tracing::instrument(skip(self, request, context))]
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let caller = admitted_caller(&context.extensions)?;
        let (bridge, call_context) = request_call_context(&context);
        let outcome = call_tool_for(&self.backend, &caller, request, call_context).await;
        bridge.abort();
        outcome
    }
}

/// Returns the caller admission inserted, or a protocol error when absent.
fn admitted_caller(extensions: &Extensions) -> Result<Caller, McpError> {
    extensions
        .get::<Parts>()
        .and_then(|parts| parts.extensions.get::<Caller>())
        .cloned()
        .ok_or_else(|| {
            tracing::warn!("rejected MCP request without an admitted caller");
            McpError::internal_error("request was not admitted", None)
        })
}

/// Builds the list-tools response from the backend.
async fn list_tools_for<B: ToolBackend>(
    backend: &B,
    caller: &Caller,
) -> Result<ListToolsResult, McpError> {
    let tools = backend
        .catalogue(caller)
        .await
        .map_err(|error| protocol_error(&error))?;
    tracing::debug!(tool_count = tools.len(), "served the tool catalogue");
    Ok(ListToolsResult::with_all_items(tools))
}

/// Builds the call-tool response from the backend.
async fn call_tool_for<B: ToolBackend>(
    backend: &B,
    caller: &Caller,
    request: CallToolRequestParams,
    context: CallContext,
) -> Result<CallToolResponse, McpError> {
    match backend.call(caller, request, context).await {
        Ok(result) => {
            tracing::debug!("served a tool call");
            Ok(result.into())
        }
        Err(error) => tool_error(error),
    }
}

/// Maps a backend failure to a protocol error or a caller-visible tool error.
///
/// An invalid request is the caller's to correct, so it becomes a normal tool
/// error result whose message the caller's client renders. An operational
/// failure becomes a JSON-RPC internal error. Neither path fabricates success.
fn tool_error(error: BackendError) -> Result<CallToolResponse, McpError> {
    match error {
        BackendError::InvalidRequest { reason } => {
            Ok(CallToolResult::error(vec![ContentBlock::text(reason)]).into())
        }
        other => Err(protocol_error(&other)),
    }
}

/// Logs a backend failure and converts it to a JSON-RPC internal error.
fn protocol_error(error: &BackendError) -> McpError {
    tracing::warn!(error_category = error.category(), "tool backend failure");
    McpError::internal_error(error.to_string(), None)
}

/// Builds the per-call context and the task that signals its cancellation.
///
/// The returned handle must be aborted once the backend call finishes. If the
/// handler future is dropped first, the request's own cancellation token fires
/// and the task exits on its own.
fn request_call_context(context: &RequestContext<RoleServer>) -> (JoinHandle<()>, CallContext) {
    let (sender, receiver) = watch::channel(false);
    let token = context.ct.clone();
    let bridge = tokio::spawn(forward_cancellation(token.cancelled_owned(), sender));
    let progress = Arc::new(PeerProgressSink {
        notifier: Arc::new(PeerNotifier {
            peer: context.peer.clone(),
        }),
        token: context.meta.get_progress_token(),
    });
    let call_context = CallContext::new(Cancellation::new(receiver), progress);
    (bridge, call_context)
}

/// Logs a progress-delivery failure without its transport error text.
///
/// RMCP's transport error can carry arbitrary text, so only the stable
/// category is recorded.
fn log_progress_failure(_error: &ServiceError) {
    tracing::warn!(
        error_category = "progress_delivery",
        "failed to deliver a progress notification"
    );
}

/// Forwards a request's cancellation to the application context.
///
/// Both outcomes are logged at debug: a delivered cancellation and one whose
/// request had already ended. The distinction tells an operator whether the
/// backend could observe the cancellation.
async fn forward_cancellation<F>(cancelled: F, sender: watch::Sender<bool>)
where
    F: Future<Output = ()>,
{
    cancelled.await;
    if sender.send(true).is_err() {
        tracing::debug!(
            event = "mcp_cancellation_bridge_closed",
            cancelled = true,
            delivered = false,
            "the request context was already dropped when cancellation fired"
        );
    } else {
        tracing::debug!(
            event = "mcp_cancellation_propagated",
            cancelled = true,
            delivered = true,
            "request cancellation reached the backend context"
        );
    }
}

/// The future a progress notifier returns.
type NotifyFuture<'a> = Pin<Box<dyn Future<Output = Result<(), ServiceError>> + Send + 'a>>;

/// Sends one progress notification to the connected peer.
///
/// The seam lets the sink's failure branch be exercised without constructing
/// an RMCP peer whose channel has closed.
trait ProgressNotifier: Send + Sync {
    /// Sends one notification.
    fn notify(&self, notification: ProgressNotificationParam) -> NotifyFuture<'_>;
}

/// Sends progress notifications through the RMCP peer.
struct PeerNotifier {
    /// The peer connected to this request's client.
    peer: Peer<RoleServer>,
}

impl ProgressNotifier for PeerNotifier {
    fn notify(&self, notification: ProgressNotificationParam) -> NotifyFuture<'_> {
        Box::pin(self.peer.notify_progress(notification))
    }
}

/// Forwards application progress updates through the RMCP peer.
struct PeerProgressSink {
    /// The peer notifier for this request.
    notifier: Arc<dyn ProgressNotifier>,
    /// The progress token the request supplied, if any.
    token: Option<ProgressToken>,
}

impl ProgressSink for PeerProgressSink {
    fn report(&self, update: ProgressUpdate) -> ProgressFuture<'_> {
        Box::pin(async move {
            let Some(token) = self.token.clone() else {
                tracing::debug!(
                    event = "mcp_progress_dropped",
                    has_token = false,
                    "the request supplied no progress token"
                );
                return Ok(());
            };
            let ProgressUpdate {
                completed,
                total: total_units,
                message: note,
            } = update;
            let mut notification = ProgressNotificationParam::new(token, f64::from(completed));
            if let Some(total) = total_units {
                notification = notification.with_total(f64::from(total));
            }
            if let Some(message) = note {
                notification = notification.with_message(message);
            }
            self.notifier.notify(notification).await.map_err(|error| {
                log_progress_failure(&error);
                BackendError::Internal
            })
        })
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_context;
