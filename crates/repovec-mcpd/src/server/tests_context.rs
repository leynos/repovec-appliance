//! Cancellation tests for the application call context.
//!
//! The context is built from a watch channel; these tests pin the rule that
//! only a true value or a closed sender ends a cancellation wait.

use std::time::Duration;

use rmcp::ErrorData as McpError;
use tokio::sync::watch;

use crate::application::{BackendError, Cancellation};

#[tokio::test]
async fn cancellation_signal_reports_and_resolves() {
    let (sender, receiver) = watch::channel(false);
    let mut cancellation = Cancellation::new(receiver);

    assert!(
        !cancellation.is_cancelled(),
        "a fresh request is not cancelled"
    );
    sender.send(true).expect("the receiver is alive");
    assert!(
        cancellation.is_cancelled(),
        "a signalled request reports cancellation"
    );
    tokio::time::timeout(Duration::from_secs(1), cancellation.cancelled())
        .await
        .expect("cancellation resolves immediately");
}

#[tokio::test]
async fn a_dropped_sender_ends_cancellation_waits() {
    let (sender, receiver) = watch::channel(false);
    let mut cancellation = Cancellation::new(receiver);
    drop(sender);

    assert!(
        cancellation.is_cancelled(),
        "a dropped sender counts as cancellation"
    );
    tokio::time::timeout(Duration::from_secs(1), cancellation.cancelled())
        .await
        .expect("a closed cancellation channel ends the wait");
}

#[tokio::test]
async fn a_false_notification_does_not_end_the_cancellation_wait() {
    let (sender, receiver) = watch::channel(false);
    let mut cancellation = Cancellation::new(receiver);
    let waiter = tokio::spawn(async move { cancellation.cancelled().await });
    tokio::task::yield_now().await;
    assert!(
        !waiter.is_finished(),
        "the waiter is still waiting for a cancellation signal"
    );

    sender
        .send(false)
        .expect("the cancellation receiver is alive");
    tokio::task::yield_now().await;
    assert!(
        !waiter.is_finished(),
        "a false notification must not release a waiting backend"
    );
    sender
        .send(true)
        .expect("the cancellation receiver is alive");
    tokio::time::timeout(Duration::from_secs(1), waiter)
        .await
        .expect("cancellation resolves after the true signal")
        .expect("the waiting task completes");
}

#[test]
fn protocol_errors_carry_a_stable_message() {
    let error = McpError::internal_error(BackendError::Unavailable.to_string(), None);

    assert_eq!(
        error.message.as_ref(),
        "the tool backend is unavailable",
        "the protocol error keeps the semantic failure message"
    );
}
