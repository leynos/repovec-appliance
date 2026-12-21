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
        assert_eq!(inputs[0].id().as_str(), "demo.container");
        assert!(inputs[0].expose_contents().contains("Image="));
        let invocation = ProbeInvocation::new(
            ProbeStage::QuadletGeneration,
            "generator",
            vec![],
            Some("1".into()),
        );
        let output = ProbeOutput::new(Some(0), vec![], vec![]);
        assert!(output.succeeded());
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
        assert_eq!(inputs[0].id().as_str(), "demo.service");
        assert_eq!(inputs[0].expose_contents(), "[Service]");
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
assert!(generated.is_valid());
assert!(generated.diagnostics().is_empty());
assert_eq!(generated.evidence().version(), Some("1"));
let unit = &generated.units()[0];
let native_id = ArtefactId::new(unit.name());
let native = NativeUnitSource::new(&native_id, unit.expose_contents());
let checked = Fixture.verify(&[native])?;
assert!(!checked.is_valid());
assert!(checked.diagnostics().is_empty());
let evidence = checked.evidence();
assert_eq!(evidence.stage(), ProbeStage::SystemdVerification);
assert_eq!(evidence.program(), "systemd-analyze");
assert_eq!(evidence.arguments(), &["verify"]);
assert_eq!(evidence.invocation().version(), None);
assert_eq!(evidence.invocation().stage(), evidence.stage());
assert_eq!(evidence.output().status_code(), Some(1));
assert_eq!(evidence.status_code(), Some(1));
assert!(!evidence.succeeded());
assert!(evidence.expose_stdout().is_empty());
assert_eq!(evidence.expose_stderr(), b"missing command");
assert_eq!(evidence.output().expose_stdout(), evidence.expose_stdout());
assert_eq!(evidence.output().expose_stderr(), evidence.expose_stderr());
# Ok::<(), Infallible>(())
```
