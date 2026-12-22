# Examples

## Verify a generated unit

A test adapter can supply evidence without invoking a live service manager. The
verifier below simulates a failed check after successful generation.

```rust
use std::convert::Infallible;

use repovec_systemd_probe::*;
use repovec_unit_contract::ArtefactId;

struct Fixture;
impl QuadletGenerator for Fixture {
    type Error = Infallible;
    fn generate(&self, inputs: &[QuadletSource<'_>]) -> Result<GenerationReport, Self::Error> {
        assert_eq!(inputs[0].id().as_str(), "demo.container", "generation receives the container ID");
        assert!(inputs[0].expose_contents().contains("Image="), "the source declares an image");
        let invocation = ProbeInvocation::new(
            ProbeStage::QuadletGeneration,
            "generator",
            vec![],
            Some("1".into()),
        );
        let output = ProbeOutput::new(Some(0), vec![], vec![]);
        assert!(output.succeeded(), "generation exits successfully");
        let unit = GeneratedUnit::new("demo.service", "[Service]");
        Ok(GenerationReport::new(
            vec![unit],
            ToolEvidence::new(invocation, output),
            vec![],
        ))
    }
}

impl SystemdVerifier for Fixture {
    type Error = Infallible;
    fn verify(
        &self,
        inputs: &[NativeUnitSource<'_>],
    ) -> Result<VerificationReport, Self::Error> {
        assert_eq!(inputs[0].id().as_str(), "demo.service", "verification receives the native unit ID");
        assert_eq!(inputs[0].expose_contents(), "[Service]", "the verifier receives service text");
        let invocation = ProbeInvocation::new(
            ProbeStage::SystemdVerification,
            "systemd-analyze",
            vec!["verify".into()],
            None,
        );
        let output = ProbeOutput::new(Some(1), vec![], b"missing command".to_vec());
        Ok(VerificationReport::new(
            ToolEvidence::new(invocation, output),
            vec![],
        ))
    }
}

let id = ArtefactId::new("demo.container");
let input = QuadletSource::new(&id, "[Container]\nImage=example/demo");
let generated = Fixture.generate(&[input])?;
assert!(generated.is_valid(), "generation succeeds");
assert!(generated.diagnostics().is_empty(), "generation emits no findings");
assert_eq!(generated.evidence().version(), Some("1"), "the generator version is recorded");
let unit = &generated.units()[0];
let native_id = ArtefactId::new(unit.name());
let native = NativeUnitSource::new(&native_id, unit.expose_contents());
let checked = Fixture.verify(&[native])?;
assert!(!checked.is_valid(), "failed verification rejects the unit");
assert!(checked.diagnostics().is_empty(), "no diagnostic was parsed");
let evidence = checked.evidence();
assert_eq!(evidence.stage(), ProbeStage::SystemdVerification, "the verification stage is retained");
assert_eq!(evidence.program(), "systemd-analyze", "the verifier is recorded");
assert_eq!(evidence.arguments(), &["verify"], "the verify action is retained");
assert_eq!(evidence.invocation().version(), None, "no version was supplied");
assert_eq!(evidence.invocation().stage(), evidence.stage(), "invocation and evidence agree");
assert_eq!(evidence.output().status_code(), Some(1), "the process exits with failure");
assert_eq!(evidence.status_code(), Some(1), "the status is forwarded");
assert!(!evidence.succeeded(), "failure is reported");
assert!(evidence.expose_stdout().is_empty(), "the verifier writes no stdout");
assert_eq!(evidence.expose_stderr(), b"missing command", "the failure detail is available");
assert_eq!(evidence.output().expose_stdout(), evidence.expose_stdout(), "stdout is forwarded");
assert_eq!(evidence.output().expose_stderr(), evidence.expose_stderr(), "stderr is forwarded");
# Ok::<(), Infallible>(())
```
