# Implement token refresh and expiry handling (2.1.2)

## Status and purpose

Status: BLOCKED — implementation and the sequential local gates are complete,
but two plans-owner decisions remain: `A-BOUNDED` requires explicit approval of
the bounded uninterruptible mutation-closure exception (complete atomic write
and backup rename with directory sync) or an approved persistence change, and
the subprocess contract requires approval of the blocking-spawn limitation
(expiry is rechecked before spawning and the child is killed when spawn
returns, but a blocked `spawn` call cannot be preempted in safe Rust). The
2026-12-14 milestone note recorded that the original host's compiler-admission
queue prevented a full local gate run; hosted CI results and refreshed local
evidence are recorded in the pull request.

This plan extends GitHub authentication so an expired credential is refreshed
when possible and otherwise starts one new device authorization flow. Token
lifecycle events reach journald without exposing credentials. Success is
observable through the application use case and an executable local-server
workflow that exercises login, expiry, refresh, restart, and reauthentication.
The daemon and TUI are currently skeletons; this task delivers the reusable
control-plane operation and test executable, not the future TUI or discovery
scheduler. It also routes the existing repository-listing command's stored
user-credential path through that operation, so no consumer reads a stored
token without the lifecycle guarantees. Approval includes this delivery
boundary.

This plan and its documentation-index entry were the only changes during
planning. Explicit approval on 2026-12-09 authorizes implementation, which now
changes the product tree as the milestones require. The roadmap checkbox
remains open until the feature and its acceptance evidence are complete.

## Constraints

Preserve the existing browserless-on-VM device flow, encrypted storage under
`/etc/repovec/`, redacted secret types, and application-owned ports. Pure
policy belongs in `repovec-core`; HTTP, filesystem, clocks, and tracing belong
in `repovecd`. No adapter calls another adapter: application orchestration
connects them. Keep device-code expiry separate from access-token expiry.

Use the existing `oauth2`, `reqwest`, `monotony`, `cap_std`, and `camino`
boundaries. No client secret, new OAuth scope, live GitHub credentials, daemon
service changes, or automatic browser launch is required. Preserve post-restart
scope revalidation; stored scopes must not become authorization evidence. Never
log access tokens, refresh tokens, device codes, user codes, complete HTTP
bodies, authorization headers, or credential plaintext. Present the user code
only through the existing prompt callback.

All code files remain below 400 lines. Use typed errors and injected time and
I/O, with no parent-process environment mutation. Follow “Environment access
policy” in `docs/developers-guide.md`: code under test reads no process
environment, and neither it nor its tests change the process working directory,
because `clippy.toml` disallows those methods. No `assume`, `admit`, trusted
proof body, or equivalent proof shortcut is permitted, even temporarily.
Unproved statements stay in this plan until a substantive proof is possible.

Cranelift support is out of scope. Development and gate builds use the LLVM
backend through the development build standard, and `.cargo/config.toml` names
no codegen backend. Cranelift remains an unsupported compile-time option, due
for re-evaluation in about six months. Make no design, dependency, test, or
gate decision for Cranelift compatibility beyond ordinary Rust code hygiene,
and do not run or record Cranelift builds as evidence for this task.

## Tolerances (exception triggers)

Stop implementation and record a proposed deviation before adding another
credential provider, database, service, daemon scheduler, user-facing command,
or public network endpoint. Stop before changing the repository-listing command
beyond its user-credential acquisition and rejection reporting, including its
exit-code mapping, output, and installation-token path. Also stop if the
approved persistence representation or proof claim must change, if the pinned
verifier cannot establish the selected properties, or if a client secret is
required by the actual application setup. Record affected requirements and
options; await explicit approval of the change.

Small private helper splits, test fixture arrangements, and names may change
without approval if all contracts and trace links remain intact. There is no
permission to weaken tests, suppress warnings, bypass compiler admission, or
claim a skipped gate passed. Stop on full disk; do not clean unrelated work.

## Risks

A rejection observed by one consumer can arrive after another operation has
already rotated the credential. Applied to the store without qualification, it
would retire a fresh, valid credential and force an unnecessary login. Every
rejection therefore names the credential generation that was actually sent.

The existing `systemd-creds` runner writes standard input fully before reading
standard output and waits without a deadline. A large payload can deadlock on
full pipes, and a stalled child can hold the credential lease indefinitely. The
runner must become bounded before the lease is introduced.

Refresh rotates both credentials. A lost response or failed local commit can
leave the previous pair unusable. The design therefore records refresh intent
before sending the request and treats interrupted rotation as requiring login.
This deliberately favours safe recovery over transparent retries.

Wall time can move backwards and process-local monotonic time cannot survive a
restart. Store absolute expiry metadata, use monotonic elapsed time in-process,
and fail closed on detected inconsistent time. Undetectable clock error remains
an external assumption; an authenticated rejection still invalidates the token.

The old credential contains bare token bytes. A versioned replacement must not
misread corrupt new records as legacy tokens. Existing deployments need a
one-way reader migration, but private source APIs do not need compatibility
wrappers. Downgrading after migration requires login again with the old binary.

CodeGraph MCP was unavailable during planning after tool discovery. Targeted
reads and a context pack supplied the evidence. During EP-M1 it was available
again: a symbol search over the new module located `decide_lifecycle`,
`decide_publication`, and their private helpers in the indexed worktree. The
semantic index is used only as navigation; the contracts and proof evidence
come from the source and the verifier.

## Progress

- [x] 2026-10-20: Read repository instructions and rename the branch.
- [x] 2026-10-20: Complete two Wyvern reconnaissance tasks and protocol
      research.
- [x] 2026-10-20: Draft contracts, proof sketch, and implementation milestones.
- [x] 2026-10-20: Complete six-perspective expert review and reconcile findings.
- [x] 2026-11-18: Rebase onto `main` at `df8c445`; record Cranelift as out
      of scope.
- [x] 2026-12-08: Rebase onto `main` at `c7e90cb`; address review findings on
      credential acquisition, stale rejection, check ordering, bounded I/O,
      and ADR allocation.
- [x] 2026-12-08: Validate and publish the plan in draft pull request #190.
- [x] 2026-12-09: Obtain explicit approval; implementation authorized. PR title
      loses its `Plan:` prefix and the implementation Lody session is linked
      from its references.
- [x] 2026-12-09: EP-M1 policy, tests, proof, pins, and ADR 0010. Verus
      reports 19 verified obligations with zero errors, and all three negative
      controls were rejected before the proof was restored and re-verified.
      Rust gates for this milestone are pending a quieter host; see
      "Outcomes & retrospective".
- [x] 2026-12-09: The `repovecd` library compiles cleanly with all features
      after the EP-M2 and EP-M3 source work. The first all-targets pass then
      exposed test-target import and dead-code findings; those were fixed and
      the final focused compile/test runs are in progress behind the shared
      admission queue.
- [x] EP-M2: Deliver metadata-preserving HTTP and encrypted storage adapters.
      Source complete: versioned record, legacy reader, lease, bounded command
      runner, metadata-preserving wire adapter, and refresh exchange. Covered
      by record-codec, lease, command-runner, and real `systemd-creds` tests.
- [x] EP-M3: Deliver lifecycle orchestration and journal events. Source
      complete: `ensure_usable_token`, `report_rejection`, the operation
      budget, cancellation, witnesses, generations, events, identity HTTP
      adapter, and the listing command's lifecycle-backed credential source.
      Application tests, the operation-level event-emission cases, and the
      corrupt-record recovery cases pass; the full gate suite is recorded under
      EP-M4.
- [x] 2026-12-09: Reconciled the behavioural-test sources: the lifecycle
      world's fake errors and helpers are owned by one module, each target
      registers its scenarios once, and the step table scripts the refresh
      success the non-interactive rotation scenario expects. Fixed the
      lifecycle example's shadowed replacement value and an unused listing
      example import.
- [x] 2026-12-09: EP-M3 replaced the temporary token-returning store reader;
      the store now exposes only the record codec, the exclusive lease, and the
      encryption boundary, and every release goes through the lifecycle
      operation.
- [x] 2026-12-09: Split the lifecycle operation (`classify`, `commit`,
      `device`, and `refresh` modules), the OAuth adapter (`error`,
      `response`, and `support`), and the device-flow failure tests so every
      source file stays under the 400-line repository limit. The `repovecd`
      all-targets check is admitted and compiling behind the shared admission
      backlog.
- [x] 2026-12-09: Added the text and JSON event snapshot tests and the
      typed-failure snapshot required by the verification plan; the JSON
      capture uses the `tracing-subscriber` JSON formatter and the fixed
      generation keeps both formats deterministic. The snapshots were
      generated and the event tests pass; neither format records time or
      thread identifiers.
- [x] 2026-12-09: Added a real `systemd-creds` boundary test. This host has
      no usable non-interactive host key material (`InteractiveAuthenticationRequired`),
      so the test asserts the typed, redacted storage failure there; the
      end-to-end encryption round trip remains to be demonstrated on a
      provisioned host and is recorded as a limitation rather than claimed.
- [x] 2026-12-11: Added the separate-process lease test required by the
  verification plan: a child `sh` takes the lock file with `flock`, and the
  parent's `acquire_lease` must report `Busy`. This complements the
  cross-thread exclusion test with real process boundaries; the test passes.
- [x] 2026-12-11: `cargo test -p repovec-ci --test verus_gate_contract`
  passes all five contract tests for the pinned proof gate.
- [x] 2026-12-11: `github_token_lifecycle_bdd` passes all 12 scenarios,
  `repository_listing_e2e` passes 8 tests, and `repository_listing_lifecycle`
  passes 3 tests covering silent refresh before listing, `401` retirement of
  exactly the used generation, and reauthentication without a request.
- [x] 2026-12-11: The first BDD run exposed that `rstest-bdd` resolves a
  step's fixture by parameter name, so a no-op step declared as
  `_world: &mut World` was treated as a missing `_world` fixture. The two no-op
  steps now take `world` and deliberately ignore it; the other ten scenarios
  passed on that run.
- [x] 2026-12-11: `cargo test -p repovecd --test github_oauth_client`
      passes (4 tests) after the refresh test was pointed at the fixture's
      generic `/token` endpoint; the fixture separates device polling and
      refresh paths, unlike GitHub.
- [x] 2026-12-11: `cargo test -p repovec-core --test github_oauth_bdd`
      passes all five device-flow scenarios.
- [x] 2026-12-11: `cargo test -p repovec-core --lib` passes (510 tests),
      including the generated-history safety property over the lifecycle model.
- [x] 2026-12-09: `cargo test -p repovecd --lib` passes five consecutive
      times (205 tests), including the lifecycle, store, command-runner,
      event-snapshot, and real `systemd-creds` boundary tests.
- [x] 2026-12-11: The first full lint runs surfaced stale doctests and denied
  Clippy lints in the new code; all were fixed: a malformed `ReadyCredential`
  example, a stale `LifecycleState::from_status` expectation, two `.rsdoc`
  `DeviceFlowApi` signatures missing `_timeout`, `missing_const_for_fn`,
  `shadow_reuse` in the usability predicate, and eight test-model lints. The
  `repovecd` clippy pass then found 30 library lints and a further batch in the
  test and example targets; all were fixed, and the test assertion policy now
  sets Clippy's `allow-panic-in-tests` alongside `allow-expect-in-tests`. Both
  doctest suites and
  `cargo clippy -p repovec-core --all-targets --all-features -- -D warnings`
  pass; the equivalent `repovecd` clippy run is in progress.
- [x] 2026-12-11: Journal smoke passed in the transient user unit
  `repovec-token-lifecycle-proof-1796999333` (exit 0). The captured journal
  contained, in order, `token_loaded`, `token_expired`, `refresh_started`,
  `refresh_succeeded`, `token_stored`, `token_loaded`, `token_expired`,
  `reauthentication_required`, `token_stored`; the access, refresh, device, and
  user sentinels were absent. Evidence:
  `/tmp/journal-token-lifecycle-2-1-2.out`.
- [x] 2026-12-14: Whitaker's `no_std_fs_operations` denied three `std::fs`
  uses in the credential lease. The lease now takes the advisory lock with
  `rustix::fs::flock` on the capability-rooted `cap_std` file, so no ambient
  filesystem call remains; `rustix` is a Unix-only dependency of `repovecd`,
  and the developers guide records the decision. This is a real fix rather than
  a `dylint.toml` exclusion.
- [x] EP-M4: Demonstrate workflows, reconcile documentation, mark 2.1.2 done.
      The journal smoke ran in transient user unit
      `repovec-token-lifecycle-proof-1796999333` (exit 0) and produced the ten
      lifecycle events in order with every sentinel absent. The users' guide,
      developers' guide, and `docs/migrations/0-2-0.md` describe the record,
      the one-way migration, the exit status, `REPOVEC_GITHUB_CLIENT_ID`, and
      the journal events. Roadmap 2.1.2 is checked and marked complete.
- [x] 2026-12-20 (review round 6): Added a local-server workflow with the
      real lifecycle operation, OAuth/identity HTTP adapters, and encrypted
      store covering login, expiry, refresh, restart, and reauthentication.
      That earlier revision ran the shared driver in-process; the round-7
      entry below replaces it with the approved process-level runner, so the
      round-6 process-level phrasing was corrected. Reconciled the round-4
      budget decision, expanded module documentation, and updated runtime
      documentation examples for the store timeout. Commit-gate and
      hosted-assessment evidence is recorded separately in the pull request.
- [x] 2026-12-30 (review round 7): Completed the approved EP-M4 evidence.
      `crates/repovecd/tests/github_token_lifecycle_workflow.rs` now spawns
      the test-only `repovecd-token-lifecycle-probe` binary once per workflow
      step, so login, refresh, restart validation, rejected-refresh
      retirement, interactive reauthentication, and post-reauthentication
      validation each run in a fresh operating-system process against the
      parent-owned scripted loopback server and shared encrypted store. The
      final step performs the interactive reauthentication and checks the new
      access secret, new generation, prompt count, and ciphertext opacity; the
      in-process `token-lifecycle-test --scenario workflow` remains a
      demonstration and its documentation now says so. Storage reads, writes,
      and corrupt-record preservation are bounded by the operation deadline
      (`9e2e064`), refresh and device-code requests use the upstream `oauth2`
      adapter (`f136c68`), and the trace proof models witness, refusal, and
      grant provenance (`0f2f071`, 49 verified). Real `systemd-creds` evidence
      now includes a successful system-scope encrypt/decrypt round trip on
      this Linux host: the test binds a private host-secret directory over
      `/var/lib/systemd` inside a rootless user-and-mount namespace, and the
      production `SystemdCredsEncryptor` round-trips a committed record through
      real `systemd-creds` processes. The direct host-scope test still accepts
      only explicit unsupported-host diagnostics when host key material is
      unavailable.

- [x] 2026-12-30 (review round 8): Addressed the round-7 assessment findings.
      Storage workers now share a per-lease in-flight claim
      (`TokenStoreError::InFlight`) and a phase-controlled lease duplicate
      (`OperationControl`, `StorageGuard`, `ClaimedGuard`): a timeout before
      a mutation closure starts aborts the worker, closes the duplicate, and
      releases the advisory lock, while a timeout during an in-flight mutation
      closure retains the duplicate so no write can be in flight after release.
      In the round-11 repair the complete atomic-write sequence (including
      temporary create, write, flush, sync, rename, cleanup, and directory
      sync) and each backup rename attempt with its directory sync are one
      mutation closure; `write_atomically_checked` cleans up the unpublished
      temporary file before returning. The stalled-load/commit test now
      proves same-lease reuse returns `InFlight`, that a competing acquisition
      succeeds after the original lease is dropped, and that an aborted commit
      does not publish its replacement record. The namespace probe reports
      `NamespaceProbe::Usable` or an explicit `Unsupported` diagnostic with a
      narrowed capability marker list and fails the test on unexpected errors.
      The Verus trace model separates validation acceptance
      (`Action::AcceptValidation`: only an `Accepted` result records a witness;
      a passive `Validate` request records none), binds replacement publication
      to the most recent observed grant (`granted_current`), and models a
      post-commit refusal (`Obs::post_commit_refused`) that leaves a durable
      `Ready` record without output or witness; `make verus` reports
      `50 verified, 0 errors`. The Rust trace model mirrors the validation
      acceptance, current-grant, and post-commit refusal cases, with deterministic
      coverage labels and regenerated histories. The lease contract deviates
      for an uninterruptible mutation closure (the complete atomic write and a
      backup rename with its directory sync): the lock cannot be released while
      that filesystem sequence is in flight without allowing an overlapping
      write after release; a timeout before a closure starts releases the lock
      at the deadline.
- [x] 2027-01-01 (review round 15): Addressed the round-14 assessment
      findings on the command runner. `wait_for_child` now checks expiry and
      cancellation before each stream poll, again after the poll, and before
      accepting a child exit; `finish_exited_child` treats a completion first
      observed at or after the deadline as a timeout and terminates the
      process group. The gated regression test
      `completion_observed_after_the_deadline_is_reported_as_a_timeout`
      pre-drains a completed child's output, gates the runner across the
      deadline before it observes the exit, and asserts the timeout report;
      removing the expiry checks makes that test fail. The runner, credential
      transform, and developer guide now state the precise guarantee: the
      blocking `spawn` call cannot be preempted in safe Rust, so expiry is
      rechecked before spawning, a child whose spawn returns at or after the
      deadline is killed and reaped, and the wait stops at the deadline.
      `A-BOUNDED` remains a proposed deviation awaiting plan-owner approval.
- [x] 2027-01-01 (review round 20): Addressed the round-19 assessment findings
      on the stream-setup error path and the delayed-spawn test. `Streams::spawn`
      now documents that its caller kills and reaps the child with the bounded
      allowance, detaching the wait when that allowance expires, and then
      returns the original I/O error without reporting the reaping outcome,
      matching the call site in `run_invocation_with_wait`. `WaitContext` gains
      a test-only `stream_setup` seam in `TestSeams`, run through
      `observe_stream_setup` immediately before `Streams::spawn`; the
      delayed-spawn test records whether that seam ran and asserts it did not,
      so the post-spawn expiry check is independently verified to prevent
      stream use. Negative control: removing the post-spawn expiry check makes
      the test fail on that assertion. `A-BOUNDED` and the subprocess-bound
      limitation remain proposed deviations awaiting plan-owner approval.
- [x] 2027-01-01 (review round 19): Addressed the round-18 assessment finding
      on subprocess documentation. The `AbortCheck`, `encryptor`,
      `credential_transform`, `storage`, `command_runner`, and `streams`
      documentation now state that the pre-spawn abort/deadline check is not
      atomic with the blocking `spawn`: a worker that passes the check can
      start a child if the deadline expires before or during `spawn`, and that
      child is terminated when spawn returns. They also state that termination
      reaps within the bounded allowance or reports `reaped = false` and
      detaches the wait, matching `kill_and_reap`. The developer guide and ADR
      0010 carry the same wording. `A-BOUNDED` and the subprocess-bound
      limitation remain proposed deviations awaiting plan-owner approval.
- [x] 2027-01-01 (review round 18): Addressed the round-17 assessment finding
      on the delayed-spawn test's scheduling race. The test moved from
      `command_runner/tests.rs` into `command_runner/tests_deadline.rs`, where
      both gated deadline tests share a `VirtualClock` whose sixty-second
      deadline cannot elapse before the gated boundary (spawn or exit
      observation) is entered; the test advances the clock past the deadline
      only after gate entry. `run_invocation_with_wait` accepts the explicit
      `WaitContext` so the spawn test can inject the clock, while production
      `run_invocation` builds the context from the invocation. The exit
      observation test was reworked onto the same `VirtualClock`. Negative
      control: reverting `completion_timed_out` to ignore `is_expired()` makes
      the exit-observation test fail. `A-BOUNDED` and the subprocess-bound
      limitation remain proposed deviations awaiting plan-owner approval.
- [x] 2027-01-01 (review round 17): Addressed the round-16 assessment finding
      on the regression-test scheduling race. `WaitContext` accepts a
      test-only clock reading, and
      `completion_observed_after_the_deadline_is_reported_as_a_timeout`
      records a virtual sixty-second deadline, advances that clock past it
      only after the wait loop enters the exit-observation gate, and then
      releases the gate. Reverting `completion_timed_out` to ignore
      `is_expired()` makes the test fail. The mdtablefix reflow of the
      round-16 decision-log entry is applied in the following commit after
      hosted `check-fmt` reported it. `A-BOUNDED` and the subprocess-bound
      limitation remain proposed deviations awaiting plan-owner approval.
- [x] 2027-01-01 (review round 16): Addressed the round-15 assessment finding
      on the regression-test setup. `tests_deadline.rs` now drains the
      completed child under a five-second setup bound before recording the
      deadline, holds the child in a `ChildGuard` that kills and
      reaps it on any failure path, and gates entry with the same bound.
      `A-BOUNDED` and the subprocess-bound limitation both remain proposed
      deviations awaiting plan-owner approval; the documentation states the
      precise spawn guarantee rather than claiming a bound the blocking spawn
      call cannot meet.
- [x] 2026-12-31 (review round 12): Replaced relative storage timeouts with
      absolute `Instant` deadlines threaded through the operation budget, lease,
      store, worker, encryptor, and command runner. Storage reads check the
      abort/deadline after the ciphertext read and before decrypt; writes check
      before encrypt and before the atomic-write closure; `SystemdCredsEncryptor`
      checks the deadline and worker abort before spawning and passes only the
      remaining time to the command runner. Deterministic delayed-read and
      command-boundary tests cover both cases. Local gates on the candidate:
      `make check-fmt`, `make typecheck`, `make lint` (Clippy and Whitaker
      clean), `make validate-systemd`, `make markdownlint`, `make nixie`,
      `make verus` (`55 verified, 0 errors`), and `cs delta origin/main` passed
      (logs `/tmp/<gate>-2-1-2-token-refresh-and-expiry-handling-r12e.out` and
      `-r12f.out`). `make test` ran 1217 of 1221 tests with zero assertion
      failures; the `repovec-core::compile_time` trybuild fixture timed out at
      its 600 s bound while waiting in the shared build-limits compile-slot
      queue (the same fixture passed in the 9 m 57 s warm-up), so hosted CI
      must confirm it. `A-BOUNDED` remains a proposed deviation awaiting
      plan-owner approval.

## Surprises & discoveries

The baseline token type carries only bearer text and scopes. The wire adapter
discards expiry/refresh metadata, and the credential adapter persists only the
bearer. No current daemon entry point consumes a token lifecycle operation.
Existing device-code polling already uses an injected monotonic clock.

Roadmap item 2.2.1 (merged in #193) added the first stored-token consumer. The
`list_github_repositories` example and the listing composition test helpers
implement `UserTokenLoader` by calling the public
`EncryptedGitHubTokenStore::load_token` directly. Left in place, that path
would bypass expiry, retirement, and validation entirely, and after the EP-M2
format change it would either fail or release a token whose persisted status
forbids release. The listing adapter maps HTTP `401` to
`RepositoryListingError::AuthenticationRejected` but has no way to report the
rejection back to the store.

`github_token_store/command_runner.rs` spawns `systemd-creds`, writes all of
standard input, then calls `wait_with_output` with no deadline and no output
cap. The HTTP adapters already use blocking `reqwest` with a 10-second connect
and 30-second request timeout; the earlier 5-second connect figure in this plan
did not match the code. ADRs now live under `docs/adrs/` with four-digit
numbers, and `adr-0002` through `adr-0004` are allocated.

Current GitHub documentation describes expiring OAuth-app tokens and refresh
for device-flow grants.[^1] A structured web extraction confused device-code
lifetime with access-token lifetime; reading the full source resolved this. The
implementation must use returned metadata, not hard-coded eight-hour or
15-minute assumptions and not token-prefix guessing.

The pinned Verus release archive (`0.2026.09.06.8dea4a2`) no longer bundles a
Z3 solver, although older releases did. The build expects Z3 4.16.0. The
repository therefore pins `z3-solver==4.16.0.0` through `uv` as
`make install-z3`, and `make verus` sets `VERUS_Z3_PATH` to that environment's
binary. This adds no raw downloader and no skip path; a missing solver fails
`check-z3` with the install command.

The proof set needed more than 400 lines in one file, so the entry point
`verus/github_token_lifecycle.rs` declares `github_token_lifecycle_model` (the
independent relations) and `github_token_lifecycle_proof` (theorems and the
executable mirror). Each file stays under the repository limit.

EP-M2 verified the wire contract against GitHub's current OAuth documentation
and the `oauth2-test-server` 0.2.3 fixture. GitHub's device-flow and refresh
responses return `token_type: "Bearer"` (case-insensitive per RFC 6749) and may
omit `refresh_token_expires_in`; the fixture does omit it. Scopes cannot be
changed by a refresh. The fixture reports a revoked refresh credential as
`invalid_grant`, while GitHub documents `bad_refresh_token`; both are terminal
for a refresh request and are treated alike. Response bodies are now read
through explicit caps (16 KiB for token and device-code responses) rather than
`Response::json`, and a contradictory body carrying both a token and an OAuth
error is rejected instead of guessed at.

The `oauth2-test-server` fixture serves device polling at `/device/token` and
the standard refresh grant at `/token`, while GitHub uses one token URL for
both. The refresh integration test therefore uses a second OAuth client whose
token URL is the fixture's `/token`; production code keeps one endpoint pair.

`make test` on the pre-implementation baseline reproduced a host-dependent
trybuild timeout twice:
`repovec-core::compile_time::opaque_secrets_and_observer_bounds_fail_to_compile`
was killed at roughly 570-590 seconds while the shared compile-admission queue
held hundreds of jobs. The same failure appeared before any implementation
edit, so it is an admission-saturation artefact rather than a code defect; gate
evidence must distinguish the two.

## Decision log

- 2026-10-20: Proposed capability-driven refresh. The presence of a usable
  refresh credential, not application branding or token prefix, determines
  whether refresh is attempted. Keep requested scopes unchanged.
- 2026-10-20: Proposed one serialized lifecycle operation per credential store.
  A store-wide exclusive lease spans load, decision, network exchange, and
  commit; competing operations return a typed busy result. This avoids stale
  writers without introducing distributed generations or background actors.
- 2026-10-20: Proposed encrypted refresh-intent record before network I/O.
  Restart after an uncertain rotation requires device authorization. No retry
  of a potentially consumed refresh credential is automatic.
- 2026-10-20: Select Verus only for the pure transition model's safety over
  arbitrary histories. HTTP, journal delivery, cryptography, and filesystem
  durability remain integration contracts tested at their boundaries.
- 2026-12-08: Proposed a single credential source. The store no longer
  exposes a public token-returning load; every consumer, including the
  repository-listing command, obtains a stored user token through the lifecycle
  operation. Non-interactive consumers use a mode that never prompts and
  returns a typed reauthentication-required error instead.
- 2026-12-08: Proposed credential generations. Each committed access token
  carries a random 128-bit generation identifier, compared only for equality. A
  rejection report retires the stored credential only when its generation
  matches; otherwise it is recorded as stale and ignored. A random identifier,
  rather than a counter, stays unambiguous after corrupt-record recovery, where
  no previous counter can be read.
- 2026-12-08: Fixed the check order: known local deadlines are evaluated
  before any network request, a known-expired token is never sent for
  validation, and live validation applies only to a stored candidate not
  already validated or committed by the current process.
- 2026-12-08: Replaced per-step timeouts with one operation budget, a bounded
  subprocess contract, cooperative cancellation at step boundaries, and a lease
  whose maximum hold time is derived from that budget.
- 2026-12-08: Allocated the token lifecycle ADR as `adr-0005`, subject to a
  recheck when it is created; on 2026-12-30 a rebase onto `main` found
  `adr-0005` taken by the OAuth-retirement decision, so the ADR is
  `docs/adrs/adr-0010-github-token-lifecycle.md`.
- 2026-12-09: `decide_lifecycle` gained a `Validate` action beside the plan's
  `Use`/`Refresh`/`BeginDeviceFlow`/error set. Validation is policy (it is
  selected only for an unexpired, unwitnessed credential), so keeping it in the
  kernel avoids duplicating the deadline and witness rules in the adapter.
- 2026-12-09: The proof is split into three files for the 400-line limit. The
  independent relation stays in the model module; the mirror and theorems stay
  in the proof module; the entry point only declares them. `make verus` refuses
  to run without the pinned solver.
- 2026-12-09: Clock-consistency evidence applies only to a stored `Ready`
  credential. Non-ready states release nothing and re-evaluate their deadlines
  after any new commit, so a wall-clock anomaly there cannot cause an unsafe
  release. The Verus relation and the mirror follow the same order as the
  kernel: status first, then clock evidence, then validation, deadline, and
  recovery.
- 2026-12-09: A refresh is terminal on either `bad_refresh_token` or
  `invalid_grant`. The former is what GitHub documents; the latter is what the
  local fixture returns for a revoked refresh credential. Both mean the stored
  pair cannot be recovered, so both select device authorization rather than a
  retry.
- 2026-12-09: The lifecycle request carries an optional OAuth client
  identifier from the composition root, because a refresh exchange requires it
  and nothing else in the appliance configures it yet. The listing example reads
  `REPOVEC_GITHUB_CLIENT_ID` once at its composition root, behind an
  item-scoped `#[expect(clippy::disallowed_methods)]`, rather than adding a
  command-line flag: the command line, traversal, output, and exit codes stay
  unchanged. With an identifier, an expired credential refreshes; without one,
  an expired credential reports reauthentication required and an unexpired one
  is still validated. This stays inside the tolerated acquisition boundary.
  Revised later during review: without an identifier, an expired credential
  that still carries a refreshable pair reports a configuration failure and
  keeps its record intact, so supplying the identifier can repair the run; only
  an unrefreshable expired credential reports reauthentication required.
- 2026-12-09: Identity validation is one minimal `GET /user` request with
  redirects disabled: `200` accepts, `401` rejects, and every other status,
  transport failure, or timeout is uncertain. The response is drained through a
  64 KiB cap and discarded.
- 2026-12-09: The device-flow API takes a per-request timeout, and its
  `FlowControl` port answers both "stop now" and "the limit for the next
  request". The lifecycle bridges cancellation and the remaining operation
  budget to that port, so an in-flight request never exceeds the budget by more
  than its own remaining limit.
- 2026-12-09: A failed refresh-intent or replacement commit emits
  `refresh_failed` with `intent_commit_failed` or `replacement_commit_failed`
  and returns a storage error without releasing anything.
- 2026-12-09: (Superseded later the same day by the reader-removal entry
  below.) The temporary stored-token reader lived on the store as
  `load_ready_token(now)`, public only until EP-M3 replaced every consumer with
  the lifecycle operation.

- 2026-12-09: Test-arrangement deviation, recorded here rather than made
  silently: the behavioural feature keeps the "List repositories without
  prompting" scenario, driven through the same non-interactive operation the
  listing source calls. The planned "Bound a stalled credential command"
  scenario is not duplicated in that feature: the command runner owns the
  kill-and-reap promise, and its real-subprocess tests exercise the stalled,
  flooding, input-ignoring, and over-buffer cases directly. Duplicating it in
  the lifecycle BDD world would replace the real child process with a fake and
  weaken the evidence. The lifecycle-visible storage failure is covered by the
  store/operation tests.
- 2026-12-09: A refresh credential is rejected only when a successful,
  `400`, or `401` response names `bad_refresh_token` or `invalid_grant`. A
  `403`, `429`, or `5xx` response is uncertain even if it carries an OAuth
  error body, so it retires the pair conservatively and never masquerades as
  proof that the credential expired.
- 2026-12-17: Review repairs clarified three adapter contracts without changing
  the policy: a refreshable expired record missing `REPOVEC_GITHUB_CLIENT_ID`
  is a configuration failure that commits nothing (the separate rejected-token
  invalidation rule below still rotates its generation); an HTTP
  `Configuration` failure during refresh restores `Ready` before reporting; and
  an expiring refresh replacement without a non-empty refresh token is
  rejected. An uncertain refresh exchange still retires the pair, matching
  GitHub's rotation contract. The command runner now spawns in a process group
  and reports whether stdout capture completed, and the stdout cap is derived
  from the record limit.
- 2026-12-18: When live validation rejects an unexpired token and the client
  identifier is missing, the operation commits the preserved pair under a fresh
  `Ready` generation before returning the configuration failure. This
  invalidates other processes' witnesses for the rejected generation while a
  later invocation with the client identifier can still validate and refresh.
  Device-flow waits run in 250 ms slices and re-sample the budget before each
  slice, and the credential command runner drives nonblocking pipes from one
  event loop and reports `Incomplete` whenever termination interrupted stdout.
- 2026-12-19: Rejected-token invalidation now commits a zero effective access
  lifetime with the fresh `Ready` generation, so even a later validation
  reporting acceptance cannot release the known-rejected access token while the
  preserved refresh credential and deadline still allow a client-enabled retry.
  A generation-allocation failure retires the record with its existing
  generation; a storage commit failure leaves the previous `Ready` record and
  returns the storage error, the documented limit when durable storage cannot
  be updated. The command runner terminates the process group on stdout
  overflow before reaping and when overflow surfaces during the post-exit grace
  wait, including for same-group descendants that redirect both output streams.
- 2026-12-19 (review round 4): The witness registry now carries the elapsed age
  from issuance to the witness mark, so a wall-clock rollback cannot release an
  aged credential. The refresh path rechecks the budget after committing
  `Refreshing` and treats too little remaining as a durable intent requiring
  login; round 6 removes the earlier `Ready` restore so no request is sent and
  `Refreshing` stays durable. Device-flow publication rechecks cancellation
  after the final commit. The identity adapter keeps a `401` rejection when
  body draining fails, and the token response converter rejects an empty access
  token. Device-flow polling checks the step budget before recording an attempt
  or its metric, and `DeviceFlowOAuth` is no longer advertised as retryable
  without logging in. Post-exit output draining is capped at the invocation
  deadline and reports a timeout. Cleanup and lifecycle tests now use
  deterministic gates, explicit descendant-exit checks, ordered prompt/poll
  observations, and direct stale-event capture.
- 2026-12-09: EP-M3 removed the temporary token-returning store reader
  (`load_ready_token` and `CredentialReadError`). The store now exposes only
  the record codec, the exclusive lease, and the encryption boundary;
  `CredentialSession` remains the adapter seam the operation and its tests use.
  The listing command reaches credentials only through `UserCredentialSource`,
  and the device-flow example reloads through the held session.
- 2026-12-19 (review round 5): Rejected-token invalidation moved into the pure
  core policy. `LifecycleObservation::client_configured` selects
  `LifecycleDecision::InvalidateRejected`, the adapter only performs the
  selected rotation, and the Verus model adds `Commit::InvalidateRejected`,
  `rejected_decision`, `is_interactive`, and `invalidation_blocks_release`;
  `make verus` reports `21 verified, 0 errors`. Refresh publication and
  device-flow publication now both run `decide_publication` with wall-clock and
  monotonic elapsed evidence before committing `Ready`; device flow separates
  pending completion from persistence through `complete_device_flow_pending`.
  `WitnessRegistry` operations are fallible, mapping poisoned-lock or registry
  failures to `ConfigurationError::Witness`, and rejection reporting clears the
  witness fail-closed before taking the lease. Listing composition injects the
  full `UserTokenAdapters` bundle through `EncryptedUserTokens::with_adapters`,
  splits `traverse_listing` from credential acquisition as a pure query, and
  renames the operation entry to `run_credential_lifecycle`. Tests added
  cancellation checkpoints, monotonic and wall budget expiry, budget extension
  overflow, adapter mapping cases, a poisoned-witness fail-closed test, listing
  seam tests, and an injection test over fake HTTP, clock, generation, sleeper,
  and cancellation adapters.
- 2026-12-20 (CodeScene follow-up): The hosted CodeScene delta flagged new
  duplication and large-assertion advisories introduced with round 5.
  Device-flow completion and pending entry points share one traced runner while
  preserving outcome metrics on the standalone path; configuration adapter
  failures share one mapping; cancellation tests share a fixture and assertion
  helpers; and the unused device-flow fake builds its error through one helper.
  `cs delta origin/main` reports no issues.
- 2026-12-20 (review round 6): Addressed the remaining implementation and proof
  findings. Refresh and device-flow publication now recheck cancellation, the
  operation budget, and both deadlines after the durable `Ready` commit before
  releasing or emitting success; deterministic commit hooks and wrapper tests
  cover expiry during commit, cancellation at each refresh/device boundary, and
  failed retirement or migration events. Refresh intent budget exhaustion
  leaves durable `Refreshing` and sends no request; device authorization
  extends by the advertised lifetime capped at the 15-minute limit, and every
  storage call receives the smaller of 30 seconds and the remaining budget.
  Missing-client decisions moved to core
  `LifecycleDecision::ConfigurationRequired`; public lease and
  `CredentialSession` access are isolated so no caller loads a token outside
  the lifecycle; corrupt backups use atomic no-replace rename with a collision
  test; and witness clearing precedes store opening in rejection reporting. The
  Verus model now covers failed persistence with old or new complete records,
  output history and pair identity, generation used/retired freshness with its
  explicit collision assumption, and checked Rust duration conversion;
  `make verus` reports `41 verified, 0 errors` across eight modules. A Rust
  production-model relation proptest, deterministic trace coverage, and
  generated histories of length 0 to 128 complement the proofs. EP-M4's
  process-level local-server workflow uses the real lifecycle operation, real
  OAuth/identity HTTP adapters, and the encrypted store against a scripted
  loopback server for login, expiry, refresh, restart, rejected-refresh
  retirement, interactive reauthentication, and final validation
  (`cargo test -p repovecd --all-features --test github_token_lifecycle_workflow`);
  the `token-lifecycle-test --scenario workflow` demonstration covers the same
  sequence in-process. Real `systemd-creds` evidence now includes a successful
  system-scope round trip through the production encryptor using a rootless
  namespace over a private credential-secret directory, while the direct
  host-scope test accepts only explicit unsupported-host diagnostics. All
  changed Rust modules now carry at least three module-documentation lines, and
  runtime documentation examples take the store timeout.
- 2026-12-30 (review round 8, updated round 11): Chose a per-lease in-flight
  claim and phase-controlled duplicate over releasing the advisory lock
  unconditionally at the deadline. Unconditional release would let a later
  write start while an earlier worker was still inside an uninterruptible
  filesystem call, so the earlier write could overwrite the later one. In the
  round-11 repair the complete atomic-write sequence (temporary create, write,
  flush, sync, rename, cleanup, and directory sync) and each backup rename
  attempt with its directory sync are single mutation closures; a timeout
  before a closure starts aborts the worker and releases the duplicate, while a
  timeout during a closure retains it until the closure returns. This preserves
  exclusion and ensures no filesystem write runs after lease release. This
  narrower contract is recorded in the decision log and submitted for
  assessment approval. The proof model was strengthened rather than weakened:
  validation requests record no witness until an `Accepted` result is observed,
  replacement pairs must match the most recent grant, and a post-commit refusal
  transition preserves the durable `Ready` record with no witness or output.
  The existing `post_commit_refusal_leaves_ready_without_output` lemma is
  described as a corollary of the transition relation, not independent
  persistence evidence.

- 2026-12-30 (review round 8, proposed narrower lease contract, updated in
  round 11): `A-BOUNDED` says every lease hold is bounded by the operation
  budget. The implementation aborts any storage worker that times out while
  reading, decrypting, encoding, encrypting, inspecting metadata, or before it
  claims its mutation closure, and closes the duplicated lease descriptor so
  the advisory lock is released at the deadline. The complete atomic-write
  sequence (temporary create, write, flush, sync, rename, cleanup, and
  directory sync) and each backup rename attempt with its directory sync are
  single mutation closures that cannot be cancelled through Rust or `cap_std`
  APIs. An in-flight mutation closure retains the duplicate until that closure
  returns; a timeout before a closure starts releases the duplicate and
  prevents the closure. Releasing the lock while a closure is in flight would
  allow a later writer to commit first and the older rename to overwrite it,
  violating the plan's "no write may be in flight after the lease is released"
  rule. The duplicate is therefore retained across the closure and closed
  immediately when it returns. This is a proposed narrowing of the approved
  lease-bound contract for the complete mutation closure, not a claim that an
  uninterruptible kernel rename can be aborted; approval is requested through
  the assessments. The alternative of abandoning exclusion was rejected.

- 2026-12-30 (review round 9): Addressed the round-8 assessment findings.
  `preserve_corrupt` now checks `is_aborted` before every numbered backup
  rename, so a timeout during a colliding rename stops the retry loop instead
  of moving the credential after the deadline; the abort is recorded in the
  shared phase control and covered by a deterministic collision-then-timeout
  test. Every detached storage worker now holds a slot in a process-wide
  `WorkerPool` from spawn until its thread actually returns, and a new
  operation returns `StorageTimeout` when the pool is full; a test verifies the
  cap and slot release. The stalled-load/commit regression now releases the
  stalled worker, waits for it to finish, and only then decodes the stored
  record, proving the aborted commit leaves the original credential rather than
  checking before the worker unwinds. The only remaining hold past a deadline
  is the complete atomic-write mutation closure or a backup rename closure with
  its directory sync; the round-10 repair brings temporary writes and backup
  directory syncs into the same retained mutation closure so no write runs
  after release. The proof model now tracks consumed grants: a replacement
  consumes the latest observed grant, a retired pair cannot be re-committed
  under a fresh generation without a new grant, and
  `replacement_requires_unconsumed_grant` plus
  `retired_pair_requires_new_grant` provide proof-level negative controls.
  `make verus` reports `53 verified, 0 errors`. The narrower lease contract
  recorded in round 8 remains a proposed deviation for `A-BOUNDED`, awaiting
  plan-owner approval; the implementation otherwise meets the approved plan.

- 2026-12-30 (review round 10): Resolved the round-9 assessment findings.
  - Backup timeout race closed. `OperationControl` now keeps one `aborted`
    flag and one `in_flight` slot with sequentially consistent atomics. Every
    filesystem mutation runs through `run_mutation`, which refuses after an
    abort, claims the in-flight slot before calling the closure, rechecks the
    abort, runs the closure, and clears the slot on return. `abort_or_retain`
    records the abort first and then decides `Retain` only when a closure holds
    the slot; repeated timeout checks while the same closure is still running
    continue to retain. Each numbered backup rename attempt uses this protocol,
    so there is no gap between an abort check and a rename syscall; a timeout
    between attempts releases the lease and prevents every later rename.
    Deterministic tests cover abort before a mutation, an in-flight mutation
    with a concurrent timeout (including a repeated timeout), timeout inside a
    colliding backup rename, and timeout after a colliding rename returns but
    before the next attempt.
  - Lease-acquisition timeout race and temporary writes reconciled. The
    bounded acquisition worker now only opens the stable lock file; `flock`
    and its in-flight checks run in the caller after the bounded open
    returns, so no worker can acquire or retain the advisory lock after a
    timeout. A deterministic delayed-open test proves the resumed worker closes
    its descriptor without locking. The complete atomic-write sequence
    (temporary create, write, flush, sync, rename, cleanup, and directory sync)
    is now one claimed `run_mutation` closure, and each backup rename attempt
    claims its directory sync inside the same closure, so no temporary-file
    write or sync runs after lease release; the `WritePhase` trait no longer
    exposes a pre-rename abort gap. The old claim that every filesystem
    mutation uses `run_mutation` is corrected and the developer guide records
    the complete closure.
  - Ciphertext limits reconciled. `record.rs` defines the supported ciphertext
    limit as the base64 expansion of the 64 KiB plaintext limit plus an 8 KiB
    header allowance; the command runner's stdout cap uses that ciphertext
    limit plus one sentinel byte. `write_record` rejects ciphertext above the
    limit before writing, and `read_record` reads at most the limit plus one
    sentinel byte before returning `RecordTooLarge`, so a large corrupt file
    cannot cause an unbounded allocation. Near-limit base64 round-trip and
    oversized read/write rejection tests cover the boundary.
  - Lease acquisition and store opening are inside the operation budget. The
    production composition root creates one `OperationBudget` before opening
    the store and uses bounded store open and bounded lease acquisition
    (`STORAGE_TIMEOUT` capped by the remaining budget, each bounded on the
    storage worker; the non-blocking `flock` runs in the caller after the
    bounded lock-file open). A timed store open returns storage; a timed lease
    acquisition returns budget-exceeded without leaving a held lease because
    only the open runs on the worker and a delayed worker closes its descriptor
    without locking, while an in-flight claim from another worker maps to
    busy. `LifecycleInvocation` passes the same budget into
    `run_credential_lifecycle_with_budget` and
    `run_stored_credential_lifecycle_with_budget`, and
    `report_rejection_for_store_with_budget` continues with it; the rejection
    path bounds lease acquisition the same way. Tests prove an exhausted shared
    budget starts no load or HTTP call, a later refresh and its commits receive
    only the remaining budget, and production open, contention, and
    bounded-acquisition refusals map to the expected categories without sending
    a request.
  - Replacement-proof domain corrected. `replacement_allowed` no longer
    requires the recovered record's refresh metadata to match the granted pair;
    `replacement_pair_matches` binds the new `Ready` record's refresh presence
    to the newly granted pair, so an initial login from an empty store can
    publish a refresh-bearing grant.
    `initial_login_publishes_granted_refresh_presence` proves the conditional
    metadata binding for any such valid applied replacement, and the concrete
    witness `initial_login_refresh_grant_publishes` establishes an empty-store
    refresh-bearing grant transition that emits `Output::Publication` for the
    new generation and granted pair; the Rust trace model also models grants
    with and without a refresh credential, including an initial login with
    refresh and a deterministic coverage label.
  - Negative control strengthened. `replacement_requires_unconsumed_grant`
    now applies a retirement between the first and second replacement, so the
    second attempt sees `!is_ready` and still has the `granted_current` and
    non-zero access conditions; only the consumed-grant guard refuses it.
    Temporarily removing `grant_unconsumed` from `replacement_allowed` made
    both this lemma and `retired_pair_requires_new_grant` fail
    (`52 verified, 2 errors`); restoring it, then adding the concrete
    initial-login witness, returns `55 verified, 0 errors`.
  - Grant-identity assumption made explicit. `step_grant` is documented as
    recording whatever pair the external issuer supplies; the model proves an
    observed grant is consumed at most once and cannot be reused without a
    later grant event, while distinct pair identities from the external issuer
    remain an explicit assumption in the proof module, ExecPlan, and developer
    guide.
  - Namespace probe classification completed: the hosted runner reports
    `unshare: write failed /proc/self/uid_map: Operation not permitted`, which
    is now classified as an explicit unsupported-host capability failure rather
    than an unexpected probe error; the direct host-scope path remains
    unchanged.
  - `A-BOUNDED` remains unresolved without plan-owner approval: the approved
    plan bounds every lease hold by the operation budget, while the plan also
    forbids any write in flight after the lease is released. Uninterruptible
    filesystem mutations (the complete atomic write including its rename and
    directory sync, and backup preservation rename with directory sync) cannot
    be cancelled, and neither releasing the lock during them nor changing the
    approved persistence representation/mechanism is permitted without explicit
    approval. The implementation keeps exclusion during those closures and
    releases immediately after them. The proposed narrower contract recorded
    in rounds 8 and 9 still awaits explicit plan-owner approval; no human
    approval is recorded in the pull request. `Bounded I/O` therefore cannot
    meet the original `A-BOUNDED` bound without a decision from the plan
    owner.
  - Hosted CodeScene dedup: the `tests_budget.rs` duplication reported on
    `467d9a7` was removed with shared assertion and device-flow helpers in
    commit `0478f04`; hosted CI on that commit is green.
  - Round-11 assessment reply fixes: the round-10 ExecPlan reply identified the
    ciphertext-read limit and unbounded read issues; both limits now derive
    from the plaintext limit plus the encryption header allowance and the read
    path reads one sentinel byte past the limit. The execution record above is
    corrected to state that an in-flight mutation closure retains the lease
    until it returns.

- 2026-12-30 (review round 11): Addressed the round-10 assessment findings.
  - Lease-acquisition race closed by bounding only the lock-file open worker;
    non-blocking `flock` and in-flight checks run in the caller. A delayed
    open worker cannot acquire or retain the lock after a timeout, and a
    deterministic delayed-open test covers the boundary.
  - Temporary-write gap closed by claiming the complete atomic-write sequence
    and each backup rename with its directory sync as single mutation
    closures. No temporary-file create, write, flush, sync, cleanup, or
    directory sync runs after lease release; the developer guide and decision
    log record the complete closure. `A-BOUNDED` remains a proposed deviation
    requiring plan-owner approval for this wider retained closure.
  - Ciphertext limits aligned with `systemd-creds` base64 output: the supported
    ciphertext limit is the base64 expansion of the 64 KiB plaintext limit plus
    an 8 KiB header allowance; the write path rejects larger ciphertext, the
    read path reads at most the limit plus one sentinel byte, and a large
    corrupt file cannot cause unbounded allocation. Near-limit base64 round-trip
    and oversized read/write rejection tests cover the boundary.
  - Proof inventory updated with the concrete
    `initial_login_refresh_grant_publishes`
    witness while keeping `initial_login_publishes_granted_refresh_presence`
    as the conditional metadata lemma; `make verus` reports `55 verified,
    0 errors`.
  - Hosted CodeScene repair: `tests_budget.rs` deduplication in `0478f04`
    cleared the hosted duplication failure; hosted CI passed on that commit and
    on `72c61a1`.

- 2026-12-31 (review round 12, updated round 13): Resolved the round-12
  ExecPlan assessment storage-deadline defect, then the round-13 finding that
  the deadline still became a fresh relative timeout at the spawn boundary.
  Storage deadlines are absolute `Instant` values threaded from
  `OperationBudget::step_deadline_limit` through `CredentialLease`,
  `EncryptedGitHubTokenStore`, the detached storage worker, the encryptor, and
  `CommandInvocation::deadline`, rather than a relative timeout restarted after
  each wait. `OperationBudget::step_deadline` returns the earlier of the
  operation budget deadline and `now + fixed` limit (an overflowing fixed limit
  keeps the budget deadline), and `step_limit` is derived from it; the
  device-flow bridge and rejection paths expose the same absolute step
  deadline. A storage read checks the shared abort/deadline `AbortCheck` after
  the ciphertext file read returns and before starting decryption, and a write
  checks it before encrypting and before claiming the atomic-write mutation
  closure. `SystemdCredsEncryptor` caps the absolute deadline at its 30-second
  command limit and propagates a scoped cancellation predicate through
  `with_abort`; `credential_transform` checks both before invoking the runner
  and passes the same absolute deadline and predicate. `SystemCommandRunner`
  rechecks the deadline and cancellation state before spawning ("a spawn
  delayed past the deadline terminates the child" and "a cancelled invocation
  does not spawn a child"), rechecks immediately after spawning to kill a late
  child, and waits against the original absolute deadline. Deterministic tests
  prove a read stalled past its deadline never starts decrypt (the test waits
  for the worker's in-flight claim to clear rather than sleeping), a decrypt
  started just before the deadline receives the shared absolute deadline, a
  past-deadline systemd encryptor starts no command, a delayed spawn terminates
  its child, and a cancelled invocation never invokes the spawn step; budget
  tests cover the derived step deadlines. `docs/developers-guide.md` records
  the absolute deadline and cancellation behaviour. `A-BOUNDED` remains a
  proposed deviation awaiting plan-owner approval; no human approval is
  recorded.
- 2027-01-01 (review round 14): Cleared the hosted CodeScene failure on
  `036bf6c` by extracting the command runner's wait, process-group, and reaping
  helpers into `command_runner/wait.rs` and its timeout and capture outcome
  construction into `command_runner/outcome.rs`, leaving
  `command_runner/mod.rs` as the invocation and spawn sequence.
  `wait_for_child` now takes the grouped `WaitContext` rather than five
  separate arguments, and `Captured::empty()` supplies the empty capture for a
  child killed immediately after a delayed spawn. The delayed-read regression
  test waits for the worker's in-flight claim to clear before asserting decrypt
  was not called. `cs delta origin/main` reports no issues.
- 2027-01-01 (review round 15): Addressed the round-14 assessment findings on
  the command runner. The wait loop checks expiry and cancellation before and
  after each stream poll and before accepting an observed exit; a completion
  observed at or after the deadline is reported as a timeout and its process
  group is terminated. A gated regression test pre-drains the completed child's
  output, gates the runner across the deadline before the exit is observed, and
  asserts the timeout report; removing the expiry checks makes the test fail.
  The runner, credential transform, and developer guide now state that the
  blocking `spawn` call cannot be preempted in safe Rust: expiry is rechecked
  before spawning, a child whose spawn returns at or after the deadline is
  killed and reaped, and the wait stops at the deadline. The wait logic is
  unified across platforms and grouped behind `StopReason` and `ExitedChild`.
  `A-BOUNDED` remains a proposed deviation awaiting plan-owner approval.
- 2027-01-01 (review round 16): Bounded the exit-deadline regression-test
  setup: the child is drained under a five-second setup bound before the
  deadline is recorded, a `ChildGuard` kills and reaps it on any failure path,
  and gate entry uses the same bound. The subprocess-bound limitation is
  recorded as a second proposed deviation awaiting plan-owner approval: the
  approved plan puts spawn and exit under one deadline, while the blocking
  `spawn` call cannot be preempted in safe Rust. The runner documents the
  precise guarantee (expiry rechecked before spawning, a late child killed and
  reaped when spawn returns, and the wait stopping at the deadline).
- 2027-01-01 (review round 17): Removed the scheduling race from
  `completion_observed_after_the_deadline_is_reported_as_a_timeout`.
  `WaitContext` takes a test-only clock reading; the test records a virtual
  sixty-second deadline, advances that clock past it only after the wait loop
  enters the exit-observation gate, then releases the gate. Reverting
  `completion_timed_out` to ignore `is_expired()` makes the test fail.
  `A-BOUNDED` and the subprocess-bound limitation remain proposed deviations
  awaiting plan-owner approval.
- 2027-01-01 (review round 18): Removed the delayed-spawn test's scheduling
  race. `a_spawn_delayed_past_the_deadline_terminates_the_child` moved into
  `tests_deadline.rs` and uses the same `VirtualClock` as the exit-observation
  test: the sixty-second deadline is virtual, the clock advances past it only
  after the spawn gate is entered, and `run_invocation_with_wait` threads the
  explicit `WaitContext` for the injected clock. Reverting
  `completion_timed_out` to ignore `is_expired()` makes the exit-observation
  test fail. `A-BOUNDED` and the subprocess-bound limitation remain proposed
  deviations awaiting plan-owner approval.
- 2027-01-01 (review round 19): Corrected the subprocess documentation for the
  round-18 assessment. The `AbortCheck`, `encryptor`, `credential_transform`,
  `storage`, `command_runner`, and `streams` documentation, the developer
  guide, and ADR 0010 now state that the pre-spawn abort/deadline check is not
  atomic with the blocking `spawn`: a worker that passes it can still start a
  child when the deadline expires before or during `spawn`, and that child is
  terminated when spawn returns. They also state that termination reaps within
  the bounded allowance or reports `reaped = false` and hands the wait to a
  detached reaper thread. `A-BOUNDED` and the subprocess-bound limitation
  remain proposed deviations awaiting plan-owner approval.
- 2027-01-01 (review round 20): Corrected the stream-setup error documentation
  and independently verified the post-spawn check. `Streams::spawn` documents
  that the caller kills and reaps within the allowance, detaching the wait when
  that allowance expires, and returns the original I/O error without reporting
  the reaping status. `WaitContext::with_test_seams` takes a `TestSeams` with
  an optional `stream_setup` hook, invoked through `observe_stream_setup`
  immediately before `Streams::spawn`; the delayed-spawn test asserts that hook
  did not run, and removing the post-spawn expiry check makes that assertion
  fail. `A-BOUNDED` and the subprocess-bound limitation remain proposed
  deviations awaiting plan-owner approval.

## Outcomes & retrospective

### EP-M1 (2026-12-09)

- Added `repovec_core::github_oauth::lifecycle` with the pure decision,
  publication, and rejection functions, the metadata predicates, and the unit,
  property, and generated-history test suites.
- Added `verus/github_token_lifecycle.rs` and its two modules. `make verus`
  reported `19 verified, 0 errors` with `VERUS_Z3_PATH` pointing at the pinned
  Z3 4.16.0.
- Negative controls, each applied alone and then restored:
  1. Changing the deadline comparison from `>=` to `>` in the relation made
     `use_is_safe` and both mirror refinements fail (`16 verified, 3 errors`).
  2. Removing the generation comparison from `apply_rejection` made
     `stale_rejection_preserves_store` fail (`18 verified, 1 error`).
  3. Permitting `Use` from `Refreshing` made `use_is_safe` fail
     (`18 verified, 1 error`).
  The restored proof returned to `19 verified, 0 errors`.
- Added the pinned Verus and Z3 installation path, ADR 0010, and the
  documentation index and technical-design links.
- Residual limitation: the Rust gates for this milestone were not yet run on
  the saturated host when the milestone's proof evidence was recorded; they are
  required before the milestone commit is accepted.

### EP-M2 and EP-M3 source delivery (2026-12-09)

- The encrypted record is a magic-prefixed, versioned JSON document with a
  64 KiB limit, an explicit legacy reader for pre-2.1.2 bearers, and typed
  failures for unsupported versions, truncation, and inconsistent fields. A
  prefixed record that fails to decode is never retried as a legacy bearer.
- The store exposes the exclusive `CredentialLease`: a stable sibling lock file
  taken with a non-blocking advisory `flock` on the capability-rooted file. The
  arbitrary token-returning load and the temporary `load_ready_token` reader
  were removed; every release goes through the lifecycle operation.
- `SystemCommandRunner` now bounds spawn, standard input, both output streams,
  and exit with one deadline; it caps standard output, truncates standard
  error, kills through the child handle, and hands an unreapable child to a
  detached reaper. Tests use real `/bin/sh` children for the stalled, flooding,
  input-ignoring, and over-buffer cases.
- The OAuth wire adapter parses token type, access and refresh lifetimes
  independently, rejects conflicting success/error fields, and bounds response
  bodies; `refresh_credential` exchanges one refresh credential and classifies
  `bad_refresh_token` and `invalid_grant` as terminal.
- `repovecd::github_token_lifecycle` implements `ensure_usable_token`,
  `report_rejection`, and `recover_credential` with the fixed order of checks,
  one refresh, one fallback device authorization, the 120-second budget plus
  one 15-minute interactive extension, cooperative cancellation, per-step
  timeouts, generations, witnesses, and the documented events. The listing
  command's user-store mode now obtains its credential from this source and
  reports a rejected generation before mapping the failure.
- Application tests cover the witnessed release, one validation, expired
  refresh, one device flow, non-interactive reauthentication,
  rejected-with-refresh rotation, transient failure, uncertain refresh
  retirement, failed replacement commit, and matching/stale rejection reports.
  Listing integration tests cover silent refresh before listing, a `401`
  retiring exactly the used generation, a store needing reauthentication
  failing without a request, and a witnessed credential listing with no refresh
  or store write. Operation-level event-emission cases and corrupt-record
  recovery cases assert that removing an emission or the pre-login preservation
  fails the suite.
- Validation evidence (2026-12-14): `cargo test -p repovecd --lib` passes 216
  tests; the focused BDD, listing-lifecycle, listing end-to-end, and OAuth
  client suites pass; the journal smoke test records the expected redacted
  event order in unit `repovec-token-lifecycle-proof-1796999333`; `make verus`
  reports 19 verified, 0 errors. The full local sequential gate suite did not
  complete because compiler admission stayed saturated; hosted CI results are
  recorded separately in the pull request checks.

### Review round 6 validation (2026-12-20)

- `make verus` reports `41 verified, 0 errors` over the split model, history,
  event, and trace proof modules.
- `cargo test -p repovec-core --lib github_oauth::lifecycle` passes 57 tests,
  including the independent production-model relation and generated histories
  of length 0 to 128.
- `cargo test -p repovecd --lib github_token_lifecycle` passes 77 tests,
  including post-commit freshness, cancellation boundaries, storage budget
  propagation, and retirement-event ordering.
- `cargo test -p repovecd --all-features --test github_token_lifecycle_workflow`
  passes the process-level local-server workflow, including interactive
  reauthentication and post-reauthentication validation.
- The real `systemd-creds` boundary tests pass: the host-scope test accepts only
  explicit unsupported-host diagnostics on this non-root host, and the
  system-scope round-trip test succeeds through the production encryptor by
  binding a private credential-secret directory over `/var/lib/systemd` in a
  rootless user-and-mount namespace.
- `cargo test -p repovecd --all-features --lib github_token_store::systemd_creds_tests`
  passes both real `systemd-creds` tests, and
  `cargo run -p repovecd --example token-lifecycle-test -- --scenario workflow`
  completes the in-process demonstration.

Planning-only note (superseded): no feature or proof had been implemented at
approval time, no implementation gate had been claimed, and the roadmap task is
not complete until EP-M4.

## Context and orientation

Baseline: commit `c7e90cb0a64e7e431fde5d65b574848a9020a199`, the `main` head
this plan was last rebased onto. Confirm every path and symbol named below
against the actual tree before implementation starts.
`crates/repovec-core/src/github_oauth/mod.rs` defines `AccessToken`,
`DeviceAuthorization`, and `TokenPollOutcome`. The authorization's `expires_in`
limits device-code polling, not the issued access token.

`crates/repovecd/src/github_device_flow/mod.rs` defines `DeviceFlowApi`,
`TokenStore`, `Sleeper`, `DeviceFlowRuntime`, and `complete_device_flow`.
`polling.rs` in that directory enforces device-code deadlines. Extend the
application boundary coherently, updating every private caller and doctest. Do
not add aliases just to preserve pre-1.0 internal signatures.

`crates/repovecd/src/github_oauth_client/wire.rs` maps token HTTP responses;
`mod.rs` owns `GitHubOAuthClient`, and `endpoints.rs` owns the validated
`DeviceFlowEndpoints` URLs that the refresh request must reuse. Shared
device-flow test doubles live in `github_device_flow/tests_support.rs`; extend
them in preference to adding parallel fixtures. `github_token_store/mod.rs` owns
`EncryptedGitHubTokenStore::store_token` and `load_token`; its
`atomic_write.rs` already implements replace-and-sync persistence, and
`command_runner.rs` implements the unbounded `SystemCommandRunner` described
under “Surprises & discoveries”. Preserve the credential name
`repovec-github-oauth-token` and filename `github-oauth-token.cred`.

Roadmap item 2.2.1 owns `crates/repovecd/src/github_rest/` (shared traversal,
status classification, and the `GitHubCredential` principal type) and
`crates/repovecd/src/repository_listing_command/`. Its `credential.rs` defines
the `UserTokenLoader` port and `acquire`; `mod.rs` maps listing failures. The
production loader lives in
`crates/repovecd/examples/list_github_repositories.rs`, and test loaders in
`crates/repovecd/tests/common/listing_composition.rs`. The installation-token
path reads an already-issued token from standard input and is outside this task.

Existing executable evidence lives in
`crates/repovecd/examples/device-flow-test.rs`. Existing tests include
`crates/repovecd/tests/github_oauth_client.rs`, the device-flow and token-store
`tests.rs` modules, and
`crates/repovec-core/tests/features/github_oauth.feature`. The daemon's
`main.rs` currently initializes tracing and runs startup validation only.

## Conformance basis

The upstream basis is `docs/roadmap.md` section 2.1.2 and
`docs/repovec-appliance-technical-design.md`, sections “Control plane” and
“Authentication: device flow”, at the baseline above. There is no separate
Terms of Reference. ADR 0001
(`docs/adrs/adr-0001-repovec-directory-provisioning.md`) continues to govern
directory ownership. ADR 0002
(`docs/adrs/adr-0002-shared-github-rest-traversal.md`) governs the listing
traversal and explicitly excludes token issuance and refresh; this task must
not change its decisions. ADR 0010
(`docs/adrs/adr-0010-github-token-lifecycle.md`) records this task's lifecycle
decision and proof scope.

Use these trace identifiers:

- R-EXP: detect expiry, including known deadlines and authenticated rejection;
  EP-M1/EP-M3, evidence in policy and lifecycle tests.
- R-RECOVER: refresh where available, otherwise initiate device flow;
  EP-M2/EP-M3/EP-M4, evidence in protocol fixtures and executable scenarios.
- R-JOURNAL: log lifecycle events to journald;
  EP-M3/EP-M4, evidence in captured tracing and an actual journal smoke test.
- A-BOUNDARY: inward dependencies, encrypted persistence, restart permission
  policy, and no secret disclosure; all milestones, adapter tests and review.
- P-SAFETY: never release a known expired, invalidated, or uncommitted token;
  EP-M1 proof, EP-M2 persistence tests, EP-M3 transition tests.
- P-STALE: a rejection report retires only the credential generation it
  names; EP-M1 proof, EP-M3 application tests, EP-M4 listing scenario.
- A-SOURCE: every consumer obtains a stored user token only through the
  lifecycle operation; EP-M2 visibility change, EP-M3 listing rewiring.
- A-BOUNDED: every subprocess, HTTP request, and lease hold is bounded by the
  operation budget; EP-M2 runner tests, EP-M3 budget and cancellation tests.

Required reading before implementation:
`docs/rust-testing-with-rstest-fixtures.md` for fallible fixtures;
`docs/rstest-bdd-users-guide.md` for behavioural runners;
`docs/reliable-testing-in-rust-via-dependency-injection.md` for clock and I/O
seams; `docs/rust-doctest-dry-guide.md` for `.rsdoc` examples;
`docs/complexity-antipatterns-and-refactoring-strategies.md` for small cohesive
modules; and `docs/ortho-config-users-guide.md` if configuration wiring
changes. Also read `docs/documentation-style-guide.md`, `docs/users-guide.md`,
and the GitHub OAuth section of `docs/developers-guide.md`.

Load `codegraph-mcp`, `hexagonal-architecture`, and `rust-router` skills. Use
`rust-verification` and `verus` for EP-M1, `firecrawl-mcp` for external
contract gaps, and `execplans` to maintain this document. The pinned nightly is
whatever `rust-toolchain.toml` names at implementation time
(`nightly-2026-12-02` at this baseline); borrow-checker posture is unverified,
so no ownership design should depend on an assumed Polonius mode. No ownership
workaround is proposed.

## Behavioural contracts and abstract specification

Define the specification before writing the implementation. A credential has an
identity, optional access expiry, optional refresh credential and its expiry,
and a status. A credential identity is an abstract label, not a logged secret
or token prefix. Its concrete representation is the generation defined below.
Absent expiry means “no advertised deadline”, not “cannot be revoked”. Legacy
records have unknown expiry and unknown permissions.

The states are `Empty`, `Ready`, `Refreshing`, and `NeedsDeviceFlow`. `Ready`
means durably stored, not necessarily unexpired. The pure decision receives
state, time evidence, and any authoritative rejection. It produces `Use`,
`Refresh`, `BeginDeviceFlow`, or a typed error/wait outcome. A token may be
released only from `Ready`, with no rejection and no reached known deadline.
Equality at a deadline counts as expiry. Invalid metadata and arithmetic
failure never turn into an unlimited lifetime.

Before fallback after authoritative rejection, durably commit `NeedsDeviceFlow`
so denial, cancellation, or restart cannot restore `Ready`. Before refresh, the
`Refreshing` commit serves the same retirement purpose. If retirement
persistence fails, return a storage error and release no token; revalidate
every loaded `Ready` record on restart, including known-deadline records.
Crash-safe retirement is proved for successful durable retirement commits;
failed persistence cannot prove knowledge survived a crash. A reload validation
must independently reject the old credential before it can be used.

Refresh is selected only for an expired/rejected access credential with an
available refresh credential whose known deadline has not been reached. Missing
or expired refresh capability starts device authorization. Persist `Refreshing`
before sending refresh; this state releases neither old token. A validated
successful response becomes `Ready` only after atomic persistence. Recheck both
deadline constraints immediately before publication, after all network and
storage work. A replacement already expired at that point returns a typed
unusable-credential error, never success or another recursive refresh. A
terminal `bad_refresh_token` response, a lost response, or a restart from
`Refreshing` requires device authorization. Transport and server errors must
not be described as token expiry; uncertain refresh outcomes still retire the
pair conservatively. Configuration errors end the operation with instructions
rather than requesting device codes repeatedly.

Each invocation performs at most one refresh and one fallback device flow.
Denied or expired device authorization ends the invocation. Subsequent calls
may try again explicitly. A transient validation failure returns a retryable
error without erasing the credential or starting login. An authenticated 401
means rejected credential, not proven expiry; 403, 429, 5xx, and network
failure must not become automatic reauthentication. A 403 may indicate
permissions or rate limits. Do not automatically replay a caller's failed
business operation.

### Order of checks

One invocation evaluates its evidence in a fixed order. Each step runs only if
the previous one did not end the invocation:

1. Acquire the lease without waiting; contention returns busy.
2. Load and decode the record. `Empty` and `NeedsDeviceFlow` go to device
   authorization; `Refreshing` first commits `NeedsDeviceFlow`, then goes to
   device authorization. Corrupt or unsupported records fail closed.
3. Observe wall and monotonic time once. A wall time earlier than the
   record's issuance or last observation evidence fails closed as an
   inconsistent clock, before any network request.
4. Apply the known access deadline locally. If it has been reached, the
   access token is expired: it is never sent to GitHub for validation, and the
   invocation goes to step 6.
5. Otherwise, live validation is required when the candidate came from
   storage and its generation has no in-process witness. A witness exists only
   when this process committed that generation, or validated it earlier and has
   seen no rejection of it since. Validation sends one minimal authenticated
   identity request. Success records a witness and, after a fresh deadline
   check, releases the token (`Use`); it never invents an expiry. A `401` is an
   authoritative rejection of the loaded generation and goes to step 6. Any
   other failure (`403`, `429`, `5xx`, transport, or timeout) returns a
   retryable error, changes no state, and releases nothing.
6. Recovery. If a refresh credential exists and its known deadline has not
   been reached, commit `Refreshing` and send one refresh. Otherwise commit
   `NeedsDeviceFlow` and, when the invocation permits prompting, run one device
   authorization; a non-interactive invocation returns reauthentication
   required instead.
7. Commit the replacement as `Ready` with a new generation, observe time
   again, and recheck both deadlines before publication. A replacement already
   expired at that point returns the typed unusable-credential error. A freshly
   committed replacement needs no live validation in this process.

No step loops back. In particular, a deadline reached during validation (step
5) is treated at the step 5 recheck as expiry and proceeds to step 6 once; a
replacement that fails step 7 is never refreshed again within the same
invocation. There is no early-refresh margin: a token is usable until its
conservatively computed deadline, and the refresh credential is never validated
by a separate request because GitHub offers none. Scope-derived permissions
remain unknown unless actually revalidated; freshness of permission data is
separate from token usability.

### Credential generations and rejection reports

Every committed access token receives a generation: a 128-bit identifier drawn
from the operating system's random source at commit time, persisted in the
encrypted record, and compared only for equality. It is not derived from any
secret, so it may appear in diagnostics as a correlation field. Initial login,
refresh, explicit recovery, and legacy migration each assign a new generation;
status-only commits (`Refreshing`, `NeedsDeviceFlow`) keep the existing one.

Every token released to a consumer travels with its generation. A consumer that
receives an authoritative rejection (`401`) for that token calls
`report_rejection(generation)`. Under the lease, the operation compares the
reported generation with the stored record:

- the same generation in `Ready` commits `NeedsDeviceFlow` and emits
  `token_rejected`;
- the same generation already retired is an idempotent no-op;
- a different generation is stale: the record is unchanged, and the operation
  emits `token_rejection_stale` at info level and returns `Superseded`.

`report_rejection` never refreshes, prompts, or sends a network request. If the
lease is busy, it returns busy and emits `token_rejection_unrecorded`; the next
invocation's validation (step 5) still detects a genuinely revoked token,
because a rejection also clears the reporting process's in-process witness. A
rejection observed inside the lifecycle operation itself (step 5) already holds
the lease and uses the generation it loaded, so it cannot be stale.

### Consumers and the single credential source

The store keeps its encrypted record codec private to the adapter crate. It
exposes no public function that returns an `AccessToken` or `TokenCredential`
from storage; the lifecycle operation is the only path. Two invocation modes
share one implementation: interactive, which may run the device flow through
the existing prompt callback, and non-interactive, which ends at step 6 with
`ReauthenticationRequired` instead of prompting.

The repository-listing command is non-interactive. Its user-store path replaces
the direct `load_token` call with a lifecycle-backed credential source that
returns the token with its generation. When the listing adapter fails with
`RepositoryListingError::AuthenticationRejected`, the command reports that
generation before mapping the failure as it does today. Only `401` is reported;
`403`, rate limits, and transport failures are not rejections. The listing
traversal, output, budgets, and exit codes are unchanged; new credential
outcomes (busy, reauthentication required, retryable validation failure) map
onto the existing credential failure with stable sanitized reasons. The
installation-token path is untouched.

## Verification plan and proof sketch

P-SAFETY is the formal target because the no-reuse property spans arbitrarily
many refresh, failure, and restart transitions. Start with an independent
mathematical transition relation over credential identities, persisted state,
clock observations, and outputs. The environment can reject a token at any
time. Initial state is empty or a decoded valid record; recovery maps an
interrupted refresh to `NeedsDeviceFlow`. External success supplies a
replacement identity and metadata, but does not itself imply local persistence
success.

The proposed semantic lemmas are hypotheses to refine during implementation:

1. Release safety: every `Use(id)` output refers to the current committed
   credential and satisfies the access-deadline predicate at that observation.
2. Retirement preservation: after a successful durable refresh-intent or
   rejection commit retires an identity, no transition emits it again without a
   new accepted authorization and durable commit. Crash/reload cannot reverse
   retirement.
3. Rotation publication: refresh success followed by failed persistence cannot
   produce `Use` in that invocation; committing a replacement cannot publish a
   mixture of old and new credentials.
4. Trace preservation: initialization establishes the safety predicate and
   each permitted transition preserves it; induction on trace length proves the
   property for all finite histories, without an arbitrary test bound.
5. Stale-rejection non-interference: a rejection naming an identity other than
   the current committed identity leaves the persisted state unchanged, and a
   rejection naming the current identity retires it. Together with lemma 2,
   this means a rotation is never undone by a rejection of its predecessor.

Preconditions include exclusive ownership of the store for the operation,
well-formed decoded metadata, and faithful reports of durable commit success.
They must not assume release safety or retirement preservation. Postconditions
constrain both next state and emitted action. The representation relation maps
Rust enum variants, optional deadlines, checked integer seconds, and encrypted
record status to abstract states; secrets map only to opaque identities.
Checked deadline arithmetic must refine mathematical addition or return error.

Implement `verus/github_token_lifecycle.rs` with complete proof bodies,
including initialization and preservation cases. Keep a documented executable
transition mirror and prove its refinement to the independent relation. Map
every mirrored branch to `repovec_core::github_oauth::lifecycle` and test the
actual Rust kernel against an independently written model over generated
traces. This establishes an exhaustive theorem for the model; the production
bridge is reviewed and tested, not a claim that Verus verifies HTTP or all
compiled Rust. Any desire for a stronger shared-source proof requires an
explicit plan revision.

Witnesses must include empty login, deadline equality, a usable refresh pair, a
failed commit after refresh, crash after intent, and a rejection of the
previous identity arriving after a successful rotation. A deliberate boundary
mutation (`<` to `<=` in the usability check), a transition that releases the
old token after intent, and a rejection handler that ignores the reported
identity must each be rejected by the proof or its refinement checks. No false
precondition or unreachable transition may discharge an obligation. Record the
failing negative-control output, restore the mutation, then record the passing
verifier output. Defer triggers and auxiliary solver lemmas until real
verification conditions exist.

The external assumptions are GitHub's token/rotation semantics, correct TLS and
HTTP library behaviour, truthful clock adapters, exclusive-lock semantics, and
filesystem durability after successful sync. Systemd encryption and journal
delivery are not proved. A persistence error is not an axiom that disk was
unchanged. The abstract commit operation permits old or new complete visible
records after a failed rename/sync sequence; neither permits publication by the
failing invocation. After restart, a complete new `Ready` record may be
accepted only after live validation and a new freshness check. A visible
retirement record requires reauthorization; unreadable or corrupt data fails
closed. Crash consistency tests must exercise each of these outcomes, and the
proof recovery relation must include them.

Clock rollback detectable from recorded observations must fail closed;
undetectable reboot-time skew and server revocation between check and request
remain explicit limits of any local freshness guarantee.

Conventional evidence complements the proof:

- `rstest` tables cover all decision partitions, deadline equality/zero,
  omitted fields, malformed/overflowing durations, rollback, and typed errors.
  Put policy cases in `github_oauth/lifecycle/tests.rs` and adapter-specific
  cases beside the corresponding modules. Use `googletest` assertions
  (supported alongside `rstest`)[^2] and `pretty_assertions` for structured
  equality; add caret dev-dependencies.
- `proptest` generates valid states, boundary-biased times, and sequences of
  length 0–128 against the independent model. Record coverage of every state
  and action, with no filtering that removes failure paths. This tests the
  Rust-to-model bridge; it does not replace the unbounded Verus theorem.
- HTTP contract tests in `crates/repovecd/tests/github_oauth_client.rs` verify
  method, form body, endpoint, no secret in URL, returned metadata, 401 versus
  403/429/5xx, malformed success, and `bad_refresh_token`. Retain
  `oauth2-test-server`; use a small scripted loopback fixture where its GitHub
  error/rotation support is insufficient.
- Storage tests exercise round trips, legacy migration, unknown versions,
  truncation, decrypt failure, lock contention, and failure before/after each
  rename/sync boundary. Restart from refresh intent must never send the old
  pair. Tests must use real temporary capability directories; injected command
  runners cover deterministic `systemd-creds` failures.
- Application tests check exact port-call order, single refresh/fallback bounds,
  failed validation, prompt before polling, and persistence before publication.
  An `rstest` table covers every step of “Order of checks”, including a
  known-expired token producing no validation request, a deadline reached
  during validation, and a witnessed generation skipping validation. Mutating
  the ordering must fail these tests. A separate-process test proves that a
  lease held by another process reports busy, so two processes cannot both
  write the stored credential.
- Rejection-report tests cover matching, already-retired, stale, and busy
  cases, and a sequence in which process A loads generation G, process B
  rotates to G′, and A then reports G: the store must still hold `Ready` G′.
- Bounded I/O tests use a real child process and injected short deadlines:
  a command that never exits, one that floods standard output past the cap, one
  that ignores standard input, and one whose stdin payload exceeds the pipe
  buffer. Each must return its typed error within the deadline plus the reap
  allowance and leave no child unreaped. Cancellation tests trigger the signal
  at every step boundary and assert the persisted state matches the recovery
  table below.
- Listing integration tests drive the listing composition against a scripted
  server: an expired stored credential is refreshed before listing, a `401`
  during listing retires exactly the generation used, and a store needing
  reauthentication fails without prompting or sending a listing request. The
  visibility change is guarded by the absence of any public store function
  returning a token; a `trybuild` compile-fail fixture is added only if a plain
  visibility check proves insufficient.
- `insta` snapshots cover redacted typed error output and equivalent lifecycle
  events rendered by text and JSON tracing subscribers. Explicit assertions
  independently scan both formats for sentinel secrets. Normalize only time and
  nondeterministic identifiers, not event kinds or failure categories.

No Verus obligation is assigned to diagnostics formatting, HTTP plumbing,
cryptography, or journald. Kani adds no distinct assurance for the selected
unbounded model and adapter contracts, so it is not planned.

## Interfaces and implementation design

Add `crates/repovec-core/src/github_oauth/lifecycle/` for pure lifetime and
transition types. Use a redacted `RefreshToken` and a `TokenCredential`
aggregate containing `AccessToken`, access lifetime, optional refresh
capability, and issuance evidence. Model correlated status as an enum, not
independent flags. A pure
`decide_lifecycle(state, observation) -> LifecycleAction` function must remain
independent of clocks, `serde`, tracing, and I/O.

Add `crates/repovecd/src/github_token_lifecycle/` as the application owner of
`ensure_usable_token(runtime, request, mode)`, where `mode` is either
interactive, carrying the existing prompt callback, or non-interactive, and of
`report_rejection(runtime, generation)`. A released credential is an
`IssuedUserToken` holding the `AccessToken` and its `CredentialGeneration`. Its
ports expose typed `refresh`, `validate`, credential `load`/`commit`, exclusive
lease acquisition, and wall-clock observations. Reuse `MonotonicClock`,
`Sleeper`, and the device prompt callback. Lease acquisition returns a
lease-owned commit capability, preventing unlocked writes in initial login and
every other application path. The result contains a usable credential or typed
busy, retryable, reauthentication-required, configuration, storage, cancelled,
budget-exceeded, or terminal-login error. Never expose a candidate before
persistence. Update existing device-flow storage and result contracts together
so initial login also retains metadata.

The HTTP adapter requests JSON and posts `client_id`,
`grant_type=refresh_token`, and `refresh_token` as form data to the token
endpoint. Device-flow refresh requires no client secret.[^1] Do not send a
scope override. Parse access and refresh lifetimes independently; refresh
expiry without a refresh token is invalid. An absent access expiry remains
unknown, a zero lifetime is immediately expired, and a duration that cannot be
represented is a typed protocol error. Never return a token with a non-bearer
token type or conflicting success/error fields. Reject missing `token_type` as
malformed success, and update old mock fixtures to supply the required bearer
type. This changes only the wire decoder; legacy stored bare tokens remain
readable through their separate migration path.

Capture time conservatively before the token request; derive absolute expiry
with checked addition so network latency cannot extend usable lifetime. During
a process, both known wall deadline and monotonic elapsed deadline constrain
use. On restart, load absolute deadlines and reject clocks earlier than stored
issuance/observation evidence. Unknown-expiry credentials require validation on
reload and must still respond to subsequent authoritative rejection.

Version the encrypted plaintext with an unambiguous magic prefix and schema
version, then serialize the record as JSON. Store access/refresh secrets,
deadlines, clock evidence, and `Ready`, `Refreshing`, or `NeedsDeviceFlow`
status together in the existing encrypted credential file. Do not persist
granted scopes as authority. Accept old non-empty bare bearer records only
through an explicit legacy reader; malformed prefixed records never fall back
to that reader. A successful live validation migrates the legacy record
atomically. Apply a 64 KiB plaintext record limit and bounded HTTP response
reads; legacy input must be a non-empty single-line bearer with no control
characters. Reject ambiguous input without printing it. Unsupported versions
and corrupt files fail closed with a recovery message, without overwriting
evidence.

### Lease

Acquire a stable sibling lock file, not the replaceable credential inode. Use a
capability-rooted file and an OS advisory exclusive lock taken with a
non-blocking attempt; select the smallest supported Rust locking API during
EP-M2. The lock file is created once and never deleted, so no inode swap can
split holders. Initial login, explicit re-login, migration, refresh, recovery,
and rejection reports all use this same lease; there is no public unlocked
write path. Refactor device-flow orchestration to accept the held lease
internally, avoiding recursive acquisition. Busy is immediate and asks the
caller to retry after the active operation finishes; no hidden waiting queue,
lease expiry, or lease stealing is added. The kernel releases an advisory lock
when its holder exits or crashes, so holder termination cannot leave a stale
lease. Locks are cooperative: document that all appliance writers use this
port. No unsafe filesystem escape or global mutex workaround is permitted.

The lease is held from acquisition to the operation's return, on one thread,
because every adapter in the operation is blocking. Its maximum hold time is
the operation budget below. A future asynchronous caller must run the operation
on a blocking worker; dropping that caller does not abort the worker, which
keeps the lease until it finishes or its budget expires. That is deliberate: no
write may be in flight after the lease is released.

### Operation budget and bounded I/O

Each invocation receives a deadline from an injected monotonic clock. The
non-interactive budget is 120 seconds, covering lease acquisition, load,
validation, intent commit, refresh, and replacement commit. An interactive
invocation that reaches device authorization extends the deadline once by the
smaller of the advertised device-code lifetime and 15 minutes. Every step's own
limit is the smaller of its fixed limit and the remaining budget; a step that
cannot start within the remaining budget returns budget-exceeded without
starting. The longest possible lease hold is therefore 17 minutes (120 seconds
plus at most 15 minutes of device authorization), plus at most one 2-second
reap allowance for a subprocess killed at the deadline. A storage worker that
times out before its credential mutation closure starts closes its duplicated
lease descriptor and aborts; during the uninterruptible atomic-write closure
(including `rename(2)` and directory sync) or a backup rename closure the
duplicate is retained to preserve exclusion and released immediately after the
closure returns.

HTTP requests reuse the adapters' existing 10-second connect and 30-second
request timeouts, with redirects disabled. The request timeout includes the
body read. Response bodies are read through a cap: 16 KiB for token and refresh
responses and 64 KiB for the identity validation response; exceeding a cap is a
typed protocol error. No HTTP request is retried automatically.

The credential command contract replaces `SystemCommandRunner`'s current
behaviour. A single 30-second deadline, capped by the remaining budget, covers
spawn, writing standard input, draining output, and exit. Standard input is
written on a separate thread while standard output and standard error are
drained concurrently, so neither side can deadlock on a full pipe. Standard
output is capped at the 64 KiB plaintext record limit plus the encryption
overhead allowance chosen in EP-M2 and one sentinel byte; standard error is
capped at 4 KiB and passed through the existing redaction. Exceeding a cap or
the deadline kills the child through its own `Child` handle (never by PID
lookup or process-name matching), then waits up to 2 seconds to reap it. A
child that cannot be reaped in that time, such as one in uninterruptible sleep,
is handed to a detached reaper thread and reported as `reaped: false`.
`systemd-creds` is invoked only in standard-input and standard-output mode, so
a lingering child cannot write a credential file; the adapter alone performs
the atomic write. Timeouts and caps are storage or configuration errors, never
authentication outcomes. Missing `systemd-creds` host key material is unchanged
by this contract.

### Cancellation

Cancellation is cooperative. The caller supplies a cancellation signal that the
operation checks at step boundaries: before each network request, before each
commit, and between device-flow poll intervals, where the existing `Sleeper`
wait is interruptible. A blocking request or subprocess already in progress is
not interrupted; it ends at its own deadline. Abrupt termination is process
exit, after which the kernel releases the lease. Either way, the persisted
state is one the next invocation can recover from:

| Interrupted at                   | Visible persisted state          | Next invocation                  |
| -------------------------------- | -------------------------------- | -------------------------------- |
| Before the intent commit         | Unchanged                        | Starts again at step 1           |
| During the intent commit         | Old `Ready` or `Refreshing`      | Revalidates, or device flow      |
| After intent, during refresh     | `Refreshing`                     | Device flow; old pair never used |
| During the replacement commit    | `Refreshing` or new `Ready`      | Device flow, or validate new     |
| During device-flow polling       | `NeedsDeviceFlow` or `Empty`     | Fresh device flow                |
| During a rejection report commit | Old `Ready` or `NeedsDeviceFlow` | Revalidates, or device flow      |

A cancelled invocation returns the cancelled error and releases nothing.

Lifecycle events use existing `tracing` output captured by systemd. Emit
`token_loaded`, `token_expired`, `token_rejected`, `refresh_started`,
`refresh_succeeded`, `refresh_failed`, `reauthentication_required`,
`token_stored`, `token_rejection_stale`, and `token_rejection_unrecorded` with
stable `event`, `reason`, and `outcome` fields from a bounded vocabulary, plus a
`credential_generation` correlation field. Use info for normal transitions and
warn for rejected credentials, failed refresh, and failed persistence. Emit
intent only after its durable commit; emit success only after replacement
commit and final usability check. Journal unavailability does not roll back a
committed credential or change the authentication result. Success means the
replacement was committed. Do not emit one event per polling iteration as a
lifecycle transition, and do not embed upstream error bodies in messages.

## Milestones and plateaus

### EP-M1 — Specify and verify the pure policy

After approval, first add the smallest failing expiry-equality and retirement
regressions; run them before production edits. Implement the pure model, then
unit/property tests and substantive Verus proof. Add pinned
`tools/verus/VERSION`, `tools/verus/SHA256SUMS`, and
`tools/rust-prover-tools/REF`, following the `verus` skill's project on-ramp
and the upstream runner.[^3] Add `make install-verus` and `make verus`
delegating to pinned `prover-tools`; no shell downloader and no successful skip
stub counts as acceptance.

Record the architectural decisions in proposed
`docs/adrs/adr-0010-github-token-lifecycle.md`, titled “Architectural decision
record (ADR) 0010”, following the ADR format in
`docs/documentation-style-guide.md`, and link it from the technical design and
`docs/contents.md`. Explain proof scope, the production representation
relation, generations, and the single credential source there. Immediately
before creating it, list `docs/adrs/` on `main` and the files of open pull
requests; if `0005` has been taken, use the next free number and update every
reference in this plan. This plateau adds tested policy without changing
current runtime behaviour. R-EXP and P-SAFETY are advanced; adapter and
end-to-end obligations remain. Accept only after negative controls, complete
proofs, and ordinary code gates pass. Recovery is a focused revert of this
unconsumed policy commit.

### EP-M2 — Preserve metadata and make rotation recoverable

Write failing wire, credential round-trip, legacy, lock-contention, and
bounded-runner tests. Extend `github_oauth_client` and `github_token_store`,
splitting codecs and lease handling into cohesive files. Rework
`SystemCommandRunner` to the credential command contract before any lease code
depends on it. Make the token-returning store load private to the adapter crate
in the same change that introduces the versioned record, and route the listing
composition's loaders through a temporary adapter-level reader that enforces
`Ready` status and the known deadline, so no commit leaves the listing path
able to release a retired token. EP-M3 replaces that reader with the lifecycle
operation. Promote `serde_json` to a runtime dependency only in the adapter
crate if required. Update every initial-login caller, fixture, and `.rsdoc`
example atomically. Retain existing data-file compatibility only for
credentials written by 2.1.1; do not preserve obsolete internal APIs.

The plateau allows device login to persist complete metadata and exposes tested
refresh/validation adapters. R-RECOVER and A-BOUNDARY advance; automatic
orchestration remains EP-M3. Accept round-trip/migration/failure evidence and
all gates. Recover by reverting code before deployment; after format migration,
re-login on downgrade rather than presenting JSON as a legacy bearer.

### EP-M3 — Orchestrate one lifecycle operation and emit events

Write failing application tests for expired-with-refresh and expired-without-
refresh cases, then implement `ensure_usable_token`. Use the exclusive lease,
refresh-intent commit, one refresh, and at most one device-flow fallback.
Refactor `complete_device_flow` as necessary to share policy through
application functions, not adapter-to-adapter calls. Implement the operation
budget, cancellation checks, generations, and `report_rejection`. Replace the
listing command's `UserTokenLoader` with the lifecycle-backed credential source
in the library, the example, and the test composition, and report
`AuthenticationRejected` with the generation used. Add redacted events and the
text/JSON snapshot suite. Retain the existing flow's poll intervals and
denial/expiry semantics. No recursive retry loop is allowed.

This plateau delivers the callable control-plane operation. Accept port-order,
crash/reload, competing-process, snapshot, and property tests plus ordinary and
Verus gates. R-EXP/R-RECOVER/P-SAFETY are connected to executable behaviour;
actual journal transport and operator evidence remain EP-M4. Recovery is a
focused revert; credentials in `Refreshing` still require login, never replay.

### EP-M4 — Demonstrate workflows and complete documentation

Add `crates/repovecd/tests/github_token_lifecycle_bdd.rs` and
`crates/repovecd/tests/features/github_token_lifecycle.feature` using
`rstest-bdd`. Add a sibling `token-lifecycle-test` example and process-level
runner that uses the real application, HTTP adapter, and encrypted store with a
local scripted server. Keep the fixture deterministic and independent of live
GitHub accounts. Include real `systemd-creds` coverage on a supported Linux
host; a fake encryptor alone is insufficient end-to-end persistence evidence.

Update `docs/users-guide.md` with expiry, refresh, prompt, failure, migration,
and journal-reading behaviour, and with the listing command's new credential
outcomes: it may refresh silently, never prompts, and reports when
reauthentication is required. Update `docs/developers-guide.md` with port
ownership, clock assumptions, lock discipline, proof commands, fixtures, and
the single-credential-source rule for current and future consumers (listing,
discovery, TUI), generations, rejection reporting, and the operation budget.
The technical design serves as the component architecture document: record the
lifecycle interfaces and reference the ADR. Update `docs/contents.md` for all
new documents.

Run actual journal smoke evidence in an isolated transient unit, never by
altering the host appliance services. A new example mode exercises refresh or
fallback and sends tracing to the journal; `journalctl` must contain the
expected redacted events. Exercise both committed refresh success and
fallback/storage failure; assert event order and scan actual journal text for
all four sentinel secret kinds. Record the exact unit name, commands, and
observed events. For example, after building the new example, run these on a
host with a user systemd manager:

```sh
systemd-run --user --wait --collect --unit=repovec-token-lifecycle-proof \
  --property=StandardOutput=journal --property=StandardError=journal \
  "$PWD/target/debug/examples/token-lifecycle-test" --scenario journal
journalctl --user -u repovec-token-lifecycle-proof --no-pager -o cat
```

Use the resolved Cargo target directory if it differs from `target/`. The
`journal` scenario uses only local fixtures and emits both required outcomes.
If a working systemd journal is unavailable, report an unfulfilled acceptance
item rather than treating captured stdout as journal proof.

Accept all workflow evidence, gates, and documented limitations; then mark
roadmap 2.1.2 checked and explicitly `done`. Reconcile all trace links and ADR
claims before setting this plan COMPLETE. Recovery before acceptance is a
focused revert of documentation/example changes; do not mark completion early.

At every plateau, record requirement evidence, continued boundary conformance,
upstream assumptions, approved dependencies and persisted formats, and
remaining gaps. An unapproved departure sets status BLOCKED pending explicit
approval. Commit each coherent passing change; keep behaviour-preserving
refactors in separate gated commits after functional commits.

## Behavioural specification

The new feature file must include these scenarios and expand the same matrix
for malformed metadata, access denial, transient validation failure, concurrent
requests, and secret redaction:

```gherkin
Feature: Recover GitHub authentication when credentials expire
  Scenario: Rotate an expired access token
    Given a stored expired access token and a usable refresh credential
    When the lifecycle operation receives a successful refresh response
    Then the replacement pair is committed before it is returned
    And no device authorization is requested

  Scenario: Reauthorize without refresh capability
    Given a stored expired access token without a refresh credential
    When the lifecycle operation runs
    Then one device authorization prompt is presented before polling
    And approval commits the new credential before success

  Scenario: Recover from an interrupted refresh
    Given the durable credential state records an unfinished refresh
    When the application restarts and the lifecycle operation runs
    Then the old pair is neither returned nor submitted for refresh
    And one new device authorization flow is started

  Scenario: Reject publication after a storage failure
    Given GitHub has returned a replacement token pair
    When committing the replacement fails
    Then the operation returns a storage error without a token
    And no refresh success event is emitted

  Scenario: Ignore a rejection of a superseded credential
    Given one consumer holds generation G of the stored credential
    And another operation has since committed generation G-prime
    When the first consumer reports that generation G was rejected
    Then the stored credential remains ready at generation G-prime
    And a stale rejection event is emitted

  Scenario: Never send a known-expired token for validation
    Given a stored access token whose known deadline has been reached
    When the lifecycle operation runs
    Then no validation request is sent
    And recovery starts with refresh or device authorization

  Scenario: List repositories without prompting
    Given a stored credential that requires reauthentication
    When the repository-listing command runs in user-store mode
    Then it fails with a reauthentication-required credential error
    And no device authorization or listing request is sent

  Scenario: Bound a stalled credential command
    Given the credential command does not exit
    When the lifecycle operation loads the stored credential
    Then the command is killed and reaped within its deadline
    And the operation returns a storage error and releases the lease
```

## Concrete steps and validation

Run commands at the repository root on the approved task branch. Establish
baseline gates before edits. Within each milestone, run the new focused test
before implementation and record its expected assertion failure, then the same
command after implementation and after refactoring. A compile error alone is
not the desired behavioural red evidence once the test seam exists.

Planned focused commands (new targets do not exist during planning):

```sh
cargo test -p repovec-core github_oauth::lifecycle
cargo test -p repovecd --test github_oauth_client
cargo test -p repovecd github_token_lifecycle
cargo test -p repovecd --test github_token_lifecycle_bdd
cargo test -p repovecd repository_listing_command
cargo test -p repovecd github_token_store
cargo run -p repovecd --example token-lifecycle-test
make install-verus
make verus
```

`make verus` must invoke the equivalent pinned command:

```sh
prover-tools verus run --repo-root . --proof-file verus/github_token_lifecycle.rs
```

A successful proof has zero verification errors and non-zero verified
obligations. Record the exact release and summary, not invented counts. Every
proof-changing milestone, including EP-M1, requires this check in addition to
ordinary gates. Missing tooling, timeouts, and FORMAL-SKIP are not success.
Keep proof execution separate from ordinary Cargo targets initially; document
an on-demand continuous integration job with the same pins.

Delegate full commit gates to `scrutineer`, once per candidate, sequentially.
Run `make install-build-tools` once beforehand, so the pinned `mold` linker and
toolchain that the Rust gates require are present. Use `set -o pipefail` and
`tee` for each command; for example:

```sh
set -o pipefail
make fmt 2>&1 | tee /tmp/fmt-repovec-2-1-2.out
make check-fmt 2>&1 | tee /tmp/check-fmt-repovec-2-1-2.out
make typecheck 2>&1 | tee /tmp/typecheck-repovec-2-1-2.out
make lint 2>&1 | tee /tmp/lint-repovec-2-1-2.out
make test 2>&1 | tee /tmp/test-repovec-2-1-2.out
make markdownlint 2>&1 | tee /tmp/markdownlint-repovec-2-1-2.out
make nixie 2>&1 | tee /tmp/nixie-repovec-2-1-2.out
make verus 2>&1 | tee /tmp/verus-repovec-2-1-2.out
```

Stop after any failed command and inspect its log; the block is a sequence of
individual gates, not permission to continue after failure. `make lint`
includes Python docstring coverage, rustdoc, Clippy, and Whitaker; `make test`
includes the gate-runner script tests, Rust targets, and doctests;
`make markdownlint` runs `make spelling` first, and a regenerated `typos.toml`
is committed. Every Rust gate builds with the LLVM backend. Preserve compiler
admission wrappers and the shared Cargo cache. Do not use `/tmp` for build
output. The documentation-only planning commit requires format,
Markdown/spelling, and diagram validation; it does not execute these future
feature/proof milestones.

## Idempotence and recovery

Tests use isolated credential directories and local servers. No test rotates a
real operator token. Retrying a failed read or validation is safe; retrying an
uncertain refresh with the old pair is not. Persisted `Refreshing` state makes
that distinction survive crashes. Storage failure before intent means no
refresh request; failure after intent means no usable result until successful
new authorization and commit. A failed device login leaves the operation
terminal and requires explicit retry, avoiding prompt storms.

Do not overwrite unknown/corrupt credentials during normal load. Provide an
explicit application recovery operation
`recover_credential(runtime, request, present_prompt)` using the same lease. It
renames the encrypted credential to an exclusively created sibling backup,
syncs the directory, then starts one device flow; failure to preserve the file
prevents login. Never overwrite an existing backup. Test this through
`token-lifecycle-test --scenario corrupt-recovery`. The users guide must state
that production invocation awaits the future TUI/control endpoint; the example
is a local workflow demonstrator, not a supported production administration
command. This task must not claim production UI recovery is available. Missing
`systemd-creds` host key material remains a storage/configuration error:
restore the correct key or explicitly recover through the application
operation; do not mislabel it as revoked authentication or overwrite the
encrypted evidence. A rollback cannot restore GitHub's invalidated token pair.
Finish each commit with an inspected diff and passing applicable gates.

## Artefacts and notes

Wyvern reconnaissance used context pack `pk_m4xjknkh`; this plan includes the
necessary findings so the expiring pack is not a dependency for execution. The
community-of-experts team reviewed six perspectives: Pandalump and Wafflecat
(architecture and alternatives), Telefono and Dinolump (contracts and
maintainability), and Buzzy Bee and Doggylump (observability and recovery).
Their findings added durable rejection, validation on every reload, expiry
checks at publication, uncertain-write recovery, lease-owned writes, bounded
I/O, and journal failure-path evidence. The trade-off is deliberate: a single
lease may remain busy during device authorization, avoiding stale writers.
Separate persisted refresh and rejection states are retained because their
reasons and normal-process transitions differ, although both recover through
login. A follow-up contracts review found the substantive findings resolved.
Documentation-gate evidence is recorded in the draft pull request.

[^1]: GitHub,
      [Authorizing OAuth apps](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps),
    device-flow and refresh sections, retrieved through Firecrawl on
    2026-10-20. The device authorization lifetime is distinct from token
    lifetime; refresh rotation invalidates the old pair. Validate actual
    protocol fixtures against this source during implementation.

[^2]: [Googletest test attribute](https://docs.rs/googletest/latest/googletest/attr.test.html),
    compatibility example retrieved through Firecrawl on 2026-10-20.

[^3]: [rust-prover-tools](https://github.com/leynos/rust-prover-tools),
    install/run interface checked through Firecrawl on 2026-10-20. Pin the
    actual runner commit, Verus release, and archive checksum in EP-M1.

Revision note (2026-10-20): Initial plan records contracts and proof
obligations before implementation, with separate adapter and end-to-end
evidence.

Revision note (2026-10-20): Expert review tightened crash-safe retirement,
publication freshness, uncertain persistence, locking, and operator evidence.
Implementation remains approval-gated; no proof or feature work has begun.

Revision note (2026-11-18): Rebased onto `main` at `df8c445`. The baseline,
orientation, and gate list now match the development build standard, the
environment access policy, and the `make typecheck` and spelling gates.
Cranelift compatibility is recorded as out of scope. The design, contracts, and
proof obligations are unchanged, and implementation remains approval-gated.

Revision note (2026-12-08): Rebased onto `main` at `c7e90cb`, after roadmap
item 2.2.1 added the first stored-token consumer. Review found five gaps, now
closed in the plan: the listing command loaded tokens directly from the store
(single credential source and non-interactive mode added); a rejection did not
name the credential it rejected (generations and stale-rejection handling
added, with a new proof lemma); the order of deadline checks, validation, and
refresh was ambiguous (fixed order of checks added); timeouts, cancellation,
and lease duration were imprecise (operation budget, bounded subprocess
contract, cancellation table, and lease scope added); and the proposed ADR
number was taken (`adr-0005` allocated, with a recheck). The baseline,
toolchain pin, and HTTP timeout values were corrected. Implementation remains
approval-gated.
