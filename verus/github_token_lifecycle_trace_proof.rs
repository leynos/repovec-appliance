//! Inductive trace theorem for the token lifecycle output-history contract.
//!
//! A valid finite history starts at an invariant world and links each event's
//! predecessor state to the previous event's successor state. Induction over
//! the event index shows every event starts and ends in an invariant world and
//! emits only a safe output.

use vstd::prelude::*;
use super::github_token_lifecycle_history::*;
use super::github_token_lifecycle_step_proof::{
    step_outputs_safe,
    step_preserves_invariant,
};
use super::github_token_lifecycle_trace::*;

verus! {

/// Any event in a valid history preserves the invariant and emits safely.
pub proof fn event_safety(init: World, events: Seq<Event>, index: int)
    requires
        history_valid(init, events),
        world_invariant(init),
        0 <= index < events.len(),
    ensures
        world_invariant(events[index].pre),
        world_invariant(events[index].post),
        output_safe(
            events[index].obs,
            events[index].pre,
            events[index].post,
            events[index].output,
        ),
    decreases index,
{
    assert(history_entry(init, events, index));
    if index == 0 {
        assert(same_world(events[0].pre, init));
        assert(world_invariant(events[0].pre));
    } else {
        event_safety(init, events, index - 1);
        assert(same_world(events[index].pre, events[index - 1].post));
        assert(world_invariant(events[index].pre));
    }
    assert(step_valid(
        events[index].obs,
        events[index].action,
        events[index].pre,
        events[index].post,
        events[index].output,
    ));
    step_preserves_invariant(
        events[index].obs,
        events[index].action,
        events[index].pre,
        events[index].post,
        events[index].output,
    );
    step_outputs_safe(
        events[index].obs,
        events[index].action,
        events[index].pre,
        events[index].post,
        events[index].output,
    );
}

/// Every event in a valid finite history preserves the invariant and its
/// output satisfies the safety relation.
pub proof fn trace_safety(init: World, events: Seq<Event>)
    requires
        history_valid(init, events),
        world_invariant(init),
    ensures
        forall|index: int| 0 <= index < events.len()
            ==> world_invariant(events[index].pre) && world_invariant(
                events[index].post,
            ) && output_safe(
                events[index].obs,
                events[index].pre,
                events[index].post,
                events[index].output,
            ),
{
    assert forall|index: int| 0 <= index < events.len()
        implies world_invariant(events[index].pre) && world_invariant(
            events[index].post,
        ) && output_safe(
            events[index].obs,
            events[index].pre,
            events[index].post,
            events[index].output,
        ) by {
        event_safety(init, events, index);
    }
}

} // verus!
