# Examples

```rust
use repovec_systemd_probe::{ProbeInvocation, ProbeOutput, ProbeStage, ToolEvidence};

let call = ProbeInvocation::new(ProbeStage::SystemdVerification,
    "systemd-analyze", vec!["verify".into()], Some("256.1".into()));
let evidence = ToolEvidence::new(call, ProbeOutput::new(Some(0), b"ok".to_vec(), vec![]));
assert_eq!(evidence.invocation().program(), "systemd-analyze", "the invocation records the verifier");
assert_eq!(evidence.output().status_code(), Some(0), "the output records success");
assert_eq!(evidence.stage(), ProbeStage::SystemdVerification, "the stage is retained");
assert_eq!(evidence.program(), "systemd-analyze", "the program is retained");
assert_eq!(evidence.arguments()[0], "verify", "the arguments are retained");
assert_eq!(evidence.version(), Some("256.1"), "the version is retained");
assert_eq!(evidence.status_code(), Some(0), "the exit status is retained");
assert_eq!(evidence.expose_stdout(), b"ok", "stdout remains available");
assert!(evidence.expose_stderr().is_empty(), "stderr is empty");
assert!(evidence.succeeded(), "successful process evidence is successful");
```
