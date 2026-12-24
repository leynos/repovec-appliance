//! Unit and generated checks for validation ordering and diagnostic privacy.

use proptest::prelude::*;
use rstest::rstest;

use super::{
    ArtefactId,
    Diagnostic,
    DiagnosticSink,
    DirectiveOccurrence,
    DirectiveValue,
    OccurrenceSource,
    Rule,
    Severity,
    SourceOrigin,
    SourceSpan,
    UnitView,
    validate,
};

struct EmptyUnit;

impl UnitView for EmptyUnit {
    fn occurrences<'view>(
        &'view self,
        _section: &str,
        _directive: &str,
    ) -> Box<dyn Iterator<Item = DirectiveOccurrence<'view>> + 'view> {
        Box::new(std::iter::empty())
    }
}

struct AlwaysFails;

impl Rule for AlwaysFails {
    fn check(
        &self,
        artefact: &ArtefactId,
        _unit: &dyn UnitView,
        diagnostics: &mut dyn DiagnosticSink,
    ) {
        diagnostics.emit(Diagnostic::new(
            "nursery.always-fails",
            Severity::Error,
            "injected failure",
            artefact.clone(),
        ));
    }
}

#[rstest]
fn error_diagnostic_invalidates_report() {
    let artefact = ArtefactId::new("fixture.service");
    let report = validate(&artefact, &EmptyUnit, &[&AlwaysFails]);

    assert!(
        !report.is_valid(),
        "an error diagnostic must invalidate the report"
    );
    assert_eq!(
        report.diagnostics().len(),
        1,
        "the failing rule must emit one diagnostic"
    );
}

#[rstest]
fn occurrence_retains_raw_and_decoded_values() {
    let occurrence = DirectiveOccurrence::new(
        "Service",
        "Environment",
        DirectiveValue::new("KEY=\"two words\"", "KEY=two words"),
        OccurrenceSource::new(SourceOrigin::BaseUnit),
    );

    assert_eq!(
        occurrence.raw_value(),
        "KEY=\"two words\"",
        "the original directive spelling must remain available to trusted adapters",
    );
    assert_eq!(
        occurrence.decoded_value(),
        "KEY=two words",
        "the parser-decoded value must remain available to policy rules",
    );
}

#[rstest]
fn directive_value_and_occurrence_debug_output_redact_sensitive_values() {
    let raw = "Environment=TOKEN=raw-private-value";
    let decoded = "TOKEN=decoded-private-value";
    let value = DirectiveValue::new(raw, decoded);
    let occurrence = DirectiveOccurrence::new(
        "Service",
        "Environment",
        value.clone(),
        OccurrenceSource::new(SourceOrigin::BaseUnit),
    );

    let value_debug = format!("{value:?}");
    let occurrence_debug = format!("{occurrence:?}");

    assert!(
        !value_debug.contains("raw-private-value"),
        "directive value debug output must redact raw content",
    );
    assert!(
        !value_debug.contains("decoded-private-value"),
        "directive value debug output must redact decoded content",
    );
    assert!(
        !occurrence_debug.contains("raw-private-value"),
        "occurrence debug output must redact raw content",
    );
    assert!(
        !occurrence_debug.contains("decoded-private-value"),
        "occurrence debug output must redact decoded content",
    );
    assert_eq!(
        occurrence.raw_value(),
        raw,
        "trusted adapters can still access the original directive",
    );
    assert_eq!(
        occurrence.decoded_value(),
        decoded,
        "policy rules can still access the decoded directive",
    );
}

#[rstest]
fn secret_diagnostic_redacts_every_public_output_view() {
    let diagnostic = Diagnostic::new(
        "nursery.secret",
        Severity::Error,
        "bearer do-not-print",
        ArtefactId::new("fixture.service"),
    )
    .secret();
    let rendered = format!("{diagnostic:?}");
    insta::assert_snapshot!(rendered, @r#"Diagnostic { code: "nursery.secret", severity: Error, message: "REDACTED", artefact: ArtefactId("fixture.service"), span: None, sensitivity: Secret }"#);

    assert_eq!(
        diagnostic.message(),
        "REDACTED",
        "secret message access must redact content"
    );
    assert!(
        !rendered.contains("do-not-print"),
        "debug output must not expose secret content"
    );
}

proptest! {
    #[test]
    fn secret_message_is_redacted_for_arbitrary_text(suffix in any::<String>()) {
        let message = format!("secret-marker-{suffix}");
        let diagnostic = Diagnostic::new(
            "nursery.secret",
            Severity::Error,
            message.clone(),
            ArtefactId::new("fixture.service"),
        ).secret();

        prop_assert_eq!(diagnostic.message(), "REDACTED", "secret-derived messages must always be redacted");
        prop_assert!(
            !format!("{diagnostic:?}").contains("secret-marker-"),
            "debug output must omit the secret input",
        );
    }

    #[test]
    fn public_message_is_preserved_for_arbitrary_text(message in any::<String>()) {
        let diagnostic = Diagnostic::new(
            "nursery.public",
            Severity::Note,
            message.clone(),
            ArtefactId::new("fixture.service"),
        );

        prop_assert_eq!(diagnostic.message(), message.as_str(), "public messages must be preserved");
    }

    #[test]
    fn source_span_constructor_preserves_order(start in any::<usize>(), end in any::<usize>()) {
        let span = SourceSpan::new(start, end);

        prop_assert_eq!(span.is_some(), start <= end, "only ordered offsets form a source span");
        if let Some(span) = span {
            prop_assert!(span.start() <= span.end(), "constructed spans must have ordered offsets");
            prop_assert_eq!(span.len(), span.end() - span.start(), "span length must match its offsets");
        }
    }
}

struct Emit(Severity, usize);

impl Rule for Emit {
    fn check(&self, id: &ArtefactId, _: &dyn UnitView, sink: &mut dyn DiagnosticSink) {
        for suffix in ["first", "second"] {
            sink.emit(Diagnostic::new(
                "order",
                self.0,
                format!("{}-{suffix}", self.1),
                id.clone(),
            ));
        }
    }
}

proptest! {
    #[test]
    fn rules_accumulate_in_order(levels in proptest::collection::vec(
        prop_oneof![Just(Severity::Note), Just(Severity::Warning), Just(Severity::Error)], 0..24
    )) {
        let id = ArtefactId::new("test.service");
        let rules: Vec<_> = levels.iter().enumerate().map(|(i, &level)| Emit(level, i)).collect();
        let refs: Vec<_> = rules.iter().map(|rule| rule as &dyn Rule).collect();
        let report = validate(&id, &EmptyUnit, &refs);
        prop_assert_eq!(report.is_valid(), !levels.contains(&Severity::Error), "only errors invalidate the report");
        let messages: Vec<_> = report.into_diagnostics().into_iter()
            .map(|d| d.message().to_owned()).collect();
        let expected: Vec<_> = (0..levels.len())
            .flat_map(|i| [format!("{i}-first"), format!("{i}-second")]).collect();
        prop_assert_eq!(messages, expected, "rules emit findings in order");
    }
}

#[rstest]
fn drop_in_location_reaches_the_finding() -> Result<(), &'static str> {
    let span = SourceSpan::new(4, 8).ok_or("ordered span rejected")?;
    let occurrence = DirectiveOccurrence::new(
        "Service",
        "Environment",
        DirectiveValue::new("A=B", "A=B"),
        OccurrenceSource::new(SourceOrigin::DropIn).with_span(span),
    );
    assert_eq!(
        occurrence.origin(),
        SourceOrigin::DropIn,
        "the occurrence retains its drop-in origin"
    );
    assert_eq!(
        occurrence.span(),
        Some(span),
        "the occurrence retains its range"
    );
    let id = ArtefactId::new("override.conf");
    let finding = Diagnostic::new("env", Severity::Warning, "check environment", id.clone())
        .with_span(span)
        .secret();
    assert_eq!(
        finding.span(),
        occurrence.span(),
        "the finding points to the occurrence"
    );
    assert_eq!(
        finding.artefact(),
        &id,
        "the finding identifies its artefact"
    );
    assert_eq!(
        finding.code(),
        "env",
        "the code identifies the environment rule"
    );
    assert_eq!(
        finding.sensitivity(),
        super::Sensitivity::Secret,
        "environment values require redaction"
    );
    Ok(())
}
