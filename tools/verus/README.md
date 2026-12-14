# Verus pin

`VERSION` names the Verus release the proof set is verified with, and
`SHA256SUMS` carries the digest of the release archive for this platform.
`tools/rust-prover-tools/REF` pins the installer and runner; both are consumed
by `make install-verus` and `make verus`, which delegate to `prover-tools` and
contain no download or unpack logic of their own.

Digests are not published by the Verus release process. The recorded digest was
computed locally from the downloaded release asset and verified again by the
pinned installer before the archive was unpacked.

## Bumping the pin

1. Choose the release and download the asset for this platform:

   ```sh
   curl -sSfL -o /tmp/verus.zip \
     https://github.com/verus-lang/verus/releases/download/release/<version>/verus-<version>-x86-linux.zip
   sha256sum /tmp/verus.zip
   ```

2. Write the new version to `VERSION` and the digest row to `SHA256SUMS`.
3. Run `make install-verus`, then `make verus`, and record the verified
   obligation count in the pull request.

The proof files live in `verus/`; `verus/github_token_lifecycle.rs` is the
entry point `make verus` runs.
