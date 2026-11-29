//! Router assembly and the pre-body admission middleware.

use std::sync::Arc;

use axum::{
    Router,
    extract::{Request, State},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig,
    StreamableHttpService,
    session::never::NeverSessionManager,
};

use super::ServeSettings;
use crate::{
    application::{Admission, Denial, RequestHead, ToolBackend},
    server::McpServerHandler,
};

/// Cancels the MCP service and every stream it owns.
///
/// The service's token type comes from RMCP's public configuration. Boxing the
/// cancel operation keeps that foreign type out of this module's signatures
/// without adding a direct `tokio-util` dependency.
pub(super) type CancelService = Box<dyn Fn() + Send + Sync>;

/// Builds the MCP router and a handle that cancels its open streams.
///
/// The router has one exact `/mcp` route. Admission runs as a route layer, so
/// it sees every method that reaches `/mcp` before RMCP does. Subpaths and
/// every other path fall through to the router's 404.
pub(super) fn build_router<B, A>(
    backend: B,
    admission: Arc<A>,
    settings: &ServeSettings,
) -> (Router, CancelService)
where
    B: ToolBackend + Clone + 'static,
    A: Admission + 'static,
{
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_sse_keep_alive(None)
        .with_max_request_body_bytes(settings.max_request_body_bytes())
        .with_allowed_hosts(settings.allowed_hosts().iter().cloned());
    let cancellation = config.cancellation_token.clone();
    let cancel: CancelService = Box::new(move || cancellation.cancel());
    let service: StreamableHttpService<McpServerHandler<B>, NeverSessionManager> =
        StreamableHttpService::new(
            move || Ok(McpServerHandler::new(backend.clone())),
            Arc::new(NeverSessionManager::default()),
            config,
        );
    let router = Router::new()
        .route_service("/mcp", service)
        .route_layer(middleware::from_fn_with_state(admission, admit::<A>));
    (router, cancel)
}

/// Admission middleware: refuses a request before its body is read.
///
/// An admitted caller is inserted into the request extensions, where RMCP
/// moves it into the protocol request context for the handler to read.
#[tracing::instrument(
    skip(admission, request, next),
    fields(method = %request.method(), path = %request.uri().path())
)]
async fn admit<A: Admission>(
    State(admission): State<Arc<A>>,
    mut request: Request,
    next: Next,
) -> Response {
    let head = request_head(&request);
    match admission.admit(&head) {
        Ok(caller) => {
            tracing::debug!(
                method = head.method(),
                path = head.path(),
                "admitted an MCP request"
            );
            request.extensions_mut().insert(caller);
            next.run(request).await
        }
        Err(denial) => denial_response(denial),
    }
}

/// Builds the application-owned view of a request head.
fn request_head(request: &Request) -> RequestHead {
    let headers = request
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|text| (name.as_str().to_owned(), text.to_owned()))
        })
        .collect();
    RequestHead::new(request.method().as_str(), request.uri().path(), headers)
}

/// Maps an admission denial to its HTTP status.
fn denial_response(denial: Denial) -> Response {
    let status = match denial {
        Denial::Unauthorized => axum::http::StatusCode::UNAUTHORIZED,
        Denial::Forbidden => axum::http::StatusCode::FORBIDDEN,
        Denial::Unavailable => axum::http::StatusCode::SERVICE_UNAVAILABLE,
    };
    tracing::info!(
        event = "mcp_admission_denied",
        status = status.as_u16(),
        error_category = denial.category(),
        "admission denied an MCP request"
    );
    (status, denial.category()).into_response()
}
