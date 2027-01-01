//! Types, abstraction relation, and decisions for the token lifecycle model.
//!
//! This module is the independent mathematical model of the pure policy. It
//! declares the credential view, observation, and decision relation that the
//! history and proof modules reason about, and that the executable mirror
//! refines. Durable transitions and emitted-output safety live in the sibling
//! history and trace modules.

use vstd::prelude::*;

verus! {

/// Durable status of the stored credential record.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// No stored credential exists.
    Empty,
    /// A durably stored credential that may be usable.
    Ready,
    /// A refresh was durably intended.
    Refreshing,
    /// The credential was retired pending device authorization.
    NeedsDeviceFlow,
}

/// Validation evidence offered to one decision.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Validation {
    /// No validation has run in this invocation.
    NotAttempted,
    /// GitHub accepted the credential.
    Accepted,
    /// GitHub rejected the credential with an authenticated `401`.
    Rejected,
    /// A transport, `403`, `429`, or `5xx` failure.
    Transient,
}

/// Whether the invocation may prompt for device authorization.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Prompting {
    /// The invocation may present the device-login prompt.
    Interactive,
    /// The invocation must report reauthentication instead.
    NonInteractive,
}

/// Decision the kernel may return.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Release the stored credential.
    Use,
    /// Send one identity validation request.
    Validate,
    /// Commit `Refreshing`, then refresh.
    Refresh,
    /// Commit `NeedsDeviceFlow`, then start device authorization.
    BeginDeviceFlow,
    /// Commit `NeedsDeviceFlow`, then report reauthentication required.
    ReauthenticationRequired,
    /// Rotate a rejected generation to a fresh unreleasable Ready record.
    InvalidateRejected,
    /// Report that recovery needs an OAuth client identifier that is absent.
    ConfigurationRequired,
    /// Retry later; nothing changed.
    Retryable,
    /// Fail closed without releasing or changing anything.
    FailClosed,
}

/// The credential properties a decision reads.
#[derive(Clone, Copy)]
pub struct CredentialView {
    /// Persisted status of the record.
    pub status: Status,
    /// Access-token deadline, when one is advertised.
    pub access_deadline: Option<nat>,
    /// Refresh-credential deadline, when one is advertised.
    pub refresh_deadline: Option<nat>,
    /// Whether a refresh credential is stored.
    pub has_refresh: bool,
}

/// Evidence gathered for one decision.
#[derive(Clone, Copy)]
pub struct Obs {
    /// Wall-clock observation.
    pub now: nat,
    /// Whether the wall clock is consistent with recorded evidence.
    pub clock_consistent: bool,
    /// Live validation evidence.
    pub validation: Validation,
    /// Prompting permission.
    pub prompting: Prompting,
    /// Whether an OAuth client identifier is configured for recovery.
    pub client_configured: bool,
    /// Whether this process holds a witness for the generation.
    pub witnessed: bool,
    /// Whether a post-commit cancellation or exhausted budget refused
    /// publication after a durable `Ready` commit.
    pub post_commit_refused: bool,
}

/// Returns whether the status admits hosting a releasable credential.
pub open spec fn is_ready(status: Status) -> bool {
    match status {
        Status::Ready => true,
        _ => false,
    }
}

/// Returns whether the status records an unfinished refresh.
pub open spec fn is_refreshing(status: Status) -> bool {
    match status {
        Status::Refreshing => true,
        _ => false,
    }
}

/// Returns whether the status records a retired credential.
pub open spec fn is_retired_status(status: Status) -> bool {
    match status {
        Status::NeedsDeviceFlow => true,
        _ => false,
    }
}

/// Returns whether a deadline has been reached; equality counts as reached.
pub open spec fn deadline_reached(deadline: Option<nat>, now: nat) -> bool {
    match deadline {
        Some(deadline) => now >= deadline,
        None => false,
    }
}

/// Returns whether a deadline has not been reached.
///
/// `None` means the credential advertised no such deadline; absence is an
/// explicit observation, not a default that hides an unknown expiry.
pub open spec fn deadline_ok(deadline: Option<nat>, now: nat) -> bool {
    match deadline {
        Some(deadline) => now < deadline,
        None => true,
    }
}

/// Returns whether the access token is known expired.
pub open spec fn access_expired(view: CredentialView, now: nat) -> bool {
    deadline_reached(view.access_deadline, now)
}

/// Returns whether the refresh credential may be exchanged.
pub open spec fn refresh_usable(view: CredentialView, now: nat) -> bool {
    view.has_refresh && !deadline_reached(view.refresh_deadline, now)
}

/// Returns whether a decision releases the credential.
pub open spec fn is_use(decision: Decision) -> bool {
    match decision {
        Decision::Use => true,
        _ => false,
    }
}

/// Returns whether the evidence permits releasing the credential.
pub open spec fn is_releasable(obs: Obs) -> bool {
    match obs.validation {
        Validation::Accepted => true,
        _ => obs.witnessed,
    }
}

/// Returns whether the prompting permission is interactive.
pub open spec fn is_interactive(prompting: Prompting) -> bool {
    match prompting {
        Prompting::Interactive => true,
        _ => false,
    }
}

/// The device-authorization outcome for a prompting mode and client presence.
pub open spec fn device_flow_decision_value(
    prompting: Prompting,
    client_configured: bool,
) -> Decision {
    match prompting {
        Prompting::Interactive => if client_configured {
            Decision::BeginDeviceFlow
        } else {
            Decision::ConfigurationRequired
        },
        Prompting::NonInteractive => Decision::ReauthenticationRequired,
    }
}

/// The independent relation for the device-authorization outcome.
pub open spec fn device_flow_decision(
    prompting: Prompting,
    client_configured: bool,
    decision: Decision,
) -> bool {
    match prompting {
        Prompting::Interactive => if client_configured {
            match decision {
                Decision::BeginDeviceFlow => true,
                _ => false,
            }
        } else {
            match decision {
                Decision::ConfigurationRequired => true,
                _ => false,
            }
        },
        Prompting::NonInteractive => match decision {
            Decision::ReauthenticationRequired => true,
            _ => false,
        },
    }
}

/// The total rejected-validation branch matching the production policy.
pub open spec fn rejected_decision_value(view: CredentialView, obs: Obs) -> Decision {
    if refresh_usable(view, obs.now) {
        if obs.client_configured {
            Decision::Refresh
        } else {
            Decision::InvalidateRejected
        }
    } else if !obs.client_configured && is_interactive(obs.prompting) {
        Decision::InvalidateRejected
    } else {
        device_flow_decision_value(obs.prompting, obs.client_configured)
    }
}

/// The independent relation for the rejected-validation branch.
pub open spec fn rejected_decision(view: CredentialView, obs: Obs, decision: Decision) -> bool {
    if refresh_usable(view, obs.now) {
        if obs.client_configured {
            match decision {
                Decision::Refresh => true,
                _ => false,
            }
        } else {
            match decision {
                Decision::InvalidateRejected => true,
                _ => false,
            }
        }
    } else if !obs.client_configured && is_interactive(obs.prompting) {
        match decision {
            Decision::InvalidateRejected => true,
            _ => false,
        }
    } else {
        device_flow_decision(obs.prompting, obs.client_configured, decision)
    }
}

/// The total recovery branch matching the production policy.
pub open spec fn recovery_decision_value(view: CredentialView, obs: Obs) -> Decision {
    if refresh_usable(view, obs.now) {
        if obs.client_configured {
            Decision::Refresh
        } else {
            Decision::ConfigurationRequired
        }
    } else {
        device_flow_decision_value(obs.prompting, obs.client_configured)
    }
}

/// The independent relation for the recovery branch.
pub open spec fn recovery_decision(view: CredentialView, obs: Obs, decision: Decision) -> bool {
    if refresh_usable(view, obs.now) {
        if obs.client_configured {
            match decision {
                Decision::Refresh => true,
                _ => false,
            }
        } else {
            match decision {
                Decision::ConfigurationRequired => true,
                _ => false,
            }
        }
    } else {
        device_flow_decision(obs.prompting, obs.client_configured, decision)
    }
}

/// The independent transition relation for one lifecycle decision.
pub open spec fn allowed_decision(view: CredentialView, obs: Obs, decision: Decision) -> bool {
    if !is_ready(view.status) {
        device_flow_decision(obs.prompting, obs.client_configured, decision)
    } else if !obs.clock_consistent {
        match decision {
            Decision::FailClosed => true,
            _ => false,
        }
    } else {
        match obs.validation {
            Validation::Transient => match decision {
                Decision::Retryable => true,
                _ => false,
            },
            Validation::Rejected => rejected_decision(view, obs, decision),
            _ => if access_expired(view, obs.now) {
                recovery_decision(view, obs, decision)
            } else if is_releasable(obs) {
                match decision {
                    Decision::Use => true,
                    _ => false,
                }
            } else {
                match decision {
                    Decision::Validate => true,
                    _ => false,
                }
            },
        }
    }
}

/// Total decision matching the production branch structure.
///
/// The proof relates this executable shape to `allowed_decision` and proves
/// uniqueness, so production's total function can be compared with the
/// independent relation rather than with a second copy of the relation.
pub open spec fn spec_decision(view: CredentialView, obs: Obs) -> Decision {
    if !is_ready(view.status) {
        device_flow_decision_value(obs.prompting, obs.client_configured)
    } else if !obs.clock_consistent {
        Decision::FailClosed
    } else {
        match obs.validation {
            Validation::Transient => Decision::Retryable,
            Validation::Rejected => rejected_decision_value(view, obs),
            _ => if access_expired(view, obs.now) {
                recovery_decision_value(view, obs)
            } else if is_releasable(obs) {
                Decision::Use
            } else {
                Decision::Validate
            },
        }
    }
}

} // verus!
