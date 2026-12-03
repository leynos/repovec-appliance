//! Process entry point for the repovec MCP bridge daemon.
//!
//! This binary initializes the process-wide `tracing` subscriber, runs the
//! synchronous startup checks in `repovec-core`, and only then builds the
//! serving runtime. The shipped composition refuses MCP work until
//! authentication, Origin policy, and a real backend are wired by their owning
//! roadmap items.

fn main() {
    tracing_subscriber::fmt::init();
    let result = repovec_mcpd::composition::run_daemon(
        repovec_core::appliance::daemon_startup::run_daemon_startup,
        repovec_mcpd::composition::serve_production,
    );
    if let Err(exit_code) = result {
        std::process::exit(exit_code);
    }
}
