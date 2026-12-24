# Examples

```rust
use repovec_systemd_probe::{ProbeInvocation, ProbeOutput, ProbeStage, ToolEvidence,
    VerificationReport};

let call = ProbeInvocation::new(ProbeStage::SystemdVerification,
    "systemd-analyze", vec!["verify".into()], None);
let evidence = ToolEvidence::new(call, ProbeOutput::new(Some(0), vec![], vec![]));
let report = VerificationReport::new(evidence, vec![]);
assert_eq!(report.evidence().program(), "systemd-analyze", "evidence is retained");
assert!(report.diagnostics().is_empty(), "no diagnostics were reported");
assert!(report.is_valid(), "successful verification without errors is valid");
```
