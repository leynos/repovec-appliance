//! Composition root: startup handoff and the closed shipping composition.
//!
//! The daemon runs its synchronous startup checks before it constructs the
//! serving runtime. That order is the startup contract this module preserves:
//! a failed check starts no listener.
//!
//! The shipping composition is closed. It supplies [`ClosedAdmission`] and a
//! backend that always reports unavailability, and there is no configuration
//! that opens the endpoint. Authentication, Origin policy, and the grepai
//! backend arrive with their own roadmap items.

use std::{
    future::Future,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::{
    application::{BackendError, Caller, ClosedAdmission, ToolBackend},
    transport::{Endpoint, ServeError, ServeSettings, serve},
};

#[cfg(test)]
mod tests;

/// Runs startup checks, then the serving runtime.
///
/// Both stages report a process exit status on failure. The runtime closure is
/// called only when startup succeeds, which is the property the composition
/// test pins.
///
/// # Examples
///
/// ```
/// use repovec_mcpd::composition::run_daemon;
///
/// let result = run_daemon(|| Ok(()), || Err(3));
/// assert_eq!(result, Err(3));
/// ```
///
/// # Errors
///
/// Returns the exit status from the failed startup check or serving runtime.
pub fn run_daemon<S, R>(startup: S, serve_runtime: R) -> Result<(), i32>
where
    S: FnOnce() -> Result<(), i32>,
    R: FnOnce() -> Result<(), i32>,
{
    startup()?;
    serve_runtime()
}

/// Serves the shipped composition until shutdown.
///
/// The composition refuses every request with 503 before reading a body. It is
/// public so the production gate can be exercised over a loopback socket.
///
/// # Errors
///
/// Returns [`ServeError`] when the listener cannot bind or serving fails.
///
/// # Examples
///
/// ```no_run
/// use repovec_mcpd::{composition::serve_closed, transport::ServeSettings};
///
/// # async fn example() -> Result<(), repovec_mcpd::transport::ServeError> {
/// serve_closed(ServeSettings::ephemeral(), async {}, |_address| {}).await
/// # }
/// ```
pub async fn serve_closed<F, R>(
    settings: ServeSettings,
    shutdown: F,
    ready: R,
) -> Result<(), ServeError>
where
    F: Future<Output = ()> + Send + 'static,
    R: FnOnce(SocketAddr),
{
    serve(
        Endpoint::new(ClosedBackend::default(), ClosedAdmission),
        settings,
        shutdown,
        ready,
    )
    .await
}

/// Builds the serving runtime and runs the closed production composition.
///
/// Called only after the synchronous startup checks have passed.
///
/// # Errors
///
/// Returns the process exit status when the runtime cannot be built or the
/// endpoint fails.
pub fn serve_production() -> Result<(), i32> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            tracing::error!(%error, "failed to build the serving runtime");
            1
        })?;
    runtime.block_on(async {
        serving_exit_status(
            serve_closed(
                ServeSettings::appliance_defaults(),
                shutdown_signal(),
                |address| {
                    tracing::info!(
                        %address,
                        "repovec-mcpd is serving the closed MCP composition"
                    );
                },
            )
            .await,
        )
    })
}

/// Maps a serving failure to the process exit status.
fn serving_exit_status(result: Result<(), ServeError>) -> Result<(), i32> {
    result.map_err(|error| {
        tracing::error!(%error, "MCP endpoint failed");
        1
    })
}

/// Resolves when the process receives an interrupt or termination signal.
async fn shutdown_signal() {
    tokio::select! {
        () = interrupt() => {}
        () = terminate() => {}
    }
}

/// Resolves on SIGINT.
async fn interrupt() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::warn!(%error, "failed to listen for SIGINT");
        std::future::pending::<()>().await;
    }
}

/// Resolves on SIGTERM.
#[cfg(unix)]
async fn terminate() {
    let registration = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate());
    match registration {
        Ok(mut received) => {
            received.recv().await;
        }
        Err(error) => {
            tracing::warn!(%error, "failed to listen for SIGTERM");
            std::future::pending::<()>().await;
        }
    }
}

/// Resolves never on platforms without SIGTERM.
#[cfg(not(unix))]
async fn terminate() { std::future::pending::<()>().await; }

/// The shipped backend: refuses every catalogue and call request.
///
/// The closed admission policy prevents the handler from being reached. This
/// backend is the second line of defence, so a future composition mistake
/// still cannot fabricate a result.
#[derive(Clone, Debug, Default)]
pub struct ClosedBackend {
    /// Counts attempted calls when a test observes the closed composition.
    calls: Option<Arc<AtomicUsize>>,
}

impl ClosedBackend {
    /// Builds a backend whose attempted calls increment the given counter.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub const fn observed(calls: Arc<AtomicUsize>) -> Self { Self { calls: Some(calls) } }

    /// Records one attempted call, when a counter is attached.
    fn record_attempt(&self) {
        if let Some(calls) = &self.calls {
            calls.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl ToolBackend for ClosedBackend {
    fn catalogue(
        &self,
        _caller: &Caller,
    ) -> impl Future<Output = Result<Vec<rmcp::model::Tool>, BackendError>> + Send {
        self.record_attempt();
        std::future::ready(Err(BackendError::Unavailable))
    }

    fn call(
        &self,
        _caller: &Caller,
        _call: rmcp::model::CallToolRequestParams,
        _context: crate::application::CallContext,
    ) -> impl Future<Output = Result<rmcp::model::CallToolResult, BackendError>> + Send {
        self.record_attempt();
        std::future::ready(Err(BackendError::Unavailable))
    }
}
