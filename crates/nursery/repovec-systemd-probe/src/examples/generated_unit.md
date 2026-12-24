# Examples

```rust
use repovec_systemd_probe::GeneratedUnit;

let unit = GeneratedUnit::new("demo.service", "[Service]");
assert_eq!(unit.name(), "demo.service", "the unit name is retained");
assert_eq!(unit.expose_contents(), "[Service]", "the unit text is exposed");
```
