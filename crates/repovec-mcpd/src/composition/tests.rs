//! Unit tests for the composition handoff.

use std::cell::Cell;

use pretty_assertions::assert_eq;

use super::{run_daemon, serving_exit_status};
use crate::transport::ServeError;

#[test]
fn a_failed_startup_check_starts_no_runtime() {
    let runtime_started = Cell::new(false);

    let result = run_daemon(
        || Err(7),
        || {
            runtime_started.set(true);
            Ok(())
        },
    );

    assert_eq!(
        result,
        Err(7),
        "the startup failure status must reach the process"
    );
    assert!(
        !runtime_started.get(),
        "a failed startup check must not construct the serving runtime"
    );
}

#[test]
fn a_successful_startup_runs_the_runtime() {
    let runtime_started = Cell::new(false);

    let result = run_daemon(
        || Ok(()),
        || {
            runtime_started.set(true);
            Err(4)
        },
    );

    assert_eq!(
        result,
        Err(4),
        "the serving failure status must reach the process"
    );
    assert!(
        runtime_started.get(),
        "a successful startup check must run the serving runtime"
    );
}

#[test]
fn a_serve_failure_maps_to_exit_one() {
    let error = ServeError::Bind(std::io::Error::other("port in use"));

    assert_eq!(
        serving_exit_status(Err(error)),
        Err(1),
        "a serving failure becomes the process failure status"
    );
}
