# Examples

```rust
use repovec_secret_store::SecretBytes;

let value = SecretBytes::new(b"fixture".to_vec());
assert_eq!(value.expose(), b"fixture", "borrowing preserves plaintext");
assert_eq!(value.into_exposed(), b"fixture", "consuming returns plaintext");
```
