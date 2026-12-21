//! Check how `ParsedUnit` interprets generated systemd directives.
//!
//! `parsed.rs` includes this child module with `#[path]`, giving the properties
//! access to private token sets. Check whitespace normalization, section scope,
//! repeated directives, exact dependency tokens and service values. Match
//! `SystemdUnitError` variants to distinguish missing tokens from near matches.

use proptest::{prelude::*, test_runner::TestCaseError};

use super::ParsedUnit;
use crate::appliance::systemd_units::SystemdUnitError;

const UNIT: &str = "property-test.service";

proptest! {
    /// Verifies that arbitrary horizontal whitespace around directive keys and
    /// values is normalized before service directive matching.
    #[test]
    fn service_directive_matching_normalizes_whitespace(
        (key, expected) in service_directive_pair(),
        key_left in whitespace(),
        key_right in whitespace(),
        value_left in whitespace(),
        value_right in whitespace(),
    ) {
        let contents = format!(
            "[Service]\n{key_left}{key}{key_right}={value_left}{expected}{value_right}\n",
        );
        let parsed = parse_valid(&contents)?;

        prop_assert_eq!(parsed.require_service_directive(key, expected), Ok(()));
    }

    /// Verifies that dependency lookup tokenizes every repeated directive value
    /// with `split_whitespace`, so spaces and tabs between units are equivalent.
    #[test]
    fn dependency_matching_tokenizes_repeated_multi_value_directives(
        prefix_tokens in prop::collection::vec(dependency_token(), 0..=3),
        suffix_tokens in prop::collection::vec(dependency_token(), 0..=3),
        first_separator in nonempty_whitespace(),
        second_separator in nonempty_whitespace(),
        leading in whitespace(),
        trailing in whitespace(),
    ) {
        let mut second_line_tokens = suffix_tokens;
        second_line_tokens.insert(0, "qdrant.service");
        let first_line = prefix_tokens.join(&first_separator);
        let second_line = second_line_tokens.join(&second_separator);
        let contents = format!(
            "[Unit]\nRequires={first_line}\nRequires={leading}{second_line}{trailing}\n",
        );
        let parsed = parse_valid(&contents)?;

        prop_assert_eq!(
            parsed.require_dependency("Unit", "Requires", "qdrant.service"),
            Ok(())
        );
    }

    /// Verifies that dependency matching is scoped to the requested
    /// section/key pair and still finds the generated dependency token in any
    /// supported systemd directive shape.
    #[test]
    fn dependency_matching_is_scoped_to_generated_section_key_pairs(
        (section, key, dependency) in dependency_directive_pair(),
        before in dependency_token(),
        after in dependency_token(),
        separator in nonempty_whitespace(),
    ) {
        let contents = format!(
            "[{section}]\n{key}={before}{separator}{dependency}{separator}{after}\n",
        );
        let parsed = parse_valid(&contents)?;

        prop_assert_eq!(parsed.require_dependency(section, key, dependency), Ok(()));
        let is_wrong_section_missing = matches!(
            parsed.require_dependency("Service", key, dependency),
            Err(SystemdUnitError::MissingDependency { section: "Service", .. })
        );
        prop_assert!(is_wrong_section_missing);
    }

    /// Verifies that service directive matching requires exactly one matching
    /// value under `[Service]`; the same key/value under other sections and
    /// duplicate service values are rejected.
    #[test]
    fn service_directive_matching_requires_single_service_value(
        (key, expected) in service_directive_pair(),
        other_section in non_service_section(),
    ) {
        let wrong_section_contents = format!("[{other_section}]\n{key}={expected}\n");
        let wrong_section = parse_valid(&wrong_section_contents)?;
        let is_wrong_section_rejected = matches!(
            wrong_section.require_service_directive(key, expected),
            Err(SystemdUnitError::IncorrectServiceDirective { actual, .. }) if actual.is_empty()
        );
        prop_assert!(is_wrong_section_rejected);

        let duplicate_contents = format!(
            "[Service]\n{key}={expected}\n{key}={expected}\n",
        );
        let duplicate = parse_valid(&duplicate_contents)?;
        let is_duplicate_rejected = matches!(
            duplicate.require_service_directive(key, expected),
            Err(SystemdUnitError::IncorrectServiceDirective { actual, .. })
                if actual == format!("{expected},{expected}")
        );
        prop_assert!(is_duplicate_rejected);
    }

    /// Verifies that a forbidden directive is reported only for the section it
    /// was declared in.
    ///
    /// `RefuseManualStop=` is a `[Unit]` directive. Scoping the absence check to
    /// the wrong section would let the original defect back in, so the section
    /// named in the error must be the section that carried the directive.
    #[test]
    fn absent_directive_is_scoped_to_its_declared_section(
        declared_section in non_service_section(),
        checked_section in non_service_section(),
        value in prop::sample::select(vec!["yes", "no", "true", "false"]),
    ) {
        let contents = format!("[{declared_section}]\nRefuseManualStop={value}\n");
        let parsed = parse_valid(&contents)?;

        let rejected = matches!(
            parsed.require_absent_directive(declared_section, "RefuseManualStop"),
            Err(SystemdUnitError::ForbiddenDirective { section, actual, .. })
                if section == declared_section && actual == value
        );
        prop_assert!(rejected, "declared section must be rejected");

        if checked_section != declared_section {
            let is_other_section_accepted =
                parsed.require_absent_directive(checked_section, "RefuseManualStop").is_ok();
            prop_assert!(is_other_section_accepted);
        }
    }
}

fn parse_valid(contents: &str) -> Result<ParsedUnit, TestCaseError> {
    ParsedUnit::parse(UNIT, contents)
        .map_err(|error| TestCaseError::fail(format!("valid generated unit should parse: {error}")))
}

fn whitespace() -> impl Strategy<Value = String> { r"[ \t]{0,4}" }

fn nonempty_whitespace() -> impl Strategy<Value = String> { r"[ \t]{1,4}" }

fn dependency_token() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "repovecd.service",
        "repovec-mcpd.service",
        "cloudflared.service",
        "repovec.target",
    ])
}

fn dependency_directive_pair() -> impl Strategy<Value = (&'static str, &'static str, &'static str)>
{
    prop::sample::select(vec![
        ("Unit", "Requires", "qdrant.service"),
        ("Unit", "After", "qdrant.service"),
        ("Unit", "Wants", "repovecd.service"),
        ("Unit", "PartOf", "repovec.target"),
        ("Install", "WantedBy", "repovec.target"),
    ])
}

fn service_directive_pair() -> impl Strategy<Value = (&'static str, &'static str)> {
    prop::sample::select(vec![
        ("Type", "exec"),
        ("User", "repovec"),
        ("Group", "repovec"),
        ("WorkingDirectory", "/var/lib/repovec/worktrees/%I"),
        ("Restart", "on-failure"),
        ("RestartSec", "5s"),
        ("StandardOutput", "journal"),
        ("StandardError", "journal"),
    ])
}

fn non_service_section() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec!["Unit", "Install", "Socket"])
}

proptest! {
    /// Compare the full set so neither missing extras nor substring matches pass.
    #[test]
    fn dependency_tokens_match_exactly(
        tokens in prop::collection::vec("extra-[a-z]{1,12}\\.service", 0..8),
        left in whitespace(),
        right in whitespace(),
        separator in nonempty_whitespace(),
    ) {
        let mut expected = tokens.into_iter().collect::<std::collections::BTreeSet<_>>();
        expected.insert("qdrant.service.backup".to_owned());
        let value = expected.iter().cloned().collect::<Vec<_>>().join(&separator);
        for key in ["Wants", "Requires", "After"] {
            let unit = parse_valid(&format!("[Unit]\n{key}={left}{value}{right}\n"))?;
            prop_assert_eq!(&unit.directive_tokens("Unit", key), &expected);
            prop_assert_eq!(unit.require_dependency("Unit", key, "qdrant.service"),
                Err(SystemdUnitError::MissingDependency {
                    unit: UNIT, section: "Unit", key, dependency: "qdrant.service",
                }));
        }
    }
}
