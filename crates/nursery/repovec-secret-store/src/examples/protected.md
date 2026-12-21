# Examples

```rust
use repovec_secret_store::ProtectedSecret;

let value = ProtectedSecret::new(b"fixture".to_vec());
assert_eq!(value.expose(), b"fixture");
assert_eq!(value.into_exposed(), b"fixture");
```
