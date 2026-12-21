//! Check parser diagnostics and the appliance dependency contract.
//!
//! Use `checked_in_repovec_target`, `checked_in_repovecd_service` and
//! `checked_in_repovec_mcpd_service` as baselines. Apply generators from
//! `tests_proptest_strategies` to vary comments, whitespace and section order.
//! Pass each variant to `validate_systemd_units` and check that inserting a
//! Quadlet source into one dependency line fails even when all required tokens
//! remain. Check pre-section errors directly with `ParsedUnit::parse`.

use proptest::{prelude::*, test_runner::TestCaseError};

use super::{
    ParsedUnit,
    SystemdUnitError,
    checked_in_repovec_mcpd_service,
    checked_in_repovec_target,
    checked_in_repovecd_service,
    tests_proptest_strategies::{
        comment_line,
        insertion_position,
        malformed_line,
        quadlet_source_name,
        valid_dependency,
        whitespace,
    },
    validate_systemd_units,
};

const TARGET: &str = checked_in_repovec_target();
const DAEMON: &str = checked_in_repovecd_service();
const MCPD: &str = checked_in_repovec_mcpd_service();

/// Swaps the two sections of a checked-in fixture, preserving all its directives.
fn reorder(unit: &str, header: &str) -> Option<String> {
    let (first, rest) = unit.split_once(header)?;
    Some(format!("{header}{rest}\n{first}"))
}

/// Rewrites matching directives, including repeated Requires lines. A missing
/// key fails the property so fixture drift cannot silently disable the edit.
fn rewrite(unit: &str, key: &str, edit: impl Fn(&str) -> String) -> Option<String> {
    let prefix = format!("{key}=");
    let mut matched = false;
    let mut output = String::new();
    for line in unit.lines() {
        if let Some(value) = line.strip_prefix(&prefix) {
            matched = true;
            output.push_str(&edit(value));
        } else {
            output.push_str(line);
        }
        output.push('\n');
    }
    matched.then_some(output)
}

proptest! {
    #[test]
    fn comments_and_blank_lines_are_ignored(
        comment in comment_line(),
        pad in whitespace(),
        position in insertion_position(TARGET),
        count in 0_usize..=4,
    ) {
        let mut lines: Vec<_> = TARGET.lines().collect();
        let extra = format!("{pad}{comment}{}", format!("\n{pad}").repeat(count));
        lines.insert(position, &extra);
        prop_assert_eq!(validate_systemd_units(&lines.join("\n"), DAEMON, MCPD), Ok(()));
    }

    #[test]
    fn section_order_is_irrelevant(target_first in any::<bool>(), service_first in any::<bool>(), pad in whitespace()) {
        let target = reorder(TARGET, "[Install]").ok_or_else(|| TestCaseError::fail("missing Install section"))?;
        let daemon = reorder(DAEMON, "[Service]").ok_or_else(|| TestCaseError::fail("missing Service section"))?;
        let ordered = if target_first { TARGET } else { &target };
        let padded = ordered.lines().map(|line| format!("{pad}{line}{pad}"))
            .collect::<Vec<_>>().join("\n");
        prop_assert_eq!(validate_systemd_units(
            &padded,
            if service_first { &daemon } else { DAEMON },
            MCPD,
        ), Ok(()));
    }

    #[test]
    fn misplaced_properties_are_rejected(key in "[A-Za-z]{1,16}", value in "[^\\n]{0,24}") {
        let line = format!("{key}={value}");
        let contents = format!("{line}\n{DAEMON}");
        prop_assert_eq!(ParsedUnit::parse("repovecd.service", &contents).err(),
            Some(SystemdUnitError::PropertyBeforeSection {
                unit: "repovecd.service", line_number: 1, line: line.trim().to_owned(),
            }));
    }

    #[test]
    fn malformed_lines_before_sections_are_rejected(line in malformed_line(), comment in comment_line()) {
        let contents = format!("{comment}\n\n{line}\n{TARGET}");
        prop_assert_eq!(ParsedUnit::parse("repovec.target", &contents).err(),
            Some(SystemdUnitError::InvalidLine {
                unit: "repovec.target", line_number: 3, line: line.trim().to_owned(),
            }));
    }

    #[test]
    fn dependency_whitespace_preserves_required_tokens(
        pad in whitespace(), left in whitespace(), right in whitespace(),
        separator in r"[ \t]{1,8}", extra in valid_dependency(),
    ) {
        for key in ["Wants", "Requires", "After"] {
            let unit = if key == "Wants" { TARGET } else { MCPD };
            let edited = rewrite(unit, key, |value| {
                let tokens = value.split_whitespace().collect::<Vec<_>>().join(&separator);
                format!("{pad}{key}{pad}={left}{tokens}{separator}{extra}{right}")
            }).ok_or_else(|| TestCaseError::fail("missing dependency directive"))?;
            let result = if key == "Wants" {
                validate_systemd_units(&edited, DAEMON, MCPD)
            } else {
                validate_systemd_units(TARGET, DAEMON, &edited)
            };
            prop_assert_eq!(result, Ok(()));
        }
    }

    #[test]
    fn quadlet_sources_are_rejected_in_any_position(
        source in quadlet_source_name(),
        before in prop::collection::vec(valid_dependency(), 0..5),
        after in prop::collection::vec(valid_dependency(), 0..5),
    ) {
        let tokens = format!("{} {source} {}", before.join(" "), after.join(" "));
        for key in ["Wants", "Requires", "After"] {
            let (unit, name) = if key == "Wants" {
                (TARGET, "repovec.target")
            } else {
                (MCPD, "repovec-mcpd.service")
            };
            let variants = insertions(unit, key, &tokens);
            prop_assert!(!variants.is_empty(), "missing {key} directive");
            for edited in variants {
                let result = if key == "Wants" {
                    validate_systemd_units(&edited, DAEMON, MCPD)
                } else {
                    validate_systemd_units(TARGET, DAEMON, &edited)
                };
                prop_assert_eq!(result, Err(SystemdUnitError::UsesQuadletSourceDependency {
                    unit: name, section: "Unit", key, dependency: source.clone(),
                }));
            }
        }
    }
}

/// Keep every required token and mutate just one occurrence of a repeated key.
fn insertions(unit: &str, key: &str, extra: &str) -> Vec<String> {
    let prefix = format!("{key}=");
    let mut variants = Vec::new();
    for (index, line) in unit.lines().enumerate() {
        let Some(value) = line.strip_prefix(&prefix) else {
            continue;
        };
        let required: Vec<_> = value.split_whitespace().collect();
        for position in 0..=required.len() {
            let mut tokens = required.clone();
            tokens.insert(position, extra);
            let replacement = format!("{prefix}{}", tokens.join(" "));
            variants.push(replace_line(unit, index, &replacement));
        }
    }
    variants
}

fn replace_line(unit: &str, index: usize, replacement: &str) -> String {
    unit.lines()
        .enumerate()
        .map(|(i, original)| if i == index { replacement } else { original })
        .collect::<Vec<_>>()
        .join("\n")
}
