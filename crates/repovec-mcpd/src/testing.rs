//! Test fakes for the application ports.
//!
//! The module is compiled for this crate's unit tests and for integration tests
//! that enable the `test-support` feature. It adds no production behaviour.
//!
//! The fakes record what they receive, so a test can assert that admission ran
//! before the backend, that each concurrent request reached its own caller, and
//! that a cancelled call stopped its work.

use std::{
    future::Future,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock, Tool};
use tokio::sync::Barrier;

use crate::application::{
    Admission,
    BackendError,
    CallContext,
    Caller,
    Denial,
    ProgressUpdate,
    RequestHead,
    ToolBackend,
};

/// Locks a test mutex, recovering the data if a previous holder panicked.
///
/// A poisoned fake would otherwise turn an unrelated assertion failure into a
/// second panic that hides the original diagnostic.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// An admission policy that accepts every request under one subject.
///
/// # Examples
///
/// ```
/// use repovec_mcpd::{
///     application::{Admission, RequestHead},
///     testing::AcceptingAdmission,
/// };
///
/// let caller = AcceptingAdmission::new("alice")
///     .admit(&RequestHead::default())
///     .expect("the fake accepts every request");
/// assert_eq!(caller.subject(), "alice");
/// ```
#[derive(Clone, Debug)]
pub struct AcceptingAdmission {
    /// The subject every request is admitted as.
    subject: String,
}

impl AcceptingAdmission {
    /// Creates an accepting policy for the given subject.
    #[must_use]
    pub fn new(subject: impl Into<String>) -> Self {
        Self {
            subject: subject.into(),
        }
    }
}

impl Default for AcceptingAdmission {
    fn default() -> Self { Self::new("test-caller") }
}

impl Admission for AcceptingAdmission {
    fn admit(&self, _head: &RequestHead) -> Result<Caller, Denial> {
        Ok(Caller::for_test(self.subject.clone()))
    }
}

/// An admission policy that reads the caller subject from a request header.
///
/// This fake lets a test drive two concurrent requests as different callers
/// through one endpoint.
///
/// # Examples
///
/// ```
/// use repovec_mcpd::{
///     application::{Admission, RequestHead},
///     testing::HeaderAdmission,
/// };
///
/// let head = RequestHead::new(
///     "POST",
///     "/mcp",
///     vec![("X-Test-Principal".to_owned(), "bob".to_owned())],
/// );
/// let caller = HeaderAdmission::new("x-test-principal")
///     .admit(&head)
///     .expect("the header admits the request");
/// assert_eq!(caller.subject(), "bob");
/// ```
#[derive(Clone, Debug)]
pub struct HeaderAdmission {
    /// The header that names the caller.
    header: String,
    /// The subject used when the header is absent.
    fallback: String,
}

impl HeaderAdmission {
    /// Creates a policy that reads the caller from the given header.
    #[must_use]
    pub fn new(header: impl Into<String>) -> Self {
        Self {
            header: header.into(),
            fallback: "anonymous".to_owned(),
        }
    }

    /// Sets the subject used when the header is absent.
    #[must_use]
    pub fn with_fallback(mut self, fallback: impl Into<String>) -> Self {
        self.fallback = fallback.into();
        self
    }
}

impl Admission for HeaderAdmission {
    fn admit(&self, head: &RequestHead) -> Result<Caller, Denial> {
        let subject = head
            .header(&self.header)
            .map_or_else(|| self.fallback.clone(), str::to_owned);
        Ok(Caller::for_test(subject))
    }
}

/// An admission policy that refuses every request with a fixed denial.
///
/// # Examples
///
/// ```
/// use repovec_mcpd::{
///     application::{Admission, Denial, RequestHead},
///     testing::DenyingAdmission,
/// };
///
/// let denial = DenyingAdmission::new(Denial::Forbidden)
///     .admit(&RequestHead::default())
///     .expect_err("the fake refuses every request");
/// assert_eq!(denial, Denial::Forbidden);
/// ```
#[derive(Clone, Copy, Debug)]
pub struct DenyingAdmission {
    /// The denial returned for every request.
    denial: Denial,
}

impl DenyingAdmission {
    /// Creates a policy that always refuses with the given denial.
    #[must_use]
    pub const fn new(denial: Denial) -> Self { Self { denial } }

    /// Refuses every request as unavailable.
    #[must_use]
    pub const fn unavailable() -> Self { Self::new(Denial::Unavailable) }

    /// Refuses every request as unauthorized.
    #[must_use]
    pub const fn unauthorized() -> Self { Self::new(Denial::Unauthorized) }

    /// Refuses every request as forbidden.
    #[must_use]
    pub const fn forbidden() -> Self { Self::new(Denial::Forbidden) }
}

impl Admission for DenyingAdmission {
    fn admit(&self, _head: &RequestHead) -> Result<Caller, Denial> { Err(self.denial) }
}

/// What a fake tool call returns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FakeResult {
    /// A success whose text names the caller and the tool.
    #[default]
    CallerMarker,
    /// A caller-visible tool error result.
    ToolError(String),
    /// A caller-correctable backend failure.
    InvalidRequest(String),
    /// An unavailable backend.
    Unavailable,
    /// An internal backend failure.
    Internal,
}

/// One tool call the fake backend received.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedCall {
    /// The subject of the caller that made the call.
    pub caller: String,
    /// The tool the caller requested.
    pub tool: String,
}

/// A configurable [`ToolBackend`] for endpoint tests.
///
/// Cloning a `FakeBackend` shares its records, so a test can keep a handle
/// after moving a clone into the server.
#[derive(Clone, Debug)]
pub struct FakeBackend {
    /// The catalogue the fake reports.
    tools: Vec<Tool>,
    /// The result the fake returns from a call.
    result: FakeResult,
    /// A catalogue failure, when set.
    catalogue_error: Option<BackendError>,
    /// Whether a call reports progress before returning.
    progress: bool,
    /// How long a call waits before returning.
    delay: Option<Duration>,
    /// A barrier every call waits at, when set.
    barrier: Option<Arc<Barrier>>,
    /// Calls the fake received, in order.
    calls: Arc<Mutex<Vec<RecordedCall>>>,
    /// Callers whose catalogue was requested, in order.
    catalogue_callers: Arc<Mutex<Vec<String>>>,
    /// Calls that observed cancellation while waiting.
    cancelled_calls: Arc<Mutex<usize>>,
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self {
            tools: Vec::new(),
            result: FakeResult::CallerMarker,
            catalogue_error: None,
            progress: false,
            delay: None,
            barrier: None,
            calls: Arc::default(),
            catalogue_callers: Arc::default(),
            cancelled_calls: Arc::default(),
        }
    }
}

impl FakeBackend {
    /// Creates an empty fake that marks each result with its caller.
    #[must_use]
    pub fn new() -> Self { Self::default() }

    /// Sets the catalogue the fake reports.
    #[must_use]
    pub fn with_tools(mut self, tools: Vec<Tool>) -> Self {
        self.tools = tools;
        self
    }

    /// Sets the result the fake returns from a call.
    #[must_use]
    pub fn with_result(mut self, result: FakeResult) -> Self {
        self.result = result;
        self
    }

    /// Makes the catalogue request fail with the given error.
    #[must_use]
    pub fn with_catalogue_error(mut self, error: BackendError) -> Self {
        self.catalogue_error = Some(error);
        self
    }

    /// Makes every call report one progress update before returning.
    #[must_use]
    pub const fn with_progress(mut self) -> Self {
        self.progress = true;
        self
    }

    /// Makes every call wait before returning.
    ///
    /// A call that observes cancellation while waiting records it and fails
    /// with [`BackendError::Internal`].
    #[must_use]
    pub const fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = Some(delay);
        self
    }

    /// Makes every call wait at a barrier with the given party count.
    ///
    /// A concurrency test uses this to prove that two calls overlap before
    /// either returns, without relying on a sleep.
    #[must_use]
    pub fn with_barrier(mut self, parties: usize) -> Self {
        self.barrier = Some(Arc::new(Barrier::new(parties)));
        self
    }

    /// Returns the calls the fake received, in order.
    #[must_use]
    pub fn calls(&self) -> Vec<RecordedCall> { lock(&self.calls).clone() }

    /// Returns the callers whose catalogue was requested, in order.
    #[must_use]
    pub fn catalogue_callers(&self) -> Vec<String> { lock(&self.catalogue_callers).clone() }

    /// Returns how many calls observed cancellation while waiting.
    #[must_use]
    pub fn cancelled_calls(&self) -> usize { *lock(&self.cancelled_calls) }

    /// Records a catalogue request.
    fn record_catalogue(&self, caller: &Caller) {
        lock(&self.catalogue_callers).push(caller.subject().to_owned());
    }

    /// Records a tool call.
    fn record_call(&self, caller: &Caller, call: &CallToolRequestParams) {
        lock(&self.calls).push(RecordedCall {
            caller: caller.subject().to_owned(),
            tool: call.name.as_ref().to_owned(),
        });
    }

    /// Records that a call observed cancellation.
    fn record_cancellation(&self) { *lock(&self.cancelled_calls) += 1; }
}

impl ToolBackend for FakeBackend {
    fn catalogue(
        &self,
        caller: &Caller,
    ) -> impl Future<Output = Result<Vec<Tool>, BackendError>> + Send {
        self.record_catalogue(caller);
        std::future::ready(
            self.catalogue_error
                .as_ref()
                .map_or_else(|| Ok(self.tools.clone()), |error| Err(error.clone())),
        )
    }

    async fn call(
        &self,
        caller: &Caller,
        call: CallToolRequestParams,
        context: CallContext,
    ) -> Result<CallToolResult, BackendError> {
        self.record_call(caller, &call);
        if self.progress {
            context
                .report_progress(ProgressUpdate {
                    completed: 1,
                    total: Some(2),
                    message: Some("halfway".to_owned()),
                })
                .await?;
        }
        if let Some(barrier) = &self.barrier {
            barrier.wait().await;
        }
        if let Some(delay) = self.delay {
            let mut cancellation = context.cancellation().clone();
            tokio::select! {
                () = tokio::time::sleep(delay) => {}
                () = cancellation.cancelled() => {
                    self.record_cancellation();
                    return Err(BackendError::Internal);
                }
            }
        }
        self.result.clone().into_outcome(caller, &call)
    }
}

impl FakeResult {
    /// Turns the configured result into a backend outcome.
    fn into_outcome(
        self,
        caller: &Caller,
        call: &CallToolRequestParams,
    ) -> Result<CallToolResult, BackendError> {
        match self {
            Self::CallerMarker => Ok(CallToolResult::success(vec![ContentBlock::text(format!(
                "caller={};tool={}",
                caller.subject(),
                call.name
            ))])),
            Self::ToolError(message) => {
                Ok(CallToolResult::error(vec![ContentBlock::text(message)]))
            }
            Self::InvalidRequest(reason) => Err(BackendError::InvalidRequest { reason }),
            Self::Unavailable => Err(BackendError::Unavailable),
            Self::Internal => Err(BackendError::Internal),
        }
    }
}
