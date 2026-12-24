# Examples

```rust
use repovec_systemd_probe::{GenerationReport, GeneratedUnit, ProbeInvocation,
    ProbeOutput, ProbeStage, ToolEvidence};

let call = ProbeInvocation::new(ProbeStage::QuadletGeneration, "podman", vec![], None);
let evidence = ToolEvidence::new(call, ProbeOutput::new(Some(0), vec![], vec![]));
let report = GenerationReport::new(vec![GeneratedUnit::new("demo.service", "[Service]")],
    evidence, vec![]);
assert_eq!(report.units()[0].name(), "demo.service", "the generated unit is returned");
assert_eq!(report.evidence().status_code(), Some(0), "probe evidence is retained");
assert!(report.diagnostics().is_empty(), "no diagnostics were reported");
assert!(report.is_valid(), "successful generation without errors is valid");
```
