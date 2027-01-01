# Architectural decision record (ADR) 0010: GitHub token lifecycle

## Status

Accepted.

## Date

2026-12-09.

## Context and problem statement

Roadmap item `2.1.2` requires the appliance to detect an expired GitHub
credential, refresh it when refresh capability exists, and otherwise start a
new device authorization, while logging lifecycle events to the journal.

The device-flow implementation delivered by `2.1.1` persists only the bearer
token as bare plaintext inside the encrypted credential file. The HTTP
response's expiry and refresh metadata is discarded, so a stored credential
cannot be aged, refreshed, or shown to be rejected. Roadmap item `2.2.1` then
added the first stored-token consumer: the repository-listing command loads the
bearer directly from the store. Any lifecycle change that leaves such a
consumer in place either breaks it or lets it release a token whose persisted
status forbids release.

Several behaviours interact and cannot be decided safely one call site at a
time:

- an access deadline that may be unknown, reached at an exact instant, or
  computed with arithmetic that can overflow;
- a refresh credential that rotates both tokens, so a lost response or failed
  local commit can leave the previous pair unusable;
- an authoritative rejection that arrives in a process other than the one that
  rotated the credential, and must not retire the fresher credential;
- several writers over one encrypted file, with no coordination today;
- a `systemd-creds` invocation that can deadlock on full pipes and has no
  deadline.

## Decision drivers

- Fail-closed safety: a known-expired, rejected, or uncommitted credential must
  never be released, including after a crash.
- Stale writers and stale rejections must not undo a rotation.
- One credential source: every consumer, including the listing command, obtains
  a stored user token through the same operation.
- Bounded work: HTTP requests, subprocesses, and lease holds need explicit
  limits and typed failure.
- Verification proportionate to the promise: the no-reuse property spans
  unbounded histories, so it warrants a deductive proof.
- Reuse of the accepted boundaries: `repovec-core` owns pure policy;
  `repovecd` owns HTTP, filesystem, clocks, and tracing.

## Requirements

### Functional requirements

- Detect expiry from returned metadata without hard-coded token lifetimes or
  token-prefix guessing.
- Refresh an expired or rejected credential when a usable refresh credential
  exists; otherwise run at most one device authorization per invocation.
- Keep device-code expiry, which bounds polling, separate from access-token
  expiry, which bounds use.
- Persist complete credential metadata before the token can be used.
- Report lifecycle events to the journal without exposing any secret.
- Let a consumer report an authoritative rejection of the credential it used.
- Preserve the existing repository-listing behaviour and exit codes for the
  installation-token path.

### Technical requirements

- Pure decisions must be independent of clocks, I/O, `serde`, and tracing.
- The encrypted record must be versioned and must not misread a corrupt new
  record as a legacy bare bearer.
- A successful live validation must migrate a legacy record atomically.
- Every writer must take the same exclusive lease, with no unlocked write path.
- Subprocess and HTTP work must be bounded, and a cancelled or restarted
  invocation must leave a recoverable state.
- The safety property must be machine-checked for the model that the
  production kernel mirrors.

## Options considered

### Option A: Keep the bare-token store and add refresh per consumer

Each consumer reads the bearer and decides what to do. This cannot coordinate
writers, cannot compare a rejection with the generation it names, and would
duplicate the expiry predicates in every consumer. A defect fixed in one
consumer would not protect the others.

### Option B: A background refresher that rotates tokens on a timer

A daemon task refreshes ahead of expiry. It introduces a second owner of the
credential, its own scheduling and shutdown semantics, prompts or reauth
policies the daemon cannot ask about, and still needs the same durable states
to survive crashes. It also refreshes credentials nobody is using, consuming
single-use refresh tokens.

### Option C: One serialized on-demand lifecycle operation

A single operation, reached through one port, loads the durable record,
evaluates a pure decision against observed evidence, and either releases the
credential, validates it once, refreshes it once, or starts one device
authorization. Writers take one exclusive lease. The record is versioned,
carries a random generation, and records `Ready`, `Refreshing`, or
`NeedsDeviceFlow`. Consumers report rejections with the generation they used.

| Topic               | Option A     | Option B             | Option C         |
| ------------------- | ------------ | -------------------- | ---------------- |
| Writer coordination | none         | daemon-only          | one lease        |
| Stale rejection     | undetectable | undetectable         | generation match |
| Crash recovery      | ad hoc       | timer-dependent      | persisted states |
| Prompts             | per consumer | daemon cannot prompt | invocation-mode  |
| Duplicated policy   | per consumer | in the refresher     | one pure kernel  |

_Table 1: Comparison of lifecycle ownership options._

## Decision outcome

Adopt Option C.

- Pure policy lives in `repovec_core::github_oauth::lifecycle`:
  `decide_lifecycle`, `decide_publication`, `decide_rejection`, and the
  metadata predicates they use. Equality with a deadline counts as expiry; an
  unrepresentable lifetime is invalid metadata and fails closed.
- The application operation lives in `repovecd::github_token_lifecycle`. It
  holds one exclusive lease from a stable sibling lock file, returns a typed
  busy result immediately, and bounds the whole invocation with one operation
  budget. A durable `Refreshing` intent is committed before a refresh request;
  a durable `NeedsDeviceFlow` commit retires a rejected or failed credential.
- The encrypted record is a magic-prefixed, versioned JSON document containing
  the access and refresh secrets, issued and observed times, advertised
  lifetimes, status, and generation. Bare legacy bearers are accepted only
  through an explicit legacy reader and are migrated atomically after a
  successful live validation.
- Every committed access token carries a random 128-bit generation, compared
  only for equality. A rejection report retires only the generation it names; a
  stale report changes nothing.
- The store exposes no public function that returns a token; the lifecycle
  operation is the only credential source. Non-interactive consumers, such as
  the repository-listing command, receive a typed reauthentication-required
  result instead of a prompt.
- `verus/github_token_lifecycle.rs` proves release safety, retirement
  permanence, rotation publication, and stale-rejection non-interference over
  the independent relation; the production kernel is tested against a separate
  model over generated histories.

## Goals and non-goals

- Goals:
  - A stored user credential is never released when it is known expired,
    rejected, or uncommitted.
  - One invocation performs at most one refresh and one fallback device flow.
  - The listing command keeps its traversal, output, and exit codes while
    gaining silent refresh and a reauthentication-required outcome.
- Non-goals:
  - TUI or control-plane endpoint integration; the daemon and TUI are
    skeletons.
  - Background refresh scheduling, discovery scheduling, or proactive
    rotation.
  - Installation-token issuance or renewal.
  - Client-secret-based OAuth flows, new scopes, or automatic browser launch.

## Migration plan

1. `EP-M1` adds the pure policy, its tests, the Verus proof, and this record.
2. `EP-M2` versions the encrypted record, adds metadata-preserving HTTP
   adapters, bounds the credential command, and introduces the lease while the
   token-returning store load becomes private.
3. `EP-M3` adds the lifecycle operation, generations, rejection reporting, and
   journal events, and routes the listing command through it.
4. `EP-M4` adds the behavioural suite, the local-server executable workflow,
   journal evidence, and documentation.

After migration, downgrading to a `2.1.1` binary requires logging in again,
because the older binary treats the record as a bare bearer and fails closed.
The migration is one-way.

## Known risks and limitations

- Refresh rotates both credentials; an interrupted rotation deliberately
  requires login instead of retrying a possibly consumed refresh token.
- Wall-clock rollback detectable from recorded evidence fails closed; skew
  below that evidence and server-side revocation between checks remain limits
  of any local freshness guarantee.
- The proof covers the abstract relation and the executable mirror, not HTTP,
  TLS, cryptography, filesystem durability, or journald delivery.
- A single lease can stay busy during device authorization; that is deliberate,
  so no write is in flight after the lease is released. A worker aborted at its
  deadline while an uninterruptible filesystem mutation closure (the complete
  atomic write, including its `rename(2)` and directory sync, or a backup
  rename attempt and its directory sync) is in flight keeps the duplicated lock
  descriptor until that closure returns; the approved `A-BOUNDED` lease-hold
  bound therefore awaits plan-owner approval of this bounded exception.
- The credential command's blocking `spawn` step cannot be preempted in safe
  Rust. The runner rechecks the absolute deadline and cancellation state before
  spawning, kills a child whose spawn returns at or after the deadline without
  using its streams, and stops the wait at the deadline, but a spawn that
  blocks past the deadline can still start a child that is terminated only when
  spawn returns. Termination reaps the child within its bounded allowance or
  reports `reaped = false` and hands the wait to a detached reaper thread. The
  approved plan's single spawn-and-exit deadline therefore also awaits
  plan-owner approval for this limitation.

## Architectural rationale

The decision keeps domain policy in `repovec-core` and side effects in
`repovecd`, follows the existing device-flow and listing port boundaries, and
makes each failure an explicit, typed outcome. The persisted statuses model
exactly the knowledge a crash can preserve, so recovery never depends on a
process staying alive, and the single credential source keeps future
consumers—discovery and the TUI—from reintroducing the bypass this record
removes.
