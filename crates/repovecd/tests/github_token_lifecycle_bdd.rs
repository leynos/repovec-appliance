//! Behavioural tests for the GitHub token lifecycle operation.
//!
//! The scenarios drive the real operation over in-memory adapters. Each
//! scenario scripts its evidence in the world, runs one invocation, and
//! asserts the observable outcome: the released token, the committed statuses,
//! the requests made, and the prompts presented.

#[path = "common/lifecycle_world/mod.rs"]
mod lifecycle_world;
#[path = "common/github_token_lifecycle_steps.rs"]
mod steps;

use lifecycle_world::World;
use rstest::fixture;
use rstest_bdd_macros::scenarios;

#[fixture]
fn world() -> World {
    // One fresh world per scenario; state never crosses scenarios.
    World::default()
}

scenarios!("tests/features/github_token_lifecycle.feature", fixtures = [world: World]);
