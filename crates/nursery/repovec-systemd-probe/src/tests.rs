//! Focused tests for the probe ports, evidence, and report validity rules.

use proptest::prelude::*;
use repovec_unit_contract::{ArtefactId, Diagnostic, Severity};
use rstest::{fixture, rstest};

use super::{
    GeneratedUnit,
    GenerationReport,
    NativeUnitSource,
    ProbeInvocation,
    ProbeOutput,
    ProbeStage,
    QuadletSource,
    ToolEvidence,
    VerificationReport,
};

#[fixture]
fn evidence(
    #[default(ProbeStage::QuadletGeneration)] stage: ProbeStage,
    #[default(Some(0))] status_code: Option<i32>,
) -> ToolEvidence {
    ToolEvidence::new(
        ProbeInvocation::new(stage, "probe-tool", Vec::new(), Some(String::from("1.0"))),
        ProbeOutput::new(
            status_code,
            b"stdout secret".to_vec(),
            b"stderr secret".to_vec(),
        ),
    )
}

#[fixture]
fn diagnostic(#[default(Severity::Note)] severity: Severity) -> Diagnostic {
    Diagnostic::new(
        "probe-test",
        severity,
        "probe finding",
        ArtefactId::new("fixture"),
    )
}

#[rstest]
#[case::note(Some(0), Some(Severity::Note), true)]
#[case::warning(Some(0), Some(Severity::Warning), true)]
#[case::error(Some(0), Some(Severity::Error), false)]
#[case::failure(Some(1), None, false)]
#[case::interrupted(None, None, false)]
fn report_validity_tracks_exit_status_and_diagnostic_severity(
    #[case] status: Option<i32>,
    #[case] severity: Option<Severity>,
    #[case] expected: bool,
) {
    let findings: Vec<_> = severity.into_iter().map(diagnostic).collect();
    let generation = GenerationReport::new(
        vec![GeneratedUnit::new("demo.service", "[Service]")],
        evidence(ProbeStage::QuadletGeneration, status),
        findings.clone(),
    );
    let verification =
        VerificationReport::new(evidence(ProbeStage::SystemdVerification, status), findings);
    assert_eq!(
        generation.is_valid(),
        expected,
        "generation must respect status and severity"
    );
    assert_eq!(
        verification.is_valid(),
        expected,
        "verification must respect status and severity"
    );
}

#[rstest]
fn reports_expose_their_units_evidence_and_diagnostics(
    #[from(evidence)] generation: ToolEvidence,
    #[from(diagnostic)] note: Diagnostic,
    #[from(evidence)]
    #[with(ProbeStage::SystemdVerification)]
    verification: ToolEvidence,
    #[from(diagnostic)]
    #[with(Severity::Warning)]
    warning: Diagnostic,
) {
    let unit = GeneratedUnit::new("demo.service", "[Service]");
    assert_eq!(
        unit.name(),
        "demo.service",
        "generated unit name is preserved"
    );
    assert_eq!(
        unit.expose_contents(),
        "[Service]",
        "generated unit content is explicitly accessible"
    );
    let report = GenerationReport::new(vec![unit.clone()], generation, vec![note]);
    assert_eq!(
        report.units(),
        &[unit],
        "generated units are retained in order"
    );
    assert_eq!(
        report.evidence().stage(),
        ProbeStage::QuadletGeneration,
        "generation evidence retains the invoking stage"
    );
    assert_eq!(report.diagnostics().len(), 1, "report retains diagnostics");

    let report = VerificationReport::new(verification, vec![warning]);
    assert_eq!(
        report.evidence().stage(),
        ProbeStage::SystemdVerification,
        "verification evidence retains the invoking stage"
    );
    assert_eq!(report.diagnostics().len(), 1, "report retains diagnostics");
}

#[rstest]
fn invocation_evidence_exposes_metadata_and_status() {
    let invocation = ProbeInvocation::new(
        ProbeStage::QuadletGeneration,
        "podman-system-generator",
        vec![
            String::from("--token=do-not-print"),
            String::from("--dryrun"),
        ],
        Some(String::from("6.1.0")),
    );
    let evidence = ToolEvidence::new(
        invocation,
        ProbeOutput::new(Some(0), b"ok".to_vec(), Vec::new()),
    );

    assert_eq!(
        evidence.program(),
        "podman-system-generator",
        "program is preserved"
    );
    assert_eq!(
        evidence
            .arguments()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["--token=do-not-print", "--dryrun"],
        "arguments are preserved"
    );
    assert_eq!(
        evidence.version(),
        Some("6.1.0"),
        "tool version is preserved"
    );
    assert_eq!(evidence.status_code(), Some(0), "exit status is preserved");
    assert!(evidence.succeeded(), "status zero is successful");
    assert_eq!(
        evidence.expose_stdout(),
        b"ok",
        "output is explicitly accessible"
    );
    assert_eq!(
        evidence.expose_stderr(),
        b"",
        "standard error is explicitly accessible"
    );

    let formatted = format!("{:?}", evidence.invocation());
    assert!(
        !formatted.contains("podman-system-generator"),
        "invocation Debug omits the program name"
    );
    assert!(
        !formatted.contains("--token=do-not-print"),
        "invocation Debug omits potentially secret arguments"
    );
    insta::assert_snapshot!(formatted, @"ProbeInvocation { stage: QuadletGeneration }");
    let formatted_evidence = format!("{evidence:?}");
    assert!(
        !formatted_evidence.contains("6.1.0"),
        "tool evidence must omit untrusted version text"
    );
    assert!(
        !formatted_evidence.contains("podman-system-generator"),
        "tool evidence Debug inherits program redaction"
    );
    assert!(
        !formatted_evidence.contains("--token=do-not-print"),
        "tool evidence Debug inherits argument redaction"
    );
}

#[rstest]
fn typed_sources_preserve_identity_and_explicit_content_access() {
    let id = ArtefactId::new("demo.container");
    let quadlet = QuadletSource::new(&id, "[Container]");
    assert_eq!(quadlet.id(), &id, "Quadlet source identity is preserved");
    assert_eq!(
        quadlet.expose_contents(),
        "[Container]",
        "Quadlet content is explicitly accessible"
    );

    let unit = NativeUnitSource::new(&id, "[Service]");
    assert_eq!(unit.id(), &id, "native unit source identity is preserved");
    assert_eq!(
        unit.expose_contents(),
        "[Service]",
        "native unit content is explicitly accessible"
    );
}

proptest! {
    #[test]
    fn only_status_zero_is_successful(status_code in any::<Option<i32>>()) {
        let output = ProbeOutput::new(status_code, Vec::new(), Vec::new());
        prop_assert_eq!(
            output.succeeded(),
            status_code == Some(0),
            "only Some(0) is a successful process status, got {:?}", status_code
        );
    }

    #[test]
    fn source_contents_are_redacted_for_arbitrary_values(suffix in any::<u64>()) {
        let id = ArtefactId::new("fixture");
        let contents = format!("PRIVATE-CONTENT-{suffix}-SENTINEL");
        let quadlet = QuadletSource::new(&id, &contents);
        let native_unit = NativeUnitSource::new(&id, &contents);
        prop_assert!(
            !format!("{quadlet:?}").contains(&contents),
            "Quadlet source Debug must redact supplied content"
        );
        prop_assert!(
            !format!("{native_unit:?}").contains(&contents),
            "native unit source Debug must redact supplied content"
        );
    }
}

#[rstest]
fn output_debug_redacts_raw_tool_buffers(
    #[with(ProbeStage::SystemdVerification, Some(1))] evidence: ToolEvidence,
) {
    let formatted = format!("{evidence:?}");
    assert!(
        !formatted.contains("stdout secret"),
        "tool standard output is absent from Debug output"
    );
    assert!(
        !formatted.contains("stderr secret"),
        "tool standard error is absent from Debug output"
    );
    assert!(
        !formatted.contains(&format!("{:?}", evidence.expose_stdout())),
        "Debug must omit the numeric byte list for standard output"
    );
    assert!(
        !formatted.contains(&format!("{:?}", evidence.expose_stderr())),
        "Debug must omit the numeric byte list for standard error"
    );
}

proptest! {
    #[test]
    fn reports_require_success_and_no_errors(
        status in prop_oneof![Just(Some(0)), any::<Option<i32>>()],
        levels in proptest::collection::vec(
            prop_oneof![Just(Severity::Note), Just(Severity::Warning), Just(Severity::Error)], 0..16
        ),
        bytes in proptest::collection::vec(any::<u8>(), 0..128),
    ) {
        let expected = status == Some(0) && !levels.contains(&Severity::Error);
        let findings: Vec<_> = levels.into_iter().map(diagnostic).collect();
        let generation = GenerationReport::new(Vec::new(),
            evidence(ProbeStage::QuadletGeneration, status), findings.clone());
        let verification = VerificationReport::new(
            evidence(ProbeStage::SystemdVerification, status), findings);
        prop_assert_eq!(generation.is_valid(), expected);
        prop_assert_eq!(verification.is_valid(), expected);
        let hidden = ProbeOutput::new(status, bytes.clone(), bytes.clone());
        let same_lengths = ProbeOutput::new(status, vec![0; bytes.len()], vec![1; bytes.len()]);
        prop_assert_eq!(format!("{hidden:?}"), format!("{same_lengths:?}"));
    }
}
