//! Bounded blocking HTTP transport handed to upstream `oauth2` requests.
//!
//! The adapter supplies this `SyncHttpClient` implementation so `oauth2` can
//! construct and interpret requests while the transport applies the operation
//! deadline, caps response bodies, and records the last HTTP status for error
//! classification.

use std::{
    io::Read,
    sync::atomic::{AtomicU16, Ordering},
    time::Duration,
};

use oauth2::{HttpRequest, HttpResponse, SyncHttpClient, http::StatusCode};

use super::OAuthClientError;

/// Bounds applied to one upstream OAuth request.
pub(super) struct TransportConfig<'a> {
    /// Shared redirect-disabled blocking HTTP client.
    pub(super) http: &'a reqwest::blocking::Client,
    /// Per-request deadline applied to the transport call.
    pub(super) timeout: Duration,
    /// Logical endpoint name used to classify failures.
    pub(super) endpoint: &'static str,
    /// Span the send is recorded under.
    pub(super) span: &'a tracing::Span,
}

/// Bounded blocking transport for upstream `oauth2` requests.
pub(super) struct OAuthHttpClient<'a> {
    /// Request bounds and shared HTTP client.
    config: TransportConfig<'a>,
    /// Maximum response body size accepted for this request.
    limit: u64,
    /// Last observed status code, or zero before a response arrives.
    last_status: AtomicU16,
}

impl<'a> OAuthHttpClient<'a> {
    /// Creates a bounded transport for one upstream request.
    /// For example, a token request uses a 16 KiB body limit.
    pub(super) const fn new(config: TransportConfig<'a>, limit: u64) -> Self {
        Self {
            config,
            limit,
            last_status: AtomicU16::new(0),
        }
    }

    /// Returns the last HTTP status observed, when a response arrived.
    /// For example, `Some(StatusCode::OK)` after a successful token exchange.
    pub(super) fn last_status(&self) -> Option<StatusCode> {
        let raw = self.last_status.load(Ordering::SeqCst);
        if raw == 0 {
            None
        } else {
            StatusCode::from_u16(raw).ok()
        }
    }
}

impl SyncHttpClient for OAuthHttpClient<'_> {
    type Error = OAuthClientError;

    fn call(&self, request: HttpRequest) -> Result<HttpResponse, Self::Error> {
        let result = self.send(request);
        if let Err(error) = &result {
            if let Some(status) = self.last_status() {
                super::observability::info_adapter_failure(self.config.span, status);
            }
            let _ = error;
        }
        result
    }
}

impl OAuthHttpClient<'_> {
    /// Sends one prepared request and reads a bounded response.
    fn send(&self, request: HttpRequest) -> Result<HttpResponse, OAuthClientError> {
        let mut outgoing =
            reqwest::blocking::Request::try_from(request).map_err(OAuthClientError::HttpRequest)?;
        *outgoing.timeout_mut() = Some(self.config.timeout);
        let response = self
            .config
            .http
            .execute(outgoing)
            .map_err(OAuthClientError::HttpRequest)?;
        let status = response.status();
        self.last_status.store(status.as_u16(), Ordering::SeqCst);
        let headers = response.headers().clone();
        if response
            .content_length()
            .is_some_and(|declared| declared > self.limit)
        {
            return Err(OAuthClientError::ResponseTooLarge {
                endpoint: self.config.endpoint,
            });
        }
        let mut body = Vec::new();
        response
            .take(self.limit.saturating_add(1))
            .read_to_end(&mut body)
            .map_err(OAuthClientError::ReadBody)?;
        if u64::try_from(body.len()).unwrap_or(u64::MAX) > self.limit {
            return Err(OAuthClientError::ResponseTooLarge {
                endpoint: self.config.endpoint,
            });
        }
        let mut builder = oauth2::http::Response::builder().status(status);
        for (name, value) in &headers {
            builder = builder.header(name, value);
        }
        builder.body(body).map_err(OAuthClientError::HttpResponse)
    }
}
