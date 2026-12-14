# repovec-appliance technical design

## Problem statement and design goals

repovec-appliance is a self-hosted VM appliance that turns a user's private
repositories on GitHub into a continuously indexed, multi-branch semantic and
graph-queryable corpus, exposed as a remote Model Context Protocol (MCP) server
over HTTPS. The core interaction model is:

- user authorizes the appliance (device flow) to access repos/branches and
  (optionally) create webhooks
- appliance clones repos, creates per-branch worktrees, and keeps them
  current
- grepai runs indexers (semantic embeddings + symbol/call-graph/Relational
  Property Graph (RPG) graph) into a store backed by Qdrant
- users (or agents) talk to a single MCP HTTPS endpoint, filter queries by
  repo + branch, and get:
  - semantic search results
  - call graph tracing (callers/callees/graph)
  - RPG graph interrogation (search/fetch/explore)

grepai already provides (a) daemonized indexing (`grepai watch`) and (b) MCP
tool exposure (`grepai mcp-serve`) with search, trace, index status, and RPG
graph tools. The appliance's job is to operationalize this at "many repos +
many branches", add lifecycle management, and add hardened remote access with
token minting/revocation, Cloudflare-managed DNS/TLS, and a text user interface
(TUI) configuration surface.

### Non-goals

- Not a full managed repo host (it indexes repositories; it does not replace
  GitHub).
- Not a general-purpose "coding agent" runtime (it serves retrieval/graph
  context; the agent runs elsewhere).
- Not a multi-tenant SaaS; appliance is single-owner (with optional multiple
  issued API tokens).

## High-level architecture

The appliance is composed of five long-running concerns, each mapped to systemd
units and explicit data directories:

### Control plane

A Rust daemon, `repovecd`, provides:

- GitHub device-flow login, token storage/refresh and permissions checks
- repository/branch discovery (polling), plus optional webhook registration
  and webhook ingestion
- creation/removal of:
  - bare mirrors and per-branch worktrees
  - grepai workspaces and workspace projects
  - systemd units for grepai indexers
- health and status API used by the TUI (over a local-only Unix socket)

### Data plane

- grepai indexers:
  - `grepai watch` builds and maintains embeddings and graph indices
    continuously
  - workspaces allow modelling {repo} as a workspace and {branch} as
    projects inside it, with `--workspace` / `--project` query scoping and
    cross-project search
- Qdrant:
  - runs locally on the VM (Podman container) as the vector store for grepai
  - bound to `127.0.0.1` only and protected with API keys

### Remote MCP endpoint

A Rust service, `repovec-mcpd`, exposes a stateless MCP endpoint over
Streamable HTTP transport (a single endpoint accepting POST), and implements
origin validation, authentication, and per-request admission as required by the
MCP transport specification.

Because grepai's built-in MCP server is stdio transport (`grepai mcp-serve`),
and is designed for local agent integrations, `repovec-mcpd` terminates the
external protocol and acts as an MCP client of grepai:

- externally: Streamable HTTP MCP over HTTPS, with no protocol session
- internally: a bounded pool of long-lived `grepai mcp-serve` subprocesses,
  partitioned by security context, with each tool call authorized before it is
  forwarded

grepai's MCP tool surface includes:

- `grepai_search` (semantic search, includes RPG context when enabled)
- trace tools (`grepai_trace_callers`, `grepai_trace_callees`,
  `grepai_trace_graph`)
- `grepai_index_status`
- RPG graph tools (`grepai_rpg_search`, `grepai_rpg_fetch`,
  `grepai_rpg_explore`)

This keeps "graphing semantics" identical to grepai, rather than reimplementing
them.

### Edge networking, DNS, and TLS

The recommended exposure mechanism is Cloudflare Tunnel:

- `cloudflared` maintains outbound tunnel connections to Cloudflare, and
  Cloudflare routes a hostname to that tunnel via DNS records.
- tunnel creation and DNS routing can be fully automated via the Cloudflare
  API; Cloudflare documents required token permissions for the "Create a tunnel
  (API)" flow.

This approach avoids exposing the VM directly to the Internet (no inbound 443
needed), while still providing a public HTTPS endpoint with Cloudflare-managed
TLS at the edge.

As an alternative (when tunnels are undesired), the appliance can run a
public-facing reverse proxy (or `repovec-mcpd` directly on 443) behind
Cloudflare's reverse proxy using Cloudflare Origin CA certificates. Cloudflare
documents Origin CA certificate creation and also exposes Origin CA certificate
APIs.

### Operator interface

- `repovec-tui`: a `ratatui` TUI over SSH, used to:
  - run the GitHub device flow
  - configure embedder/store choices
  - view repo/branch indexing status
  - mint/revoke MCP access tokens
  - trigger reconciliation and upgrades

## GitHub integration and repository lifecycle

### Authentication: device flow

repovec-appliance uses GitHub's OAuth device flow so the VM can be configured
via SSH without a browser on-box:

- request device/user codes via
  `POST https://github.com/login/device/code`
- user enters the shown code at `https://github.com/login/device`
- appliance polls `POST https://github.com/login/oauth/access_token` until
  approval or expiry, respecting the server-provided minimum interval to avoid
  `slow_down` errors

GitHub explicitly indicates the device flow does not require the OAuth app
`client_secret` (device flow uses `client_id` + device code + grant type).

The implementation uses the generic `oauth2` crate at the HTTP boundary rather
than `octocrab` for the device-flow exchange. This keeps the adapter aligned
with the RFC 8628 endpoints and makes behavioural tests possible against
`oauth2-test-server`, whose endpoint paths differ from GitHub's production
paths. `repovec_core::github_oauth` owns the device-flow policy: device-code
error classification, poll-interval transitions, terminal errors, and redacted
secret wrappers. `repovecd` owns the ports and adapters: HTTP polling,
sleep/time, orchestration, and encrypted token persistence.

Access tokens are persisted below `/etc/repovec/` as `github-oauth-token.cred`.
The token-store adapter encrypts and decrypts the bearer token through
`systemd-creds --name=repovec-github-oauth-token`, writes the encrypted
credential atomically, syncs the file and containing directory, and keeps token
material off the command line and out of display diagnostics. The reloaded
record carries the access and refresh secrets, the advertised lifetimes, the
durable lifecycle status, and the credential generation; scope metadata is
treated as server response metadata and is not persisted with the credential.
Permission checks based on granted scopes are therefore login-time checks only
in this adapter. The GitHub OAuth token reload flow infers no scope-derived
authorization from the bearer secret alone. After a restart, the control plane
must revalidate the reloaded token against GitHub before enforcing permissions
that depend on granted scopes; if that lookup fails, permissions remain unknown
and the operator must complete login again.

Token expiry, refresh, retirement, and rejection reporting are governed by
[ADR 0005](adrs/adr-0005-github-token-lifecycle.md). Its pure policy lives in
`repovec_core::github_oauth::lifecycle`, and its machine-checked safety model is
`verus/github_token_lifecycle.rs`. The lifecycle adapters that consume the
policy are delivered under roadmap item `2.1.2`; this section describes the
authentication boundary they extend, and the ADR records why a single
credential source replaces direct store reads.

### Repository listing (2.2.1)

Status: implemented; see
[ADR 0002](adrs/adr-0002-shared-github-rest-traversal.md) and the
[repository listing ExecPlan](execplans/2-2-1-repository-listing-via-git-hub-api.md).

`repovec_core::repository_listing` owns the listing port. It returns every
observation from one completed traversal, in request order and preserving
repeated observations, or a typed error and no partial list. An empty list is a
successful traversal, not an absence signal. Each observation carries the
numeric repository identifier, the owner login, the repository name, the
reported privacy, and the default branch when the repository has one. Branch
policy and reconciliation interpret those observations in their own
workstreams; the listing boundary applies no filtering by owner type, fork
state, archive state, or privacy.

`repovecd` supplies the adapter and the composition:

- `github_repository_client` binds one credential, one API origin, and one
  `ListingLimits` value, and implements the port.
- `github_rest` is crate-private plumbing shared by every GitHub REST listing.
- `repository_listing_command` is the one-shot composition. It acquires one
  credential, runs a complete traversal, writes one `owner/name` line per
  observation to standard output only after the traversal succeeded, and
  reports a failure as a sanitized diagnostic on standard error with a distinct
  exit code. Its completion event is emitted only after domain validation and
  the output write both succeeded; a failure event carries the sanitized
  category, elapsed time, and, for a traversal failure, the accepted page and
  record counts supplied by the adapter that owns the traversal. A credential
  failure carries the bounded `LifecycleCategory` of the lifecycle operation
  that produced it, so the journal distinguishes a transient retry from a
  required login. The production credential source,
  `repository_listing_command::production::EncryptedUserTokens`, lives in the
  library rather than a diagnostics example, so the wiring has a stable home.
- The adapter records its own completion only after domain validation, carrying
  the accepted page and record counts and the total response-body bytes, so a
  completed run and a failed one report the same counts in the same vocabulary.

The principal is named explicitly by the caller and never inferred from a token
prefix. An OAuth user credential requests `/user/repos` with the fixed
affiliation, sort, direction, and `per_page=100` query. An already-issued
installation token requests `/installation/repositories`, whose body is an
envelope holding `repositories`. App installation token issuance and refresh
remain separate work, so the installation credential is supplied by the
operator.

Paginated traversal is one component in `repovecd`, private to the daemon and
generic over the item type. Each endpoint supplies a profile: its path, the
query fixed for the whole traversal, and whether a page is a bare array or an
object holding the items under a named key. Repository listing supplies two
profiles; branch and pull request listing add their own without new traversal
code. The component owns Link selection with `nom-rfc8288`, continuation
confinement to the initial origin and path, cycle detection, and the page,
record, response-body, cumulative-byte, Link-value, and continuation-identity
limits. Registered relation types and Link parameter names are compared
case-insensitively, as RFC 8288 requires; treating only the lowercase spelling
as a continuation would end a valid listing early and report it complete. A
`403` response is classified as rate limiting only on positive evidence: a
`Retry-After` header, an exhausted `x-ratelimit-remaining` budget, or the error
message GitHub documents for a secondary limit. A reset timestamp alone is not
evidence, because GitHub sends `x-ratelimit-*` on ordinary responses; such a
response stays an access refusal. The message is read from at most 8 KiB of the
error body, and an unreadable or unparsable body contributes no evidence, so
failure handling stays bounded and a malformed endpoint cannot change the
classification. Neither the message nor any other error-body text reaches a
diagnostic. It owns no retries, scheduling, or whole-scan budget. Redirects are
disabled so a request cannot move without the confinement checks seeing it.

Only `200` is a page. Both listing endpoints document `200` for a successful
page, and any other status — including another 2xx such as `206` or `202` —
fails the listing with a typed error, so a partial or unfulfilled response can
never be reported as a completed scan.

A traversal is finite by construction: 10 000 pages, 1 000 000 records, 8 MiB
per response body, 64 MiB of cumulative response bytes, 16 KiB per Link value,
and 16 KiB per retained continuation identity by default. Reaching a bound is a
typed failure, never a truncated listing reported as success. A later-page
failure fails the whole listing, and an API traversal is not an atomic remote
snapshot. Protocol and generated traversal tests cover this integration
boundary; no custom aggregation policy or disconnected formal model is required.

### Discovery and continuous monitoring

repovecd maintains correctness via a reconcile-first model:

- **Periodic reconciliation** (authoritative):
  - list accessible repositories
  - for each repository, list branches and determine "active branches"
  - ensure local clones/worktrees/workspace projects match desired set
- **Webhook acceleration** (optional):
  - on push/create/delete activity, update immediately and avoid waiting
    for the next reconcile

This split matters because not every desired event is reliably available via a
single GitHub webhook, and webhook delivery can be disrupted; periodic
reconciliation preserves eventual correctness.

### Webhook events and how they map to workspaces

If the user grants scopes/permissions sufficient to register webhooks, the
appliance configures:

- `push` events:
  - GitHub documents that push events include branch pushes and also
    include booleans `created` and `deleted` indicating whether the push
    created or deleted the ref.
  - repovecd uses this to:
    - detect new branches (`created=true`) and provision branch
      worktrees/projects
    - detect branch deletions (`deleted=true`) and retire branch
      worktrees/projects (subject to retention policy)
- `create` events:
  - GitHub documents `create` fires when a branch or tag is created, with
    `ref` and `ref_type` (`branch`/`tag`).
  - this can be used as an earlier signal than the first push, but
    `push.created` already covers most "new branch" workflows.

For organization-wide automation, GitHub provides organization webhooks and
notes that OAuth app tokens (and classic PATs) need `admin:org_hook` scope to
create them. This is useful when an operator wants to automatically index new
repos created in the org without manually configuring each repository, while
still keeping polling as the safety net.

## Workspace model and branch indexing strategy

### Canonical mapping

The appliance models:

- **Workspace = repository**
- **Project = branch**

This aligns with grepai's multi-project workspace capabilities (workspace
configuration includes store/embedder and a list of project entries) and
grepai's ability to search across projects with `--workspace` and optionally
scope with `--project`.

grepai's workspace configuration is stored globally in
`~/.grepai/workspace.yaml`. The appliance runs grepai as a dedicated system
user (e.g. `repovec`), so workspace config lives in that user's home (e.g.
`/var/lib/repovec/.grepai/workspace.yaml`).

grepai documents path prefixing for workspace isolation as
`workspaceName/projectName/relativePath`. repovec uses this to safely index
multiple branches into a shared store without collisions.

### Worktrees and checkout layout

Per repo:

- maintain a bare mirror:
  - `/var/lib/repovec/git-mirrors/{owner}/{repo}.git`
- create per-branch worktrees:
  - `/var/lib/repovec/worktrees/{owner}/{repo}/{branch}/`
- update worktrees on pushes:
  - fetch mirror
  - `git worktree` add/update
  - hard reset the worktree to the target ref (to avoid drift)

This makes branch indexing deterministic and avoids "branch switches in place"
that can confuse file watchers.

grepai has explicit, evolving support for git worktrees and multi-worktree
watch/daemon behaviour (including worktree detection utilities and
multi-worktree improvements noted in releases). The appliance leverages that
where possible, but it does not require it (it can run per-branch watchers if
needed).

### Active branch policy

Indexing every branch forever becomes expensive (storage, embedding churn, and
watch CPU). repovec therefore defines an "active branch set" policy:

- always index default branch
- index any branch with pushes in the last *N* days
- optionally index branches referenced by open pull requests
- cap total indexed branches per repo (LRU eviction beyond cap)

This policy is fully configurable in the TUI; the reconcile loop applies it to
add/remove projects and start/stop corresponding indexers.

## MCP HTTPS endpoint and authentication

### MCP transport and security invariants

[ADR 0003: MCP transport baseline](adrs/adr-0003-mcp-transport-baseline.md)
records the evidence for a stateless protocol foundation and the bounded
delivery of roadmap item 4.1.1. Its
[execution plan](execplans/4-1-1-streamable-http-endpoint.md) has delivered the
transport, application ports, and tools-only handler; the daemon serves a
loopback `/mcp` endpoint. The shipped composition is still closed and answers
every MCP request with `503` until authentication, Origin policy, and the
grepai backend are wired by items 4.1.2, 4.1.3, 4.2, and 4.3. The
[repovec-mcpd architecture](repovec-mcpd-architecture.md) records the internal
module and port structure.

repovec-mcpd implements MCP Streamable HTTP transport because MCP defines
Streamable HTTP as the standard remote transport. Its foundation is MCP
revision 2026-07-28, which describes requirements including:

- a single HTTP endpoint accepting POST, answering each request with one JSON
  object or a Server-Sent Events (SSE) stream scoped to that request
- protocol version, client identity, and client capabilities carried on every
  request, with `server/discover` for up-front negotiation
- Origin validation to mitigate DNS rebinding
- binding to localhost when running locally
- authentication for all connections

The protocol is stateless. repovec-mcpd issues no `Mcp-Session-Id`, opens no
standalone GET stream, and offers no stream replay; once a request is admitted,
GET and DELETE on the endpoint return `405 Method Not Allowed`. Closing a
response stream cancels the request it belongs to. Each request is admitted,
owned, limited to a 1 MiB POST body, and cancelled independently. Request
deadlines and concurrency limits are not part of `ServeSettings`; roadmap item
4.1.2 owns them. The shipped composition's closed admission policy answers 503
to every method, including GET and DELETE, until the later admission policies
and the backend are wired.

Clients that speak an earlier Streamable HTTP revision (2025-03-26 to
2025-11-25) are answered through `initialize` on the same endpoint and served
statelessly. This is backward compatibility, not a second architecture: such
clients receive no session and no GET stream. The appliance sends no
unsolicited notifications and no server-to-client requests, so neither
mechanism carries a RepoVec capability.

The endpoint advertises tools only. Because the tool catalogue changes only
when grepai is upgraded, cache hints on `tools/list` replace list-change
notifications.

### Bridging to grepai MCP tools

grepai's built-in MCP server communicates via stdio and exposes the full grepai
tool surface, including RPG graph tools.
[ADR 0004: Terminate MCP and manage grepai backends](adrs/adr-0004-grepai-backend-bridge.md)
separates the external protocol lifecycle from the backend process lifecycle:

- repovec-mcpd answers the external protocol itself and connects to each
  grepai process as an MCP client over stdio, so the external and internal
  protocol revisions can differ
- a supervisor owns a bounded pool of `grepai mcp-serve` subprocesses, started
  with the grepai system user's HOME so `~/.grepai/workspace.yaml` resolves,
  and sets pool size, idle lifetime, start-up deadline, and restart back-off
- processes are partitioned by security context, initially one partition per
  grepai workspace; agent count does not determine process count, and a process
  survives client reconnects
- a crashed or unresponsive process fails only the requests it holds, and the
  supervisor replaces it without client-side re-establishment

The proxy is protocol-aware, not transparent. grepai's project-scoped tools
accept a `root` argument naming an absolute project path, which overrides the
workspace the server was started with; forwarding it unchecked would let a
remote caller choose which index on the host is read. repovec-mcpd therefore:

- offers only allowlisted tools, derived from grepai's own catalogue, so a
  grepai upgrade cannot expose a new tool without review
- refuses the `root` argument and removes it from the schemas shown to callers
- checks `workspace` and project-selection arguments against the caller's
  authorized scope, and sets the effective scope itself when they are omitted

Results are forwarded without reinterpretation. This design intentionally
avoids "re-implement grepai semantics" and therefore preserves:

- hybrid search behaviour
- trace output shape and depth behaviour
- RPG graph traversal semantics

Pooling depends on a feasibility spike against the pinned grepai binary,
covering concurrent requests, cancellation, and repeated queries on one
long-lived process. If the spike refutes it, the fallback is one subprocess per
request.

### Token minting and revocation

repovec provides authentication at the MCP endpoint independent of GitHub
credentials:

- **API tokens** are random, high-entropy secrets (e.g. 256-bit), shown
  once at creation.
- tokens are stored hashed (Argon2id) with metadata: name, created\_at,
  last\_used\_at, optional expiry, scopes (read/search/trace/admin).
- revocation is immediate: set revoked\_at and reject thereafter.

To align with MCP's emphasis on proper authentication for remote servers and to
reduce exposure to CSRF/DNS rebinding vectors, repovec-mcpd requires:

- `Authorization: Bearer <token>` on every request; the stateless protocol has
  no handshake to exempt, and the legacy `initialize` request is authenticated
  like any other
- strict `Origin` allowlist (configured hostnames only), rejecting
  absent/incorrect origins on browser-capable clients, as MCP recommends for
  Streamable HTTP servers

### Cloudflare edge integration

With Cloudflare Tunnel:

- DNS is a CNAME to the tunnel UUID (`<UUID>.cfargotunnel.com`) and is only
  valid within the same Cloudflare account.
- cloudflared connects outbound; this avoids exposing Qdrant or internal
  APIs and reduces attack surface.
- automation uses a Cloudflare API token with Tunnel edit + DNS edit
  privileges.

If the "direct origin" mode is chosen, the appliance provisions Cloudflare
Origin CA certificates (dashboard or API) and binds the MCP server with that
certificate/key, using Cloudflare's "Full (strict)" TLS model.

## Systemd, Podman/Qdrant, and update lifecycle

### Service layout

Systemd manages the appliance lifecycle via a dedicated target:

- `repovec.target`
  - wants: `qdrant.service` (Podman), `repovecd.service`,
    `repovec-mcpd.service`, `cloudflared.service`,
    `repovec-provision.service`
  - wants: concrete per-repository indexer instances when later
    reconciliation work enables them

Roadmap items `1.3.1` and `1.3.2` ship the static source files for the base
target, daemon services, and grepai indexer template under
`packaging/systemd/`; roadmap item `1.3.3` ships the provisioning oneshot and
the directory-layout assets:

- `packaging/systemd/repovec.target`
- `packaging/systemd/repovecd.service`
- `packaging/systemd/repovec-mcpd.service`
- `packaging/systemd/repovec-grepai@.service`
- `packaging/systemd/repovec-provision.service`
- `packaging/tmpfiles.d/repovec.conf`
- `packaging/sysusers.d/repovec.conf`

On an appliance host, install these units to `/etc/systemd/system/`. The
existing Qdrant Quadlet remains installed to
`/etc/containers/systemd/qdrant.container`; systemd exposes that generated
container unit as `qdrant.service`, which is the name every dependent service
uses. `repovecd.service` declares both `Requires=qdrant.service` and
`After=qdrant.service`. `repovec-mcpd.service` declares
`Requires=qdrant.service repovecd.service` and
`After=qdrant.service repovecd.service`.

`repovec-provision.service` is a target-start oneshot that runs
`systemd-sysusers` on `/usr/lib/sysusers.d/repovec.conf` and then
`systemd-tmpfiles --create` on `/usr/lib/tmpfiles.d/repovec.conf`, so the
`repovec` system user and the `/var/lib/repovec` data tree exist before any
dependent service starts — including on a freshly installed host that has not
been rebooted. It sets `RemainAfterExit=no`, so it returns to inactive after a
successful run and either `systemctl restart repovec.target` or
`systemctl restart repovec-provision.service` re-applies the idempotent
declarations after an asset update or directory drift. The unit must not set
`[Unit] RefuseManualStop=`, which would refuse the direct repair path.
Restarting the provisioning unit also restarts active consumers that require
it. The contract, alternatives, and the `qdrant-storage` root-ownership
dependency are recorded in
[ADR-001: Provision the `repovec` system user and private directory tree](adrs/adr-0001-repovec-directory-provisioning.md).

Provisioning is a *requirement*, not an ordering hint. `After=` orders start
jobs but does not cancel a dependent start job when the earlier unit fails, so
every consuming unit — `repovecd.service`, `repovec-mcpd.service`,
`repovec-qdrant-api-key.service`, and the `qdrant.container` Quadlet — carries
`Requires=repovec-provision.service`, and the oneshot's own `Before=` line
orders it ahead of each of them. A host where `systemd-sysusers` or
`systemd-tmpfiles` fails therefore fails closed: the dependent daemons do not
start against a missing account or an unprovisioned tree.

`repovec-grepai@.service` is a systemd template for future concrete indexer
instances. Each instance runs `/usr/bin/grepai watch` as the `repovec` user and
group, sets `HOME=/var/lib/repovec`, and uses
`WorkingDirectory=/var/lib/repovec/worktrees/%I`. The `%I` value is the systemd
instance identifier; roadmap item `3.2.1` owns the final mapping from
repository and branch identity to a concrete, systemd-safe instance name. The
template declares `Requires=qdrant.service repovecd.service`,
`After=qdrant.service repovecd.service`, `PartOf=repovec.target`, and
`WantedBy=repovec.target`. `WantedBy=repovec.target` wires manually enabled
instances into the appliance target at enable time, while
`PartOf=repovec.target` propagates target stop and restart operations to those
instances. The template keeps stdout and stderr in journald with
`StandardOutput=journal` and `StandardError=journal`; it must not create
bespoke log files.

The template includes conservative systemd sandboxing directives such as
`NoNewPrivileges=yes`, private temporary storage, read-only host filesystem
protections, kernel and namespace restrictions, limited address families, and
restricted process visibility. These hardening settings are packaging defaults
for the appliance image. Static validation in `repovec-core` checks the
service-layout contract, but it does not prove that the live host has
`/usr/bin/grepai`, the `repovec` user, concrete worktrees, Qdrant reachability,
or a compatible systemd version.

`cloudflared.service` is package-owned and is not supplied by the appliance
unit set. The target queues it with `Wants=cloudflared.service`; tighter tunnel
ordering belongs with the later Cloudflare provisioning work if that package
unit needs additional drop-ins.

Key service properties:

- indexers run as unprivileged user (e.g. `repovec`) with fixed HOME
- tight filesystem permissions on
  - `/var/lib/repovec/` (repos, worktrees, grepai indices)
  - `/etc/repovec/` (config and secrets)
- journald logging for all units, no bespoke log files

### Qdrant under Podman + systemd

The appliance manages Qdrant via Podman + systemd. Podman's documentation now
prefers Quadlet files for systemd-managed containers; `podman generate systemd`
is explicitly described as deprecated in favour of Quadlets.

Qdrant networking assumptions:

- Qdrant exposes REST on 6333 and gRPC on 6334; Qdrant's docs show gRPC
  configured at `service.grpc_port: 6334` and typical docker invocation
  publishing both ports.
- grepai's configuration defaults show Qdrant endpoint `localhost` and
  default port `6334`, consistent with preferring Qdrant's gRPC port.

Security controls:

- Qdrant supports a static API key; Qdrant recommends API key auth and also
  recommends binding to localhost/private interfaces to prevent unauthenticated
  external access.
- In appliance mode, Qdrant binds to `127.0.0.1` only and is never exposed
  publicly; callers are local processes only.
- The sysusers asset `packaging/sysusers.d/repovec.conf` is the packaging
  prerequisite that ensures the minimal `repovec` system user exists.
- A one-shot systemd unit, `repovec-qdrant-api-key.service`, provisions the
  local API-key material before `qdrant.service` starts. It creates
  `/etc/repovec` and generates `/etc/repovec/qdrant-api-key` only when that
  file is absent.
- `/etc/repovec/qdrant-api-key` stores the raw key, not an environment-file
  assignment. The file is owned by `repovec:repovec` with mode `0400`, so the
  appliance service user can read it while other unprivileged users cannot.
- The provisioning helper refreshes the rootful Podman secret
  `repovec-qdrant-api-key` from the raw key file without printing the key. The
  Qdrant Quadlet exposes that secret to the container as
  `QDRANT__SERVICE__API_KEY`, which maps to Qdrant's `service.api_key` setting.
- The provisioning helper logs secret lifecycle decisions to journald through
  `repovec-qdrant-api-key.service` without printing the key value. Operators
  detect provisioning failures through the oneshot unit state, journal entries,
  and dependent daemon startup failures; no metrics exporter exists for this
  first-boot packaging step yet.
- Local clients authenticate to Qdrant by sending the stored key in the
  `api-key` request header. Requests without the header are expected to fail
  with Qdrant's authentication error response.
- The repository source of truth is
  `packaging/systemd/qdrant.container`, installed to
  `/etc/containers/systemd/qdrant.container` on rootful appliance hosts.
- The Quadlet tracks Qdrant's `docker.io/qdrant/qdrant:v1` image stream so
  registry auto-update can advance within the current major version while
  retaining a stable, fully qualified image reference.
- The Quadlet publishes `127.0.0.1:6333:6333` and
  `127.0.0.1:6334:6334`, keeping both Qdrant interfaces loopback-only even if
  container defaults change.
- Persistent storage is mounted from `/var/lib/repovec/qdrant-storage` to
  `/qdrant/storage` with an explicit `:Z` SELinux relabel, because the
  appliance uses rootful Podman-managed system services.
- The Quadlet owns only the container contract; boot-target wiring remains the
  responsibility of roadmap item `1.3.1`.

Runtime liveness validation is separate from the static Quadlet validator.
`repovec_core::appliance::qdrant_liveness` reads the raw API key from
`/etc/repovec/qdrant-api-key`, connects to the default gRPC endpoint
`http://127.0.0.1:6334`, and returns a redacted semantic error when the key
file, endpoint, authentication, connection, or readiness contract fails.

The liveness policy performs two gRPC operations:

- `health_check()` proves that the Qdrant process answers the gRPC health
  service.
- `list_collections()` proves that the stored API key authenticates a
  lightweight read-only Qdrant request.

The second operation is required because live integration testing showed that
Qdrant's gRPC health endpoint can answer even when the supplied API key is
wrong. `repovec_core::appliance::daemon_startup` owns startup composition: it
validates checked-in systemd-unit contracts first, then establishes
authenticated Qdrant liveness. `repovecd` and `repovec-mcpd` are thin delegates
to that shared boundary. A failed liveness check is fatal and causes the daemon
to exit with status `1`, leaving systemd to report a failed service and apply
its normal restart policy. Its unit tests inject the liveness closure to
exercise ordering and failure mapping, while the ignored Podman integration
test verifies the network and authentication boundary.

### Validation telemetry boundary

- Qdrant Quadlet validation emits operational telemetry through the
  `QdrantQuadletObserver` trait in `repovec-core`. The validator receives this
  observer explicitly so logging remains a caller-visible adapter dependency,
  not hidden domain logic.
- `TracingQdrantQuadletObserver` is the production adapter. It maps validation
  lifecycle events, contract violations, and parser diagnostics to `tracing`
  events under the target `repovec_core::qdrant_quadlet`.
- The no-op implementation for `()` keeps test and silent validation paths
  available without forcing a tracing subscriber into every caller.
- Parser and validation telemetry redacts secret-bearing line content before
  emission. Public parse-error variants store the same redacted line content so
  `Display` output and logs share the safe operator-facing surface.

### Automatic updates and safe rollouts

There are three independently versioned artefacts:

- Qdrant container image
- grepai binary
- repovec binaries

**Qdrant updates** use Podman auto-update:

- Podman can auto-update containers when configured for auto-updates and
  run under systemd.
- Podman ships a `podman-auto-update.service` and a
  `podman-auto-update.timer` that triggers daily by default.
- The container/unit must opt in using the auto-update policy (documented in
  Podman systemd integration).

**grepai updates** can be driven by grepai itself:

- grepai provides `grepai update` which fetches the latest release from
  GitHub, verifies checksum integrity, and replaces the current binary.

repovec implements update policy as configurable systemd timers:

- `repovec-upgrade.timer` can:
  - pause indexers
  - upgrade Qdrant via `podman auto-update` + restart
  - upgrade grepai via `grepai update`
  - upgrade repovec via package or signed tarball update
  - resume indexers and reconcile state

This sequencing avoids embedding during store migrations and keeps the
appliance in a coherent state.

## Repository governance and CI gating

The repository uses GitHub Actions as the merge gate for code and documentation
changes. The workflow policy is intentionally derived from the same Make
targets contributors run locally:

- `make build`
- `make check-fmt`
- `make lint`
- `make test`

Markdown validation is treated as a conditional gate rather than an always-on
core build step:

- `make markdownlint`
- `make nixie`

Those documentation checks run only when the change set contains documentation
inputs. `make markdownlint` runs for any changed Markdown file and for
documentation-tooling configuration such as `.markdownlint-cli2.jsonc`, while
`make nixie` runs when one of the changed Markdown files contains a Mermaid
diagram. If the changed-file list is missing or malformed, the workflow takes a
safe fallback and runs both documentation checks rather than risking a skipped
validation. The workflow also keeps the conservative `make nixie` path when a
relevant Markdown file cannot be read during Mermaid detection. The
change-classification policy lives in a dedicated Rust helper so the decision
remains unit-testable and behaviourally testable rather than being buried
entirely in workflow YAML.

The repository-level required checks are intentionally stable and map directly
to workflow job names:

- `build`
- `check-fmt`
- `lint`
- `test`
- `docs-gate`

Merge enforcement is implemented through a GitHub repository ruleset targeting
`refs/heads/main`. The ruleset payload is versioned alongside the workflow so
the required-check policy is reviewable and can evolve with the repository.

## Embeddings configurability: OpenRouter vs Ollama

repovec exposes a single "embedding provider" configuration that is then
written into grepai workspace/store configuration.

### OpenRouter

OpenRouter exposes an embeddings API and documents an embeddings API reference
and model listing.

grepai has explicit support for OpenRouter embedding providers in recent
releases.

Operational characteristics:

- higher throughput and lower local CPU use
- code content is sent off-box to the provider (risk profile must be
  explicit)

### Ollama

Ollama documents embeddings as a first-class capability with model-dependent
vector length.

grepai positions Ollama as the privacy-first local option and documents running
`ollama serve` and pulling a recommended embedding model during installation.

Operational characteristics:

- "code remains on the local machine" privacy profile (still produces
  embeddings on-box)
- requires CPU/GPU resources sized for embedding throughput

repovec's TUI supports switching the provider, but also warns that switching
embedding models/dimensions implies full re-embedding and therefore reindex
time and cost.

## Provisioning and deployment with repovectl and OpenTofu

### CLI shape

A Rust/clap CLI, `repovectl`, wraps OpenTofu to provide a single command
surface:

- `repovectl deploy aws …`
- `repovectl deploy digitalocean …`
- `repovectl deploy hetzner …`
- `repovectl deploy scaleway …`
- `repovectl destroy …`
- `repovectl status …`

Each `deploy` subcommand:

- renders an OpenTofu working directory (bundled templates)
- writes provider configuration, variables, and outputs to a workspace
  directory
- invokes `tofu init`, `tofu apply`
- configures Cloudflare:
  - either (a) tunnel + DNS route, or (b) DNS + Origin CA certificate
    provisioning

OpenTofu's documentation describes that the OpenTofu CLI installs providers
when initializing a working directory, based on declared provider requirements.
It also documents CLI configuration for credentials and provider installation
behaviour.

### Cloudflare domain modes

repovectl supports:

- **subdomain mode**: create records under an existing Cloudflare-managed
  zone
- **new zone mode**: create a new zone in Cloudflare (note: domain purchase
  remains external to Cloudflare DNS automation)

Cloudflare tunnel automation requirements are explicit: Cloudflare documents
creating a tunnel via API and the permissions required (Tunnel edit + DNS edit).

### Bootstrap of the VM appliance

OpenTofu provisions a VM plus initial cloud-init:

- creates `repovec` system user and directories
- installs:
  - podman
  - cloudflared
  - qdrant container definition (Quadlet)
  - grepai binary
  - repovec binaries and systemd units
- starts `repovec.target`

After boot, the operator SSHs in and completes:

- GitHub device flow login in the TUI
- selection of embedding provider and models (OpenRouter vs Ollama)
- selecting repositories/organizations to index (and webhook enablement
  policy)

This keeps cloud-init deterministic and keeps credentials entry out of IaC
state.
