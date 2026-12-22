# Examples

```rust
use repovec_secret_store::SecretName;

let name = SecretName::new("example");
assert_eq!(name.as_str(), "example", "the supplied name is retained");
```
