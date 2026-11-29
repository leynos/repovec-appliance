//! Test-only telemetry probe.
//!
//! The probe installs the daemon's `tracing_subscriber::fmt::init` subscriber,
//! so `RUST_LOG` filtering is exercised exactly as production configures it,
//! and serves an open endpoint with a fake backend for an integration test to
//! drive. It is built only with the `test-support` feature and is never part
//! of the shipped daemon.
//!
//! The first argument selects the backend mode: `progress` reports one
//! progress update and returns, while `cancellation` adds a delay long enough
//! for the client to disconnect. The bound address is written to standard
//! output as a readiness line; everything else goes through `tracing`.

use std::{error::Error, io::Write, time::Duration};

use repovec_mcpd::{
    testing::{AcceptingAdmission, FakeBackend},
    transport::{Endpoint, ServeSettings, serve},
};
use tokio::sync::oneshot;

/// The backend behaviour selected by the first argument.
#[derive(Clone, Copy)]
enum Mode {
    /// Report progress and return immediately.
    Progress,
    /// Report progress, then wait for cancellation.
    Cancellation,
}

/// Returns the mode named by the first argument.
fn mode_from_args() -> Mode {
    match std::env::args().nth(1).as_deref() {
        Some("cancellation") => Mode::Cancellation,
        _ => Mode::Progress,
    }
}

/// Returns the fake backend for the selected mode.
fn backend_for(mode: Mode) -> FakeBackend {
    let backend = FakeBackend::new().with_progress();
    match mode {
        Mode::Progress => backend,
        Mode::Cancellation => backend.with_delay(Duration::from_secs(30)),
    }
}

/// Serves the probe endpoint until the process is killed.
async fn serve_probe(backend: FakeBackend) {
    let (ready_sender, ready_receiver) = oneshot::channel();
    let task = tokio::spawn(serve(
        Endpoint::new(backend, AcceptingAdmission::new("probe")),
        ServeSettings::ephemeral(),
        std::future::pending::<()>(),
        move |address| {
            if writeln!(std::io::stdout(), "{address}").is_err() {
                return;
            }
            if ready_sender.send(()).is_err() {
                // The test stopped waiting for readiness.
            }
        },
    ));
    if ready_receiver.await.is_err() {
        return;
    }
    drop(task.await);
}

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt::init();

    let backend = backend_for(mode_from_args());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(serve_probe(backend));
    Ok(())
}
