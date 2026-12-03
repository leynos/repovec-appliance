//! Listener settings and the serving loop.

use std::{future::Future, net::SocketAddr, sync::Arc};

use thiserror::Error;
use tokio::net::TcpListener;

use super::router::build_router;
use crate::application::{Admission, ToolBackend};

/// Settings for the MCP listener.
///
/// The defaults are the appliance values: loopback on port 8080 with a 1 MiB
/// POST body limit. Request deadlines and concurrency limits belong to roadmap
/// item 4.1.2 and are not settings here.
///
/// # Examples
///
/// ```
/// use repovec_mcpd::transport::ServeSettings;
///
/// let settings = ServeSettings::ephemeral();
/// assert_eq!(settings.bind_address().port(), 0);
/// assert_eq!(settings.max_request_body_bytes(), 1024 * 1024);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServeSettings {
    /// Address the listener binds.
    bind_address: SocketAddr,
    /// Maximum POST body size RMCP accepts.
    max_request_body_bytes: usize,
    /// Host authorities RMCP accepts.
    allowed_hosts: Vec<String>,
}

impl ServeSettings {
    /// The appliance bind address: loopback port 8080.
    pub const DEFAULT_BIND_ADDRESS: SocketAddr =
        SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 8080);

    /// The appliance POST body limit: 1 MiB.
    pub const DEFAULT_MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024;

    /// Returns the appliance defaults.
    #[must_use]
    pub fn appliance_defaults() -> Self {
        Self {
            bind_address: Self::DEFAULT_BIND_ADDRESS,
            max_request_body_bytes: Self::DEFAULT_MAX_REQUEST_BODY_BYTES,
            allowed_hosts: vec![
                "127.0.0.1".to_owned(),
                "localhost".to_owned(),
                "::1".to_owned(),
            ],
        }
    }

    /// Returns settings that bind an ephemeral loopback port.
    ///
    /// Tests use this so parallel runs never share a listener.
    #[must_use]
    pub fn ephemeral() -> Self {
        Self {
            bind_address: SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 0),
            ..Self::appliance_defaults()
        }
    }

    /// Sets the bind address.
    #[must_use]
    pub const fn with_bind_address(mut self, bind_address: SocketAddr) -> Self {
        self.bind_address = bind_address;
        self
    }

    /// Sets the POST body limit.
    #[must_use]
    pub const fn with_max_request_body_bytes(mut self, bytes: usize) -> Self {
        self.max_request_body_bytes = bytes;
        self
    }

    /// Sets the accepted host authorities.
    #[must_use]
    pub fn with_allowed_hosts(
        mut self,
        hosts: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.allowed_hosts = hosts.into_iter().map(Into::into).collect();
        self
    }

    /// Returns the bind address.
    #[must_use]
    pub const fn bind_address(&self) -> SocketAddr { self.bind_address }

    /// Returns the POST body limit.
    #[must_use]
    pub const fn max_request_body_bytes(&self) -> usize { self.max_request_body_bytes }

    /// Returns the accepted host authorities.
    #[must_use]
    pub fn allowed_hosts(&self) -> &[String] { &self.allowed_hosts }
}

impl Default for ServeSettings {
    fn default() -> Self { Self::appliance_defaults() }
}

/// A failure while binding or serving the MCP endpoint.
#[derive(Debug, Error)]
pub enum ServeError {
    /// The listener could not bind its address.
    #[error("failed to bind the MCP listener: {0}")]
    Bind(#[source] std::io::Error),
    /// The bound listener's address could not be read.
    #[error("failed to read the MCP listener address: {0}")]
    Address(#[source] std::io::Error),
    /// The listener stopped with an error.
    #[error("the MCP listener failed: {0}")]
    Serve(#[source] std::io::Error),
}

/// The injected services for one MCP endpoint.
///
/// Grouping the backend and admission makes the two dependencies explicit and
/// keeps [`serve`] within the repository's argument limit.
///
/// # Examples
///
/// ```
/// use repovec_mcpd::{
///     testing::{AcceptingAdmission, FakeBackend},
///     transport::Endpoint,
/// };
///
/// let endpoint = Endpoint::new(FakeBackend::new(), AcceptingAdmission::default());
/// assert!(endpoint.backend().calls().is_empty());
/// ```
pub struct Endpoint<B, A> {
    /// The tool backend the protocol handler delegates to.
    backend: B,
    /// The admission policy that runs before the protocol.
    admission: A,
}

impl<B, A> Endpoint<B, A> {
    /// Creates an endpoint from its services.
    #[must_use]
    pub const fn new(backend: B, admission: A) -> Self { Self { backend, admission } }

    /// Returns the tool backend.
    #[must_use]
    pub const fn backend(&self) -> &B { &self.backend }
}

/// Serves the MCP endpoint until `shutdown` resolves.
///
/// The function binds first and reports the resulting address through `ready`,
/// so a test using an ephemeral port learns where to connect. On shutdown it
/// stops accepting connections and cancels the streams RMCP still owns.
///
/// The endpoint's backend must be cheap to clone: RMCP builds one handler per
/// stateless request from the supplied value.
///
/// # Errors
///
/// Returns [`ServeError`] when the listener cannot bind, its address cannot be
/// read, or serving fails.
///
/// # Examples
///
/// ```no_run
/// use repovec_mcpd::{
///     testing::{AcceptingAdmission, FakeBackend},
///     transport::{Endpoint, ServeSettings, serve},
/// };
///
/// # async fn example() -> Result<(), repovec_mcpd::transport::ServeError> {
/// serve(
///     Endpoint::new(FakeBackend::new(), AcceptingAdmission::default()),
///     ServeSettings::ephemeral(),
///     async {},
///     |_address| {},
/// )
/// .await
/// # }
/// ```
pub async fn serve<B, A, F, R>(
    endpoint: Endpoint<B, A>,
    settings: ServeSettings,
    shutdown: F,
    ready: R,
) -> Result<(), ServeError>
where
    B: ToolBackend + Clone + 'static,
    A: Admission + 'static,
    F: Future<Output = ()> + Send + 'static,
    R: FnOnce(SocketAddr),
{
    let listener = TcpListener::bind(settings.bind_address())
        .await
        .map_err(ServeError::Bind)?;
    let address = listener.local_addr().map_err(ServeError::Address)?;
    let Endpoint { backend, admission } = endpoint;
    let (router, cancel) = build_router(backend, Arc::new(admission), &settings);
    ready(address);
    tracing::info!(%address, "MCP endpoint listening on /mcp");
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            shutdown.await;
            cancel();
        })
        .await
        .map_err(ServeError::Serve)
}

#[cfg(test)]
mod tests {
    //! Unit tests for this module.

    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    use super::ServeSettings;

    #[test]
    fn appliance_defaults_match_the_contract() {
        let settings = ServeSettings::appliance_defaults();
        let hosts: Vec<&str> = settings
            .allowed_hosts()
            .iter()
            .map(String::as_str)
            .collect();

        assert_eq!(
            settings.bind_address(),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080),
            "the appliance binds loopback port 8080"
        );
        assert_eq!(
            settings.max_request_body_bytes(),
            1024 * 1024,
            "the appliance limits a POST body to 1 MiB"
        );
        assert_eq!(
            hosts,
            ["127.0.0.1", "localhost", "::1"],
            "the appliance accepts the three loopback authorities"
        );
    }
}
