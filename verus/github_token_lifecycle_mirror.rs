//! Executable mirror of the production lifecycle decision branches.
//!
//! The mirror is not production code. It has the same branch order as
//! `decide_lifecycle`, `decide_ready`, `recover`, `prompt_or_reauth`, and the
//! rejected branch, and its postcondition proves that every decision it
//! returns is permitted by the independent relation in the model module.

use vstd::prelude::*;
use super::github_token_lifecycle_model::*;

verus! {

/// The executable mirror of the production kernel's decision branches.
pub fn mirror_decide(view: CredentialView, obs: Obs) -> (decision: Decision)
    ensures allowed_decision(view, obs, decision),
{
    let ready = match view.status {
        Status::Ready => true,
        _ => false,
    };
    if !ready {
        let decision = device_or_reauth(obs.prompting, obs.client_configured);
        assert(device_flow_decision(
            obs.prompting,
            obs.client_configured,
            decision,
        ));
        assert(allowed_decision(view, obs, decision));
        return decision;
    }
    if !obs.clock_consistent {
        assert(allowed_decision(view, obs, Decision::FailClosed));
        return Decision::FailClosed;
    }
    match obs.validation {
        Validation::Transient => {
            assert(allowed_decision(view, obs, Decision::Retryable));
            Decision::Retryable
        },
        Validation::Rejected => mirror_rejected(view, obs),
        _ => {
            let expired = match view.access_deadline {
                Some(deadline) => obs.now >= deadline,
                None => false,
            };
            if expired {
                let decision = mirror_recover(view, obs);
                assert(access_expired(view, obs.now));
                assert(recovery_decision(view, obs, decision));
                assert(allowed_decision(view, obs, decision));
                decision
            } else {
                let releasable = match obs.validation {
                    Validation::Accepted => true,
                    _ => obs.witnessed,
                };
                if releasable {
                    assert(allowed_decision(view, obs, Decision::Use));
                    Decision::Use
                } else {
                    assert(allowed_decision(view, obs, Decision::Validate));
                    Decision::Validate
                }
            }
        },
    }
}

/// Mirrors the rejected-validation recovery branch.
fn mirror_rejected(view: CredentialView, obs: Obs) -> (decision: Decision)
    ensures rejected_decision(view, obs, decision),
{
    let usable = view.has_refresh && match view.refresh_deadline {
        Some(deadline) => obs.now < deadline,
        None => true,
    };
    let interactive = match obs.prompting {
        Prompting::Interactive => true,
        _ => false,
    };
    assert(usable == refresh_usable(view, obs.now));
    assert(interactive == is_interactive(obs.prompting));
    if usable {
        if obs.client_configured {
            assert(rejected_decision(view, obs, Decision::Refresh));
            Decision::Refresh
        } else {
            assert(rejected_decision(view, obs, Decision::InvalidateRejected));
            Decision::InvalidateRejected
        }
    } else if !obs.client_configured && interactive {
        assert(rejected_decision(view, obs, Decision::InvalidateRejected));
        Decision::InvalidateRejected
    } else {
        let decision = device_or_reauth(obs.prompting, obs.client_configured);
        assert(device_flow_decision(
            obs.prompting,
            obs.client_configured,
            decision,
        ));
        assert(rejected_decision(view, obs, decision));
        decision
    }
}

/// Mirrors the recovery branch: refresh when usable, otherwise prompt.
fn mirror_recover(view: CredentialView, obs: Obs) -> (decision: Decision)
    ensures recovery_decision(view, obs, decision),
{
    let usable = view.has_refresh && match view.refresh_deadline {
        Some(deadline) => obs.now < deadline,
        None => true,
    };
    if usable {
        if obs.client_configured {
            assert(recovery_decision(view, obs, Decision::Refresh));
            Decision::Refresh
        } else {
            assert(recovery_decision(view, obs, Decision::ConfigurationRequired));
            Decision::ConfigurationRequired
        }
    } else {
        let decision = device_or_reauth(obs.prompting, obs.client_configured);
        assert(device_flow_decision(
            obs.prompting,
            obs.client_configured,
            decision,
        ));
        assert(recovery_decision(view, obs, decision));
        decision
    }
}

/// Mirrors the device-authorization or reauthentication outcome.
fn device_or_reauth(prompting: Prompting, client_configured: bool) -> (decision: Decision)
    ensures device_flow_decision(prompting, client_configured, decision),
{
    match prompting {
        Prompting::Interactive => {
            if client_configured {
                assert(device_flow_decision(
                    prompting,
                    client_configured,
                    Decision::BeginDeviceFlow,
                ));
                Decision::BeginDeviceFlow
            } else {
                assert(device_flow_decision(
                    prompting,
                    client_configured,
                    Decision::ConfigurationRequired,
                ));
                Decision::ConfigurationRequired
            }
        },
        Prompting::NonInteractive => {
            assert(device_flow_decision(
                prompting,
                client_configured,
                Decision::ReauthenticationRequired,
            ));
            Decision::ReauthenticationRequired
        },
    }
}

} // verus!
