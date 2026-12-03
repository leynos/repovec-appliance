//! Per-call cancellation and progress services.

use std::{fmt, future::Future, pin::Pin, sync::Arc};

use tokio::sync::watch;

use super::BackendError;

/// A request's cancellation signal.
///
/// The transport adapter owns the watch sender and signals `true` when the
/// request is cancelled. A backend selects on [`Cancellation::cancelled`] so
/// its work stops when the caller disconnects or the server shuts down.
#[derive(Clone, Debug)]
pub struct Cancellation {
    /// Carries `true` once the request has been cancelled.
    receiver: watch::Receiver<bool>,
}

impl Cancellation {
    /// Wraps a watch channel whose value becomes `true` on cancellation.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_mcpd::application::Cancellation;
    /// use tokio::sync::watch;
    ///
    /// let (sender, receiver) = watch::channel(false);
    /// let cancellation = Cancellation::new(receiver);
    /// assert!(!cancellation.is_cancelled());
    /// sender.send(true).expect("the receiver is alive");
    /// assert!(cancellation.is_cancelled());
    /// ```
    #[must_use]
    pub const fn new(receiver: watch::Receiver<bool>) -> Self { Self { receiver } }

    /// Reports whether cancellation has already been signalled.
    ///
    /// A closed channel counts as cancelled: the request that owned the
    /// signal has ended. This keeps [`Self::is_cancelled`] consistent with
    /// [`Self::cancelled`], which also resolves when the sender is dropped.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.receiver.borrow() || self.receiver.has_changed().is_err()
    }

    /// Resolves once cancellation is signalled or the sender is gone.
    ///
    /// A dropped sender counts as cancellation: the request that owned the
    /// signal has ended, so there is no work left to keep alive.
    pub async fn cancelled(&mut self) {
        loop {
            if self.is_cancelled() {
                return;
            }
            // A closed channel means the sender was dropped, which also ends
            // the request. Any other notification may carry `false`, so the
            // loop rechecks the value rather than treating a wake-up as
            // cancellation.
            if self.receiver.changed().await.is_err() {
                tracing::debug!(
                    event = "mcp_cancellation_sender_closed",
                    cancelled = true,
                    "cancellation sender closed before signalling"
                );
                return;
            }
        }
    }
}

/// One progress report from a running tool call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgressUpdate {
    /// Units completed so far.
    pub completed: u32,
    /// Total units, when known.
    pub total: Option<u32>,
    /// Optional note for the caller.
    ///
    /// The note reaches the caller's client, so it must not contain secrets or
    /// unbounded caller input.
    pub message: Option<String>,
}

impl ProgressUpdate {
    /// Creates an update with the given completed count and no total or note.
    ///
    /// # Examples
    ///
    /// ```
    /// use repovec_mcpd::application::ProgressUpdate;
    ///
    /// let update = ProgressUpdate::new(1);
    /// assert_eq!(update.completed, 1);
    /// assert_eq!(update.total, None);
    /// ```
    #[must_use]
    pub const fn new(completed: u32) -> Self {
        Self {
            completed,
            total: None,
            message: None,
        }
    }
}

/// A boxed future returned by [`ProgressSink::report`].
///
/// A trait method cannot be `async` and remain usable through the `dyn` sink
/// the handler stores, so the future is boxed explicitly.
pub type ProgressFuture<'a> = Pin<Box<dyn Future<Output = Result<(), BackendError>> + Send + 'a>>;

/// Receives progress reports for one request.
///
/// The transport adapter implements this over the JSON-RPC peer, so a backend
/// can report progress without depending on RMCP.
pub trait ProgressSink: Send + Sync {
    /// Delivers one update to the caller's response stream.
    ///
    /// # Errors
    ///
    /// Returns [`BackendError`] when the update cannot be delivered.
    fn report(&self, update: ProgressUpdate) -> ProgressFuture<'_>;
}

/// Per-call services supplied by the transport adapter.
///
/// The context is passed by value so a backend can move it into concurrent
/// work. It carries the cancellation signal and progress sink that item 4.1.2
/// will propagate more fully without changing the port.
pub struct CallContext {
    /// The request's cancellation signal.
    cancellation: Cancellation,
    /// The sink that forwards progress to the caller.
    progress: Arc<dyn ProgressSink>,
}

impl CallContext {
    /// Creates a context from its services.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::{future::Future, pin::Pin, sync::Arc};
    ///
    /// use repovec_mcpd::application::{
    ///     BackendError,
    ///     CallContext,
    ///     Cancellation,
    ///     ProgressFuture,
    ///     ProgressSink,
    ///     ProgressUpdate,
    /// };
    /// use tokio::sync::watch;
    ///
    /// struct Discard;
    /// impl ProgressSink for Discard {
    ///     fn report(&self, _update: ProgressUpdate) -> ProgressFuture<'_> {
    ///         Box::pin(std::future::ready(Ok(())))
    ///     }
    /// }
    ///
    /// let (_sender, receiver) = watch::channel(false);
    /// let context = CallContext::new(Cancellation::new(receiver), Arc::new(Discard));
    /// assert!(!context.is_cancelled());
    /// ```
    #[must_use]
    pub fn new(cancellation: Cancellation, progress: Arc<dyn ProgressSink>) -> Self {
        Self {
            cancellation,
            progress,
        }
    }

    /// Returns the request's cancellation signal.
    #[must_use]
    pub const fn cancellation(&self) -> &Cancellation { &self.cancellation }

    /// Reports whether the request has been cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool { self.cancellation.is_cancelled() }

    /// Resolves once the request is cancelled.
    pub async fn cancelled(&mut self) { self.cancellation.cancelled().await; }

    /// Sends one progress update to the caller.
    ///
    /// # Errors
    ///
    /// Returns [`BackendError`] when the update cannot be delivered.
    pub async fn report_progress(&self, update: ProgressUpdate) -> Result<(), BackendError> {
        self.progress.report(update).await
    }
}

impl fmt::Debug for CallContext {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CallContext")
            .field("cancelled", &self.is_cancelled())
            .finish_non_exhaustive()
    }
}
