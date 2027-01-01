//! Redaction step definitions for the GitHub token lifecycle feature.
//!
//! These steps assert that a formatted failure names the public error
//! category while withholding the credential or source secret that triggered
//! it.

use rstest_bdd_macros::{then, when};

use crate::lifecycle_world::World;

#[when("the failure is formatted")]
fn format_failure(world: &mut World) { world.format_secret_bearing_failure(); }

#[then("the source secret does not appear in the text")]
fn source_secret_absent(world: &World) {
    let Some(text) = world.failure_text.as_deref() else {
        panic!("the scenario must format a failure before checking its secret");
    };
    let Some(sentinel) = world.secret_sentinel else {
        panic!("the scenario must script the sentinel first");
    };
    assert!(
        text.contains("the GitHub credential could not be stored"),
        "the diagnostic must state the public failure category: {text}"
    );
    assert!(
        !text.contains(sentinel),
        "a failure must not forward its source's secret: {text}"
    );
}

#[then("no access token or refresh token appears in the text")]
fn no_secret_in_text(world: &World) {
    let Some(text) = world.failure_text.as_deref() else {
        panic!("the scenario must format a failure before checking its credentials");
    };
    assert!(
        text.contains("the GitHub credential could not be stored"),
        "the diagnostic must state the public failure category: {text}"
    );
    assert!(
        !text.contains("gho_") && !text.contains("ghr_"),
        "a failure must not reveal a credential: {text}"
    );
}
