# Examples

```rust
use repovec_systemd_probe::ProbeOutput;

let output = ProbeOutput::new(Some(0), b"ok".to_vec(), Vec::new());
assert_eq!(output.status_code(), Some(0), "the exit status is retained");
assert_eq!(output.expose_stdout(), b"ok", "stdout remains available");
assert!(output.expose_stderr().is_empty(), "stderr is empty");
assert!(output.succeeded(), "status zero indicates success");
```
