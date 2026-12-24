# repovec nursery crates

This nested Cargo workspace contains candidate abstractions that require real
production evidence before publication. All packages set `publish = false` and
may make breaking changes without a compatibility period.

The production workspace excludes this directory. Run its gates explicitly:

```console
cargo fmt --manifest-path crates/nursery/Cargo.toml --all -- --check
cargo check --locked --manifest-path crates/nursery/Cargo.toml --workspace --all-targets
cargo clippy --locked --manifest-path crates/nursery/Cargo.toml --workspace \
  --all-targets -- -D warnings
cargo test --locked --manifest-path crates/nursery/Cargo.toml --workspace
RUSTDOCFLAGS='-D warnings' cargo doc --locked --manifest-path crates/nursery/Cargo.toml --workspace --no-deps
RUSTFLAGS='' cargo +1.85.0 check --locked --manifest-path crates/nursery/Cargo.toml --workspace --all-targets
```

The dedicated workflow runs these gates on the repository toolchain and checks
the workspace separately on the declared Rust 1.85 minimum.

See [the nursery guide](../../docs/nursery-crates.md) and
[ADR 0008](../../docs/adrs/adr-0008-manage-extraction-candidates-in-a-nursery.md)
for interface ownership, adoption constraints, and graduation criteria.
