# Users guide

This guide is for contributors and operators who need to understand the
user-visible behaviour of repovec-appliance and its repository automation. It
focuses on what a user can expect to happen, not on the internal crate layout.

## Development build tools

> **Migration note (0.2.0).** The development workflow now requires the
> pinned `mold` linker. After updating to 0.2.0, run
> `make install-build-tools` once before the local gates. Without it,
> `make build`, `make test`, and the other standard targets stop with an
> installation hint instead of falling back to the platform linker.

The development workflow uses the pinned `mold` linker and the parallel `rustc`
frontend. Both are the default for development builds, so install the tools
once before running the local gates:

```sh
make install-build-tools
```

The command downloads the `mold` release pinned in `tools/mold/VERSION`
(currently `2.41.0`), verifies it against `tools/mold/SHA256SUMS`, unpacks it
under `$HOME/.local`, and installs the nightly toolchain named in
`rust-toolchain.toml`. Set `BUILD_TOOLS_PREFIX` to install somewhere else, and
export it for the check as well so both commands look at the same prefix:

```sh
export BUILD_TOOLS_PREFIX="$HOME/.local/repovec-tools"
make install-build-tools
make check-build-tools
```

`mold` is required on Linux only. Other platforms keep their platform linker:
the preflight skips its `mold` check there, but its `rustup` and pinned
toolchain checks still run and can fail. Verify an installation, and see which
component is missing or mismatched, with:

```sh
make check-build-tools
```

The preflight runs automatically before `make build`, `make test`, `make lint`,
`make typecheck`, `make validate-systemd`, and `make build-docs-gate-helper`.
Release builds are the deliberate exception: `make release` skips the
development standard and does not need the tools, so a release packager does
not have to install them.

## Running the test gates

`make test` runs the workspace's Rust tests and then its doctests, in that
order, and stops at the first rejection. A failing unit test is reported with
nextest's own exit code rather than being masked by the step that follows.

The doctest step must also find doctests. Cargo exits successfully when it
collects none, so the runner sums the passing counts in Cargo's harness
summaries and rejects a run that reported zero. The rejection names the gate
and exits 1, so an empty run is visible instead of passing silently. The count
is taken across every test binary, so a crate with no doctests does not fail a
workspace whose other crates have them.

## Documentation gate decisions

When a change reaches continuous integration (CI), the workflow decides whether
documentation validation is required and whether Mermaid diagram validation
should also run. The decision is based on the changed-file list, whether any
documentation-tooling configuration changed, and, for Markdown files, whether
the current file contents contain Mermaid diagrams.

Figure 1. Accessible flow diagram showing how the CI policy decides whether the
documentation gate and Mermaid validation are required from the changed-file
list, including the conservative fallback path used when the list is empty or
malformed.

```mermaid
flowchart TD
    Start["Start<br/>Receive_changed_file_list"] --> Validate[Validate_input_list]

    Validate --> IsEmpty{List_empty_or_malformed?}
    IsEmpty -->|Yes| Fallback[Apply_safe_default_policy]
    IsEmpty -->|No| Classify[Classify_changes_by_path]

    Classify --> DocsOnly{Only_documentation_inputs_changed?}
    DocsOnly -->|Yes| RequireDocs[Set docs_gate_required = true]
    DocsOnly -->|No| MixedOrCode[Mixed_or_code_only_changes]

    MixedOrCode --> HasDocs{Any_documentation_inputs_changed?}
    HasDocs -->|Yes| RequireDocs
    HasDocs -->|No| SkipDocs[Set docs_gate_required = false]

    RequireDocs --> CheckNixie{Mermaid_or_conservative_path?}
    CheckNixie -->|Yes| RequireNixie[Set nixie_required = true]
    CheckNixie -->|No| SkipNixie[Set nixie_required = false]

    Fallback --> Output["Emit_policy_output<br/>with_safe_defaults"]
    SkipDocs --> SkipNixie

    RequireNixie --> Output
    SkipNixie --> Output

    Output --> End["End<br/>Workflow_consumes_flags"]
```

In practice, the current policy behaves as follows:

- If the changed-file list is unavailable, CI runs both the documentation gate
  and Mermaid validation as a safe default.
- If no documentation inputs changed, the documentation gate is skipped.
- If Markdown files changed, the documentation gate runs.
- If documentation-tooling configuration changed, the documentation gate and
  Mermaid validation both run as a conservative default.
- Mermaid validation runs only when one of the changed Markdown files contains
  a Mermaid diagram, or when the workflow takes that conservative fallback.

The CI workflow publishes these decisions as stable flags so the `docs-gate`
job can stay required even when it skips documentation-specific work. When the
workflow takes the conservative Mermaid path because a file could not be read,
it also publishes which files triggered that fallback.

## GitHub device-flow authentication

repovec-appliance authenticates to GitHub using OAuth device flow. This lets an
operator authorize the appliance over SSH without opening a browser on the VM.
The appliance requests a device code, shows the verification URL and user code,
then polls GitHub until the user approves the request, denies it, or the code
expires.

During login, the operator-visible values are:

- verification URL: `https://github.com/login/device`
- user code: the short code to enter in GitHub's browser flow

The token polling loop respects GitHub's polling interval and handles the
standard device-flow terminal responses:

- `slow_down`: wait longer before the next poll.
- `access_denied`: stop the login attempt because the user denied access.
- `expired_token`: stop the login attempt because the device code expired.

The credential pair is encrypted at rest in
`/etc/repovec/github-oauth-token.cred`. Operators should treat that file as
secret material even though it is encrypted. The encrypted credential is bound
to the appliance through `systemd-creds` using the credential name
`repovec-github-oauth-token`. The decrypted record is a versioned document that
holds the access and refresh secrets, the advertised lifetimes, the last
recorded clock observation, the durable lifecycle status, and a random
credential generation.

### Token expiry, refresh, and reauthentication

GitHub may issue an expiring access token together with a refresh token. The
appliance uses the lifetimes GitHub reports; it does not assume a fixed
eight-hour or six-month lifetime and does not guess from token prefixes. When
the stored access token reaches its known deadline, or GitHub rejects it with
an authenticated `401`, the control plane refreshes it once when a usable
refresh credential exists and otherwise starts one device authorization. A
`403`, a rate limit, a `5xx`, or a transport failure is never treated as proof
that the token expired.

Refresh rotates both secrets: once the exchange succeeds, the previous pair
stops working. The appliance therefore records a durable refresh intent before
sending the request. A lost response, a failed local commit, or a restart that
finds an unfinished refresh requires a fresh login instead of replaying a
possibly consumed refresh credential. Every committed access token carries a
random generation, so a rejection reported by another process retires only the
credential it actually used.

A credential written by a release before `2.1.2` is a bare bearer. It is
migrated to the versioned record after a successful live validation. Migrating
is one-way: downgrading to an older release requires logging in again.

### Lifecycle events

Lifecycle transitions are written to the journal through the appliance's
structured `tracing` output: `token_loaded`, `token_expired`, `token_rejected`,
`refresh_started`, `refresh_succeeded`, `refresh_failed`,
`reauthentication_required`, `token_stored`, `token_rejection_stale`, and
`token_rejection_unrecorded`. Each event names the credential generation and a
bounded reason or outcome. No event contains an access token, refresh token,
device code, user code, authorization header, or upstream error body.

Repository listing in `--user-store` mode uses the same lifecycle source as
every other consumer. It may refresh silently, never prompts, and reports
reauthentication required as a credential failure (exit status 3) when the
stored credential needs a fresh login. Set `REPOVEC_GITHUB_CLIENT_ID` for the
example to allow a refresh exchange. Without it, an unexpired credential is
still validated against GitHub; an expired credential that cannot refresh
reports reauthentication required, while an expired credential with a refresh
credential reports a configuration failure and keeps its stored record intact
so it can be retried once the client identifier is supplied.

Roadmap item `2.1.1` provided the runtime client, encrypted token-store
adapter, and mock-server test binary; roadmap item `2.1.2` adds the lifecycle
source described here. The interactive TUI login screen is a later roadmap item
and will call this authentication surface.

## GitHub repository listing

repovec-appliance can enumerate the repositories one GitHub principal can see.
Listing is read-only: it sends no GitHub mutation and persists no result. The
operator-visible surface today is the diagnostics example
`list_github_repositories`; the TUI and `repovectl` call the same library
composition in later roadmap items.

<!-- tested-example: users-guide-github-repository-listing -->
```bash
cargo run -p repovecd --example list_github_repositories -- \
    --user-store /etc/repovec
cargo run -p repovecd --example list_github_repositories -- --help
```

### Credential modes

Exactly one credential mode is required:

- `--user-store <DIR>` obtains the stored user credential through the
  lifecycle operation, below the named directory (production: `/etc/repovec`).
  It lists the repositories that user can see: owned, collaborator, and
  organization-member repositories. It may refresh an expired credential
  silently when `REPOVEC_GITHUB_CLIENT_ID` names the OAuth app, never prompts,
  and reports reauthentication required as a credential failure (exit status
  3). Without that environment variable, an unexpired credential is validated
  and an expired credential with refresh material fails as a configuration
  error without retiring the stored record.
- `--installation-token-stdin` reads an already-issued GitHub App installation
  access token from standard input. It lists the repositories that installation
  was granted. Issuing and refreshing installation tokens is separate work;
  obtain a token from GitHub App tooling and pipe it in.

The installation token is read as one line, at most 16 KiB. A single trailing
`\r\n` or `\n` is accepted; an empty value, interior whitespace, a second line,
or more than 16 KiB is rejected before any request is sent. Never pass a token
as a command-line argument, write it to a log, or paste it into a shared shell
transcript.

### Output and exit status

Standard output carries exactly one `owner/name` line per repository, in API
page order, and only after the complete traversal succeeded. The command holds
every observation until then, so a failure before writing begins leaves
standard output empty: a partial list must not look like a complete one. Once
writing has begun, a write failure can leave the lines already written in
place, so a consumer should accept the listing only when the command exits 0. A
repository observed twice is listed twice.

- Exit 0: success, including an empty listing (empty standard output).
- Exit 2: usage error.
- Exit 3: no credential could be acquired; no repository-listing request was
  sent. Credential validation or refresh may already have contacted GitHub.
- Exit 4: the listing failed, including a rejected credential, a forbidden
  request, rate limiting, a transport failure, a malformed response or
  continuation, a repeated page, or an exhausted budget.
- Exit 5: writing the observations failed. Standard output can hold the lines
  written before the failure, because a stream cannot be rolled back.
- Exit 6: writing the failure diagnostic failed.

Standard error carries a sanitized diagnostic naming a stable failure category
and, where one exists, the operator recovery step: sign in again for a rejected
user credential, supply a fresh installation token for a rejected installation
credential, or wait before retrying. A rate-limit diagnostic reports the delay
GitHub supplied, or states that GitHub supplied no retry metadata — a secondary
limit can arrive with neither `Retry-After` nor a reset time. A `403` that
carries no rate-limit evidence is reported as a permission refusal instead, so
it is not mistaken for a wait. The diagnostic never contains the credential or
any part of GitHub's error text.

The example also installs a structured event subscriber at `INFO` that writes
the run's start, completion, and failure events to standard error, including
the principal kind, accepted page and record counts, elapsed time, and the
sanitized failure category. Standard output stays reserved for `owner/name`
lines, so the events never disturb a consumer that reads the listing alone.

### Resource limits

Each traversal is bounded to 10 000 pages, 1 000 000 records, 8 MiB per
response body, 64 MiB of cumulative response bytes, 16 KiB per Link header
value, and 16 KiB per retained continuation identity. Exceeding a budget fails
the listing rather than returning a truncated result. A continuation is
followed only while it stays on the original origin and path.

### Not a snapshot

The listing is not an atomic snapshot of GitHub. If repository access changes
while pages are being fetched, the result can miss a repository that became
visible after an earlier page was fetched, or repeat one that moved between
pages. Treat the observations as evidence from an interval rather than an
authoritative global inventory, and keep reconciliation policy in its own
workstream.

## Qdrant service

repovec-appliance ships Qdrant as an appliance-internal Podman Quadlet.
Operators should treat it as a local dependency of the appliance rather than a
general-purpose network service.

The checked-in Quadlet is installed to
`/etc/containers/systemd/qdrant.container`. It tracks the official Qdrant
`docker.io/qdrant/qdrant:v1` image stream and enables `AutoUpdate=registry` so
the systemd-managed container can participate in Podman's registry-based
auto-update flow within the current major version.

Qdrant's REST and gRPC ports are published only on loopback:

- REST: `127.0.0.1:6333`
- gRPC: `127.0.0.1:6334`

Persistent vector storage lives at `/var/lib/repovec/qdrant-storage` on the
host and is mounted into the container at `/qdrant/storage`. The mount uses an
explicit `:Z` SELinux relabel so the rootful Podman service can write to the
directory on enforcing hosts.

Qdrant requires an API key. On first boot, `repovec-qdrant-api-key.service`
generates a random raw key at `/etc/repovec/qdrant-api-key`, restricts the file
to `repovec:repovec` with mode `0400`, and refreshes the rootful Podman secret
`repovec-qdrant-api-key`. The Qdrant Quadlet injects that Podman secret as
`QDRANT__SERVICE__API_KEY` inside the container.

Operators can inspect service state without printing the key:

```sh
systemctl status repovec-qdrant-api-key.service qdrant.service
journalctl -u repovec-qdrant-api-key.service
stat -c '%U:%G %a %n' /etc/repovec/qdrant-api-key
podman secret inspect repovec-qdrant-api-key
```

Local clients authenticate by reading the key as the `repovec` user and sending
it in Qdrant's `api-key` header:

```sh
sudo -u repovec sh -c \
  'api_key="$(cat /etc/repovec/qdrant-api-key)"
  curl --config - http://127.0.0.1:6333/collections <<EOF
header = "api-key: ${api_key}"
EOF'
```

Requests to Qdrant without the `api-key` header are rejected.

### Qdrant liveness at daemon startup

`repovecd` and `repovec-mcpd` validate Qdrant before they continue startup.
Each daemon reads `/etc/repovec/qdrant-api-key`, connects to Qdrant gRPC at
`http://127.0.0.1:6334`, checks the gRPC health service, and performs a
read-only authenticated collection-list request. This proves both process
readiness and API-key validity.

If the liveness check fails, the daemon exits immediately with status `1`.
Inspect service state and journals without printing the key:

```sh
systemctl status qdrant.service repovecd.service repovec-mcpd.service
journalctl -u qdrant.service --no-pager | tail -40
journalctl -u repovecd.service --no-pager | tail -40
journalctl -u repovec-mcpd.service --no-pager | tail -40
stat -c '%U:%G %a %n' /etc/repovec/qdrant-api-key
```

Common failure classes are missing or unreadable API-key file, empty or invalid
key material, Qdrant not listening on `127.0.0.1:6334`, Qdrant taking longer
than the configured probe timeout, and authentication failure. Regenerate or
repair the key file and Podman secret only when the journal points to an
API-key problem; connection failures normally require inspecting
`qdrant.service`.

### Qdrant API-key provisioning behaviour

#### `REPOVEC_DEBUG` environment variable

Setting `REPOVEC_DEBUG=1` enables debug-level log lines emitted to stderr by the
`repovec-qdrant-api-key` helper.  When enabled, the helper logs lock
acquisition and release events alongside other diagnostic output.  This
variable is intended for troubleshooting only.  It must not be set in
production systemd service units, and the default behaviour (no debug output)
is safe for production.

#### Flock-based serialization

The `repovec-qdrant-api-key` helper serializes all mutable operations behind an
exclusive `flock` on `/etc/repovec/repovec-qdrant-api-key.lock`.  Concurrent
invocations block until the lock is available, preventing races between user
creation, directory creation, secret inspection, key generation, and secret
creation.  The lock file is owned by `root:root` and resides in `/etc/repovec`,
a root-owned directory with mode `0750` that is not world-writable.  This
ensures that an unprivileged process cannot substitute the lock file to
interfere with serialization.

#### Fail-closed secret-removal behaviour

If `podman secret rm` fails for any reason other than the secret being in use,
the helper exits non-zero.  The caller (systemd) sees a unit failure rather
than silently continuing with stale credentials.  When the removal fails
because the secret is in use (`podman secret rm` reports "in use"), the helper
exits zero because the existing secret remains valid and does not need to be
replaced.  This fail-closed invariant ensures that an unexpected removal error
never results in the Qdrant Quadlet running with an outdated or missing API key.

### Qdrant Quadlet validation diagnostics

`repovec_core::appliance::qdrant_quadlet` exposes `validate_qdrant_quadlet` and
the public `QdrantQuadletError` type for checking the packaged Quadlet
contract. The validator reports the first contract violation it finds. Display
strings are stable operator diagnostics and use these formats:

The validator is a static contract check. It does not emit tracing spans, logs,
or metrics itself; callers should log or count the returned
`QdrantQuadletError` when they need runtime observability.

- `InvalidLine`: `invalid quadlet line {line_number}: {line}`.
- `PropertyBeforeSection`:
  `quadlet property before section on line {line_number}: {line}`.
- `MissingImage`: `missing Image= entry in [Container]`.
- `ImageNotFullyQualified`:
  `image reference must be fully qualified and tagged: {image}`.
- `UnexpectedImage`:
  `image reference must remain docker.io/qdrant/qdrant:v1: {image}`.
- `MissingRestPort`: `missing PublishPort=6333 in [Container]`.
- `MissingGrpcPort`: `missing PublishPort=6334 in [Container]`.
- `PortNotBoundToLoopback`:
  `port {port} must be published on 127.0.0.1 only: {publish_port}`.
- `MissingStorageMount`: `missing persistent Qdrant storage mount`.
- `IncorrectStorageSource`:
  `storage source must be /var/lib/repovec/qdrant-storage: {source}`.
- `IncorrectStorageTarget`:
  `storage target must be /qdrant/storage: {target}`.
- `MissingSelinuxRelabel`:
  `storage mount must include SELinux relabel :Z: {volume}`.
- `MissingAutoUpdate`: `missing AutoUpdate= entry in [Container]`.
- `IncorrectAutoUpdate`: `AutoUpdate must remain registry: {auto_update}`.
- `MissingApiKeyProvisioningDependency`:

  ```text
  missing {directive}=repovec-qdrant-api-key.service dependency for Qdrant API-key provisioning
  ```

- `IncorrectApiKeyProvisioningDependency`:

  ```text
  {directive} must include repovec-qdrant-api-key.service for Qdrant API-key provisioning: {dependency}
  ```

- `MissingUnitDependency`:
  `missing {directive}={expected} dependency`. Reported when a required
  dependency other than the API-key oneshot, currently
  `repovec-provision.service`, is absent.
- `IncorrectUnitDependency`:
  `{directive} must include {expected}: {actual}`. Reported when such a
  dependency names the wrong unit.

- `MissingApiKeySecret`:
  `missing Secret=repovec-qdrant-api-key,type=env,target=QDRANT__SERVICE__API_KEY`.
- `IncorrectApiKeySecret`:

  ```text
  Qdrant API-key secret must be repovec-qdrant-api-key,type=env,target=QDRANT__SERVICE__API_KEY: {secret}
  ```

- `InlineApiKeyEnvironmentDisallowed`:
  `Qdrant API keys must use a Podman secret, not inline Environment=<redacted>`.

## MCP bridge daemon

`repovec-mcpd` runs the same startup checks as `repovecd` and then serves the
Model Context Protocol (MCP) Streamable HTTP endpoint on `127.0.0.1:8080`.

- POST `/mcp` is the only accepted method. A request is answered with one JSON
  object, or with a request-scoped Server-Sent Events (SSE) stream when the
  backend reports progress.
- Once a request is admitted, the endpoint serves MCP 2026-07-28 and the
  earlier Streamable HTTP revisions 2025-03-26, 2025-06-18, and 2025-11-25.
  Earlier clients complete `initialize`; neither era receives an
  `Mcp-Session-Id`, and GET and DELETE return 405. There is no standalone
  stream, protocol session, or stream replay.
- The shipped daemon refuses every MCP request, including GET and DELETE, with
  503 until authentication, Origin policy, and a real backend are wired by
  roadmap items 4.1.2, 4.1.3, 4.2, and 4.3. There is no configuration that
  opens the endpoint.
- SIGINT or SIGTERM stops accepting connections and ends open response streams.
- Run the daemon with `RUST_LOG=repovec_mcpd=debug` to collect endpoint
  diagnostics. The debug events report a dropped progress update and whether
  request cancellation reached the backend, using bounded fields only; the
  developers' guide lists their names and collection path.

The listener is loopback-only, and the POST body limit is 1 MiB. Remote,
authenticated corpus access is not available yet; do not expose the port.

## Appliance systemd target

repovec-appliance ships a base systemd target and static daemon service files
under `packaging/systemd/`:

- `repovec.target`
- `repovecd.service`
- `repovec-mcpd.service`
- `repovec-grepai@.service`
- `repovec-provision.service`

Install these files to `/etc/systemd/system/`, then reload systemd:

```sh
sudo install -m 0644 packaging/systemd/repovec.target /etc/systemd/system/repovec.target
sudo install -m 0644 packaging/systemd/repovecd.service /etc/systemd/system/repovecd.service
sudo install -m 0644 packaging/systemd/repovec-mcpd.service /etc/systemd/system/repovec-mcpd.service
sudo install -m 0644 packaging/systemd/repovec-grepai@.service /etc/systemd/system/repovec-grepai@.service
sudo install -m 0644 packaging/systemd/repovec-provision.service /etc/systemd/system/repovec-provision.service
sudo install -m 0644 packaging/tmpfiles.d/repovec.conf /usr/lib/tmpfiles.d/repovec.conf
sudo install -m 0644 packaging/sysusers.d/repovec.conf /usr/lib/sysusers.d/repovec.conf
sudo systemctl daemon-reload
```

The target wants `qdrant.service`, `repovecd.service`, `repovec-mcpd.service`,
`cloudflared.service`, and `repovec-provision.service`. The Qdrant service name
is the generated systemd unit from the installed
`/etc/containers/systemd/qdrant.container` Quadlet; dependent services must use
`qdrant.service`.

`repovec-grepai@.service` is the template used for future per-repository
indexer instances. It runs `grepai watch` as the `repovec` user, sets
`HOME=/var/lib/repovec`, works in `/var/lib/repovec/worktrees/%I`, and writes
stdout and stderr to journald. Later reconciliation work creates and manages
concrete instances; operators should not expect installing the template alone
to start indexers.

`repovec-provision.service` is a oneshot that runs `systemd-sysusers` on
`/usr/lib/sysusers.d/repovec.conf` and then `systemd-tmpfiles --create` on
`/usr/lib/tmpfiles.d/repovec.conf`, so the `repovec` system user and the data
directory tree exist before any dependent service starts — including on a
freshly installed host that has not been rebooted. Every dependent service
declares `Requires=repovec-provision.service`, the oneshot's `Before=` line
orders it ahead of those services, and `repovec.target` activates it. The
`Requires=` directive is what makes provisioning mandatory: ordering on its own
does not prevent a dependent service from starting when provisioning fails. The
requirement is what makes the appliance fail closed on a host where the
`repovec` user or the data tree could not be created. `systemd-sysusers`
creates the account record but not the home directory; the `tmpfiles.d` asset
creates the tree. Re-running the tools creates missing declarations and does
not empty populated directories. It does not correct an existing `repovec`
account or repair misowned existing children; those conditions require an
operator to correct the account or child ownership separately.

The provisioning oneshot returns to inactive after success. Restarting
`repovec.target` therefore runs it again, providing a supported way to reapply
the account and directory declarations after updating the assets or repairing
directory drift:

```sh
sudo systemctl restart repovec.target
```

To reapply provisioning directly, restart its unit. Systemd also restarts
active consumers because they require this unit:

```sh
sudo systemctl restart repovec-provision.service
```

Enable and start the appliance service group with:

```sh
sudo systemctl enable repovec.target
sudo systemctl start repovec.target
```

> **Note:** `repovecd` and `repovec-mcpd` validate the checked-in systemd unit
> contract, then the live directory-layout contract, then Qdrant liveness at
> startup before doing any other work. If validation fails, the daemon exits
> immediately with a non-zero exit code.
> Inspect the journal with
> `journalctl -u repovecd.service --no-pager | tail -20` or
> `journalctl -u repovec-mcpd.service --no-pager | tail -20`; the error message
> identifies the violated unit contract, the directory-layout violation (with
> the offending path), or the Qdrant liveness condition. This validation does
> not prove that the host has `/usr/bin/grepai`, concrete worktrees, or a
> compatible systemd version.

Starting the target may fail until these prerequisites are present on the host:

- The `repovec` system user exists and matches the checked-in unit contract.
- `/etc/repovec/qdrant-api-key` has been provisioned with the Qdrant API key
  and can be read by the daemon services.
- The required daemon binaries, `repovecd` and `repovec-mcpd`, exist at the
  paths referenced by the unit files.
- `qdrant.service` can start and accept authenticated gRPC requests before the
  bounded daemon readiness wait expires.

If any prerequisite is missing, the target fails closed instead of starting
partially configured services.

## Directory layout and ownership contract

The appliance provisions a private on-disk tree owned by the `repovec` service
account. `repovec-provision.service` creates and enforces these directories at
target start, and both daemons verify them again at startup:

| Path                              | Owner             | Mode   |
| --------------------------------- | ----------------- | ------ |
| `/var/lib/repovec`                | `repovec:repovec` | `0700` |
| `/var/lib/repovec/git-mirrors`    | `repovec:repovec` | `0700` |
| `/var/lib/repovec/worktrees`      | `repovec:repovec` | `0700` |
| `/var/lib/repovec/.grepai`        | `repovec:repovec` | `0700` |
| `/var/lib/repovec/qdrant-storage` | `root:root`       | `0700` |
| `/etc/repovec`                    | `root:repovec`    | `0750` |

The data tree holds private repository mirrors, worktrees, and derived indexes.
These directories are intentionally **not** world- or group-readable: only the
`repovec` service account (via owner access), root, and — for
`qdrant-storage` — the rootful Podman Qdrant container may touch them.
`qdrant-storage` stays `root:root` because Qdrant runs as uid 0 under rootful
Podman and is the only filesystem accessor; the daemons reach Qdrant over
loopback gRPC only.

`/etc/repovec` holds secrets. It is `0750 root:repovec`: root owns the
directory so the `repovec` user can read but cannot change directory
permissions or replace secret files; the files themselves are
`0400 repovec:repovec`. The directory is provisioned by the
`repovec-qdrant-api-key` helper, not by the `tmpfiles.d` asset — `/etc/repovec`
has exactly one provisioning authority.

Operators must not loosen these modes or change the ownership or group. A
loosened mode or a re-owned directory is a confidentiality violation, and the
daemons refuse to start when the live ownership, group, or confidentiality
check on any of these directories fails. Restore the documented mode and
owner/group (or recreate the directory) and restart the target; see the startup
logging section below for the diagnostic shape.

The `repovec` system user itself is declared by the sysusers asset with home
`/var/lib/repovec` and shell `/usr/sbin/nologin` (a locked, non-interactive
shell). No numeric uid/gid is pinned; `systemd-sysusers` allocates the account.

### Startup validation logging

Both `repovecd` and `repovec-mcpd` validate their checked-in systemd unit
contracts, then the live directory-layout contract, then Qdrant liveness at
startup before starting any async work. The outcomes are observable in the
systemd journal:

**Success** — a `TRACE`-level event followed by a `DEBUG`-level confirmation:

```text
TRACE systemd unit contract validated
DEBUG systemd unit contract validated at daemon startup
```

**Failure** — an `ERROR`-level event with structured fields identifying the
violating unit and the nature of the failure, followed by a non-zero process
exit:

```text
ERROR systemd unit contract violation — aborting startup
  unit=repovecd.service
  error=repovecd.service is missing [Service]
```

The `unit` field contains the logical systemd unit name (e.g.
`repovecd.service`) and the `error` field contains the human-readable
description of the contract violation. The Qdrant Quadlet validator emits
`INFO`, `WARN`, and `ERROR` events; use a target-scoped filter such as
`RUST_LOG=repovec_core::qdrant_quadlet=info` to inspect those validation
events. The systemd unit validator emits `TRACE`, `DEBUG`, and `ERROR` events;
use `RUST_LOG=repovec_core::systemd_units=trace` when startup ordering or
unit-contract diagnostics require the lower-level trace.

**Directory-layout failure** — an `ERROR`-level event with the violating path,
followed by a non-zero process exit:

```text
ERROR live directory layout violation - aborting startup
  path=/var/lib/repovec/worktrees
  error=/var/lib/repovec/worktrees must be owned by repovec (uid 998): uid 0
```

The `path` field names the directory whose ownership, group, mode, type, or
presence violates the contract; the `error` field states the expected value and
the account or mode that is actually present. The live pre-flight runs after
the static unit-contract validation and before the Qdrant liveness wait, so a
misprovisioned host is rejected before any daemon-side network work begins.

Concrete grepai indexer instances also start after and require both Qdrant and
`repovecd`.
