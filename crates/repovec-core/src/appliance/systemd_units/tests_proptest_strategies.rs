//! Shared proptest strategies for systemd unit parser and validator tests.
//!
//! The sibling `tests_proptest` module uses these generators to vary whitespace,
//! comments and dependency names independently of the checked-in unit text.
//! Restricting malformed lines to non-headers and non-comments keeps shrinking
//! from turning a failing example into valid syntax.

use proptest::prelude::*;

/// Generates valid insertion indices for edits against `base`, including the
/// tail position.
pub(super) fn insertion_position(base: &str) -> impl Strategy<Value = usize> {
    let line_count = base.lines().count();
    0..=line_count
}

/// Generates optional horizontal whitespace around parsed keys and values.
pub(super) fn whitespace() -> impl Strategy<Value = String> { r"[ \t]{0,4}" }

/// Generates a systemd comment line beginning with `#` or `;`.
pub(super) fn comment_line() -> impl Strategy<Value = String> {
    (prop::sample::select(vec!['#', ';']), r"[^\n]{0,40}")
        .prop_map(|(prefix, text)| format!("{prefix}{text}"))
}

/// Selects one of the rejected Quadlet source unit names.
pub(super) fn quadlet_source_name() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "qdrant.container".to_owned(),
        "qdrant.container.service".to_owned(),
    ])
}

/// Selects valid systemd dependency names used by the repovec unit contract.
pub(super) fn valid_dependency() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "qdrant.service".to_owned(),
        "repovecd.service".to_owned(),
        "repovec-mcpd.service".to_owned(),
        "cloudflared.service".to_owned(),
        "multi-user.target".to_owned(),
    ])
}

/// Generates malformed lines while excluding blanks, comments and section headers.
pub(super) fn malformed_line() -> impl Strategy<Value = String> {
    r"[^=\n]{1,48}".prop_filter("expected malformed input", |raw| {
        let line = raw.trim();
        let header = line.starts_with('[') && line.ends_with(']');
        !line.is_empty() && !line.starts_with(['#', ';']) && !header
    })
}
