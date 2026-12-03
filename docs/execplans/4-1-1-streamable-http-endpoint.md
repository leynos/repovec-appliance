# Implement the Streamable HTTP endpoint

This ExecPlan is a living document. Its `Constraints`,
`Tolerances (exception triggers)`, `Risks`, `Progress`,
`Surprises & discoveries`, `Decision log`, `Outcomes & retrospective`,
`Conformance basis`, and `Verification plan` must be updated as the work
proceeds.

Status: APPROVED — design decisions accepted on 2026-11-26; implementation
completed on 2026-11-29.

## Purpose / big picture

This change gives `repovec-mcpd` a single `/mcp` Streamable HTTP endpoint for
the Model Context Protocol (MCP). The endpoint accepts POST. It answers each
JSON Remote Procedure Call (JSON-RPC) request with one JSON object or with a
Server-Sent Events (SSE) stream scoped to that request. A caller can observe
both response modes, version negotiation, and the refusal of removed mechanisms
through a real loopback HTTP client.

The foundation is MCP revision 2026-07-28, which is stateless: there is no
protocol session, no standalone GET stream, and no stream replay. Clients that
speak an earlier Streamable HTTP revision are answered through `initialize` on
the same endpoint and served without sessions. The protocol is implemented by
RMCP, the official Rust Software Development Kit (SDK).

The endpoint remains closed to real MCP work in the shipped composition until
authentication, Origin policy, and a real backend are wired by their owning
roadmap items. The user accepted, on 2026-11-26, the decisions in
[`docs/adrs/adr-0003-mcp-transport-baseline.md`](../adrs/adr-0003-mcp-transport-baseline.md)
and the direction in
[`docs/adrs/adr-0004-grepai-backend-bridge.md`](../adrs/adr-0004-grepai-backend-bridge.md).
This milestone provides transport foundations; it does not complete public,
authenticated corpus access.

An earlier draft of this plan pinned MCP 2025-11-25 and designed owned GET
streams, a documented replay gap, and work that outlived a disconnect. The
review of 2026-11-26 found that no RepoVec capability needs those mechanisms.
"Surprises & discoveries" and the "Decision log" record the evidence.

## Constraints

- Implement only roadmap item 4.1.1: one `/mcp` endpoint accepting POST;
  `application/json` and `text/event-stream` response modes; `server/discover`;
  and stateless compatibility with earlier Streamable HTTP revisions. Keep
  request admission limits, ownership tests, and cancellation propagation in
  4.1.2, Origin policy in 4.1.3, the grepai bridge in 4.2, and tokens in 4.3.
- Use MCP 2026-07-28 wire semantics as the foundation. Serve the earlier
  Streamable HTTP revisions that the verified RMCP release supports, from
  2025-03-26 to 2025-11-25, through `initialize` and without sessions. Do not
  offer the HTTP+SSE transport of 2024-11-05.
- Issue no `Mcp-Session-Id`, open no standalone stream, and offer no replay.
  GET and DELETE on `/mcp` return 405. Ignore a received `Mcp-Session-Id` or
  `Last-Event-ID` header.
- Advertise tools only. Do not advertise resources, prompts, list-change
  notifications, or the tasks extension.
- Use RMCP for the protocol and its Streamable HTTP service. Do not write a
  bespoke JSON-RPC, SSE, or version-negotiation implementation. If RMCP fails a
  behaviour this plan requires, stop; do not patch around it.
- Keep HTTP, Tower, and Axum types in the inbound adapter. Application ports
  may use RMCP's protocol model types, which ADR 0003 treats as the shared MCP
  vocabulary, but no transport type.
- Keep production composition fail-closed. Without accepted authentication,
  Origin policy, and backend dependencies, the daemon must not accept MCP work
  or report a successful JSON-RPC response. A loopback listener may report
  unavailable service (503); test composition may inject fake dependencies. The
  shipping binary has no switch that opens the endpoint.
- Preserve the current startup contract: run synchronous startup checks before
  constructing the async serving runtime. Do not nest runtimes or weaken
  existing startup tests.
- Each response reaches only the caller whose request produced it. Do not
  introduce shared anonymous channels between requests.
- Assert wire behaviour with an HTTP client that is not RMCP's, so that an
  RMCP client and server cannot agree on a shared defect.
- Do not add user-facing CLI/configuration or dependency APIs without updating
  the relevant design documents and recording the decision. Use caret
  dependency requirements. Do not edit generated `typos.toml` by hand.
- Build and test on the LLVM backend that the repository gates use. Cranelift
  is out of scope: it remains an unsupported compile-time option, and this work
  must not spend effort on Cranelift compatibility beyond normal Rust code
  hygiene. Do not choose, reject, or reshape a dependency, feature, or test
  because of its behaviour under Cranelift, and do not add a codegen backend to
  `.cargo/config.toml`.
- Follow the repository rules in `AGENTS.md`. Read no process environment
  outside a composition root, and never mutate the parent environment or
  working directory in a test; inject values through a seam as "Environment
  access policy" in `docs/developers-guide.md` requires. Keep each code file
  within 400 lines. `make lint` runs the Whitaker Dylint suite and the rustdoc
  lint table, so new modules and private items need documentation. Whitaker's
  `macro_aware_cognitive_complexity` holds every function to a complexity of 9
  (`dylint.toml`). Every `assert!`, `assert_eq!`, and `assert_ne!` needs a
  diagnostic message, and a lint may be relaxed only with an item-scoped
  `#[expect(lint, reason = "...")]`.
- Instrument request handling with `tracing` spans and structured fields, as
  the "Observability" section of `AGENTS.md` requires. Do not hold a span guard
  across an `.await`, do not install a global recorder or subscriber outside
  the binary's composition root, and keep request bodies, credentials, and
  unbounded values out of events and metric labels.
- Before adding a port, helper, or test fixture, sweep the workspace for
  equivalent behaviour, as the "Abstraction / port / helper policy" in
  `AGENTS.md` requires, and record the scope and reuse policy of anything new in
  `docs/repovec-mcpd-architecture.md`.
- Keep each test well inside the nextest budget in `.config/nextest.toml`: the
  default profile terminates a test after one 180-second period. A test that
  starts a nested Cargo or `rustc` build needs an exact-name override, the
  `nested-cargo-builds` test group, and a warm-up setup script in that file.
- ADRs live in `docs/adrs/` with four-digit numbers, as the documentation
  style guide requires.
- Do not introduce `assume`, `admit`, trusted proof bodies, or equivalent
  shortcuts. Do not mark roadmap item 4.1.1 done until implementation and its
  required documentation have been completed and validated.

## Tolerances (exception triggers)

- If implementation needs to change the protocol foundation, the legacy
  compatibility range, the single endpoint contract, production fail-closed
  behaviour, or the 4.1.2/4.1.3/4.2/4.3 ownership boundary, stop and update
  this plan and ADR 0003 for explicit approval.
- If RMCP fails any check in EP-M1, stop and report the failing check with its
  evidence. Do not start a bespoke adapter without renewed approval.
- The expected new dependencies are `rmcp` with its server and Streamable HTTP
  server features, `axum`, further `tokio` features, and one non-RMCP HTTP
  client for tests. If another dependency is needed, record its exact role,
  version, and alternatives in ADR 0003 and stop for approval before adding it.
- The anticipated change scope is `crates/repovec-mcpd`, workspace
  `Cargo.toml`/`Cargo.lock`, `docs/roadmap.md`, this plan,
  `docs/repovec-mcpd-architecture.md`, the technical design, ADR 0003, the
  developer guide, `docs/contents.md`, and the users guide. A loopback test
  client shared with other crates may also touch `crates/repovec-test-helpers`.
  Other paths or a materially larger diff require explicit review before
  proceeding.
- Any unresolved ambiguity in a status code, the legacy compatibility
  behaviour, or shipped startup behaviour is a stop condition before
  implementation of that contract.

## Risks

- **SDK conformance — high severity, medium likelihood.** This plan relies on
  RMCP behaviour taken from its documentation. EP-M1 observes each relied-upon
  behaviour over a real socket before any dependency is committed, and the
  contract tests keep observing it afterwards.
- **Premature exposure — high severity, medium likelihood.** A listener can
  accidentally become an unauthenticated query endpoint. Keep the shipped
  composition unavailable until all policies and the backend are explicitly
  injected; prove this over a loopback socket. RMCP's Origin validation is
  disabled by default, so the closed admission layer, not an RMCP default, is
  the guarantee.
- **Legacy client expectations — medium severity, medium likelihood.** A
  legacy client may attempt a GET stream or expect a session. It receives 405
  and no session header. RepoVec emits nothing such a stream would carry, but a
  strict client could treat the refusal as fatal. Test with RMCP's client in
  its legacy lifecycle, and record any real client found to fail.
- **Specification movement — medium severity, high likelihood.** The next MCP
  revision is targeted for 2027-03-30. Advertise the smallest capability set
  and pin behaviour with contract tests, so that an RMCP upgrade which changes
  the wire fails a test.
- **Dependency weight — low severity, medium likelihood.** RMCP brings
  authentication, client, and macro features this work does not need. Enable
  only the server and Streamable HTTP server features, and record the resulting
  additions to `Cargo.lock`.
- **Cross-request leakage — high severity, low likelihood.** Concurrent
  JSON-RPC requests can carry equal IDs. Each POST has its own response in the
  stateless model; one loopback test with equal IDs guards the property here,
  and 4.1.2 owns the fuller isolation evidence.

## Progress

- [x] (2026-10-20) Read repository instructions, ExecPlan template, roadmap,
  technical design, and finalized reconnaissance packs.
- [x] (2026-10-20) Draft the first plan, pinned to MCP 2025-11-25, and take it
  through six expert reviews.
- [x] (2026-10-20) Validate formatting, Markdown, spelling, and Mermaid gates.
- [x] (2026-11-18) Rebase onto `main` at `df8c445` with no conflicts. Record
  the Cranelift exclusion, the newer repository rules, and `make typecheck` as
  a milestone gate.
- [x] (2026-11-24) Rebase onto `main` at `e8ed310` with no conflicts. Renumber
  the ADR to 0003 and move it to `docs/adrs/`. Recheck every observation,
  reference, and blocker against that tree.
- [x] (2026-11-26) Reopen the architectural decision. Collect evidence on the
  2026-07-28 revision, client support, RMCP, and grepai through Firecrawl.
  Rewrite ADR 0003, add ADR 0004, and revise the technical design, the roadmap,
  and this plan around a stateless foundation.
- [x] (2026-11-26) Receive the user's acceptance of the recommendations: the
  stateless foundation, RMCP, legacy cancellation on disconnect, the
  fail-closed delivery boundary, tools-only capabilities, the move of request
  limits to 4.1.2, tokens on every request, and the tool allowlist. ADR 0003
  and ADR 0004 are now Accepted.
- [x] (2026-11-28) EP-M1 complete. A disposable prototype verified `rmcp`
  3.12.0 (resolved from the caret requirement `3.11.0`) over loopback with
  `curl`: both response modes, `server/discover`, three legacy versions without
  sessions, 405 for GET and DELETE, ignored session and replay headers, the
  body bound, pre-body admission, caller propagation, and cancellation on
  disconnect for both eras. The handwritten handler passed Clippy and Whitaker.
  Evidence is recorded in ADR 0003, and the prototype was deleted before this
  milestone.
- [x] (2026-11-29) EP-M2 complete. Added `src/lib.rs`, the `Admission`,
  `ToolBackend`, `Caller`, `CallContext`, and `RequestHead` application ports,
  the tools-only RMCP `ServerHandler`, shared test fakes behind `test-support`,
  and `docs/repovec-mcpd-architecture.md` recording port ownership and reuse.
  Evidence: 14 unit tests and 14 doctests pass; the full gates pass with
  `make test` reporting 888 nextest cases and 160 doctests.
- [x] (2026-11-29) EP-M3 complete. Added the Axum `/mcp` route, pre-body
  admission middleware, RMCP Streamable HTTP service with legacy sessions
  disabled, 1 MiB body bound, graceful shutdown, and the closed production
  composition. Loopback contract tests cover both response modes, discover,
  three legacy versions, 405, ignored session headers, negotiation failures,
  the body bound, unknown paths, concurrent equal ids, shutdown, and the
  production 503 gate; six `rstest-bdd` scenarios and three wire snapshots pin
  the observable contract. The daemon now runs startup checks and then serves
  the closed endpoint.
- [x] (2026-11-29) EP-M4 complete. The plan, technical design, ADR 0003, daemon
  architecture, users guide, developers guide, and migration notes describe the
  delivered endpoint and its closed composition. All seven gates pass on the
  final candidate: 943 nextest cases (4 skipped), 165 doctests, and the
  Markdown, Mermaid, and spelling gates. Roadmap item 4.1.1 is marked done;
  items 4.1.2, 4.1.3, 4.2, and 4.3 remain open.

## Surprises & discoveries

- **Observation:** The 2026-07-28 revision replaces the mechanisms the first
  draft preserved. **Evidence:** The
  [changelog](https://modelcontextprotocol.io/specification/2026-07-28/changelog)
  removes `Mcp-Session-Id`, the `initialize` handshake, the GET endpoint, and
  `Last-Event-ID` replay; it adds per-request metadata, `server/discover`,
  `subscriptions/listen`, and Multi Round-Trip Requests. **Impact:** The first
  draft's reason for pinning 2025-11-25 was the roadmap's wording, not a
  product need. The roadmap has been revised.
- **Observation:** RepoVec needs none of the removed mechanisms. **Evidence:**
  Its tools are read-only queries. It sends no unsolicited notifications and no
  server-to-client requests, and the only use of a session was to key a grepai
  subprocess, which ADR 0004 replaces. **Impact:** Owned GET streams, the
  replay gap, and work that outlives a disconnect leave this plan.
- **Observation:** A dual-era server is specified and necessary.
  **Evidence:** The
  [versioning specification](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning)
  permits a server to implement both, and that legacy clients "have no
  fall-forward mechanism". A comment of 2026-10-04 on
  [openai/codex#37417](https://github.com/openai/codex/issues/37417) reports
  Codex 0.155 to 0.160 negotiating 2025-06-18. **Impact:** Serving only
  2026-07-28 would refuse clients in current use, so legacy negotiation is in
  scope. The compatibility range starts below 2025-11-25.
- **Observation:** Some claims in the review brief could not be confirmed.
  **Evidence:** No Codex issue opened on 2026-11-20 about modern tool-list
  subscriptions was found; #37417 was opened on 2026-08-07. Anthropic's
  [announcement](https://claude.com/blog/bringing-mcp-2026-07-28-to-claude) of
  2026-07-28 says support is "rolling out", and no later statement of Claude
  Code's status was found. **Impact:** The decision does not depend on either
  claim. Both eras are served, so it holds whichever clients have moved.
- **Observation:** RMCP documents the behaviour this plan needs.
  **Evidence:**
  [RMCP 3.11.0](https://github.com/modelcontextprotocol/rust-sdk/releases/tag/rmcp-v3.11.0)
  was released on 2026-11-17. Its README says it "serves the `2026-07-28`
  draft statelessly automatically: no `Mcp-Session-Id`, no standalone
  GET/DELETE stream, and no `Last-Event-ID` resumption", and that disabling
  `legacy_session_mode` serves legacy versions statelessly as well. Its
  `StreamableHttpService` "is a Tower service" that mounts on an Axum router.
  `StreamableHttpServerConfig` documents `max_request_body_bytes` with a 413
  response, `allowed_hosts` defaulting to loopback, `allowed_origins`
  defaulting to no validation, and `json_response`, which falls back to SSE
  when a handler emits a notification first. **Impact:** The bespoke adapter
  comparison in the first draft is replaced by verification of RMCP.
- **Observation:** grepai's `root` argument makes transparent proxying unsafe.
  **Evidence:** The grepai 0.37.0 changelog says project-scoped tools accept
  "an optional `root` parameter with an absolute project path", which "takes
  precedence over a server started with `--workspace`". **Impact:** Outside
  this item, but it shapes the port: the backend receives an authenticated
  caller with every call, so 4.2.2 can authorize arguments. See ADR 0004.
- **Observation:** The daemon currently validates startup and exits; it has no
  listener or protocol handler. **Evidence:** `crates/repovec-mcpd/src/main.rs`
  calls `repovec_core::appliance::daemon_startup::run_daemon_startup()` and
  then returns. Rechecked at `e8ed310`: the crate has no `src/lib.rs` and no
  `tests/` directory. **Impact:** The first runtime change must preserve the
  synchronous startup check, then create one persistent async serving runtime;
  it must not nest runtimes.
- **Observation:** `main` published a different ADR under the number this
  plan's ADR used. **Evidence:**
  `docs/adrs/adr-0002-shared-github-rest-traversal.md` landed with roadmap item
  2.2.1. **Impact:** This branch's ADR was renumbered to 0003 and moved to
  `docs/adrs/`. Open pull request #100 proposes unrelated ADRs numbered 003 to
  005 under the older naming; whichever branch merges second must renumber.
- **Observation:** The workspace lockfile already resolves much of the HTTP
  stack. **Evidence:** At `e8ed310`, `Cargo.lock` holds `axum` 0.8.9, `hyper`
  1.10.1, and `tokio-stream` 0.1.18, through `tonic` (from `qdrant-client`) and
  the `oauth2-test-server` development dependency. `repovec-mcpd` itself
  declares only `repovec-core` and `tracing-subscriber`, plus
  `repovec-test-helpers` for tests. **Impact:** EP-M1 records whether RMCP's
  HTTP stack unifies with these versions or compiles a second copy.
- **Observation:** The workspace already carries the async runtime and every
  authorized test tool. **Evidence:** The root `Cargo.toml` declares `tokio`
  1.48.0 with `macros`, `rt-multi-thread`, and `time`; `rstest` 0.28.0;
  `rstest-bdd` 0.5.0; `googletest` 0.14.4; `pretty_assertions` 1.4.1; `insta`
  1.47.2; `proptest` 1.11.0; and `trybuild` 1.0.117. **Impact:** These are
  manifest additions to `repovec-mcpd`, not new workspace dependencies. Any
  further `tokio` feature, such as `net` or `signal`, is a workspace manifest
  change to record in the ADR.
- **Observation:** A loopback HTTP test fixture exists, but it faces the other
  way. **Evidence:** `repovec_test_helpers::recording_http` is a scripted
  server that records requests from a blocking client. `repovecd` uses
  `reqwest` 0.12 with its blocking client, declared in that crate and not in
  the workspace table. **Impact:** The MCP tests need a client that drives this
  daemon's listener, including a streamed SSE body. Follow the fixture's
  conventions (ephemeral loopback port, origin injected into the code under
  test), and decide in EP-M1 whether a test client belongs in
  `repovec-test-helpers` or stays local to `repovec-mcpd`.
- **Observation:** No test exercises the `repovec-mcpd` binary. **Evidence:**
  The startup contract is tested in
  `crates/repovec-core/src/appliance/daemon_startup/` (`tests.rs` and
  `tests_live.rs`). **Impact:** The serve handoff needs its own evidence, and
  the startup tests in `repovec-core` must keep passing unchanged.
- **Observation:** The caret requirement resolves to a newer release than the
  one described in the review. **Evidence:** `rmcp = "3.11.0"` resolved to
  3.12.0 (2026-11-26) during EP-M1. Its changelog changes client internals,
  cache hints, auth, and transport error handling, and the observed server
  behaviour is from 3.12.0. **Impact:** ADR 0003 records 3.12.0 as the verified
  release; the caret requirement stays, so a later resolution must be rechecked
  against the same contract tests.
- **Observation:** SEP-2243 standard headers become mandatory with the HTTP
  protocol-version header. **Evidence:** A POST carrying
  `MCP-Protocol-Version: 2026-07-28` without `Mcp-Method` returned 400 with
  JSON-RPC `-32020`; a `tools/call` also needs `Mcp-Name`. **Impact:** The
  status contract gains these rows, and the loopback tests must send the
  headers a real modern client sends. A client that signals the version only in
  `_meta` still works, as the RMCP tests show.
- **Observation:** `initialize` does not reject an unknown or modern version.
  **Evidence:** RMCP falls back to the newest supported handshake version
  (2025-11-25) when the requested version is unavailable over `initialize`, so
  a 2024-11-05 or 2026-07-28 `initialize` is answered as 2025-11-25.
  **Impact:** This is the specified negotiation fallback, not the removed
  HTTP+SSE transport; record it in the contract and do not add a bespoke
  refusal.
- **Observation:** Two repository lints shape the implementation. **Evidence:**
  Whitaker's `no_expect_outside_tests` rejects `#[tokio::main]`, which expands
  to an `expect`; `clippy::unused_async_trait_impl` rejects an `async fn` trait
  method that never awaits. **Impact:** The binary builds its runtime
  explicitly, and a handler method with no await is written as
  `fn ... -> impl Future`. The real `list_tools` awaits the backend, so the
  Clippy finding is specific to the prototype.
- **Observation:** JSON mode distinguishes eras in the result shape.
  **Evidence:** A modern result carries `resultType: "complete"`; a legacy
  result omits it, and `tools/list` gains `ttlMs` and `cacheScope` only for a
  modern peer. **Impact:** Snapshot normalization must keep the protocol
  version in the test case rather than asserting one shape for both eras.
- **Observation:** RMCP's handler bounds require `Send` futures from a backend
  port. **Evidence:** The first EP-M2 signature used `async fn` in the trait,
  and the handler's future failed `Send`; changing the trait to
  `fn ... -> impl Future<...> + Send` fixed it. **Impact:** Keep the explicit
  `+ Send` on port methods; it is part of the contract RMCP needs.
- **Observation:** This repository requires `mod.rs` for a module that has
  child files. **Evidence:** `clippy::self_named_module_files` rejected
  `server.rs` beside `server/tests.rs`, so the handler lives in
  `server/mod.rs`. **Impact:** Follow the `mod.rs` layout for any module that
  grows test or child modules.
- **Observation:** A doc link to a feature-gated item breaks the default-feature
  rustdoc gate. **Evidence:** `make lint` failed on `[`Caller::for_test`]`
  because the item exists only with `test-support`; rendering it as a code span
  fixed the gate. **Impact:** Refer to feature-gated items in code spans, not
  intra-doc links.
- **Observation:** A `watch` notification is not a predicate wait. **Evidence:**
  `Receiver::changed()` resolves on any send, including `false`, so a
  cancellation wait that treated a wake-up as cancellation could release a
  backend early. **Impact:** `Cancellation::cancelled` loops until the value is
  true or the sender closes, and a test sends `false` before `true`.
- **Observation:** The test-support lints conflict in two places. **Evidence:**
  Clippy's `option_if_let_else` wants `map_or_else` where the closure panics,
  while Whitaker's `no_unwrap_or_else_panic` rejects the panicking closure and
  `unnecessary_option_map_or_else` rejects the identity form. Also, the
  `#[fixture]` macro re-emits its body as an inner block, moving
  `let_and_return` outside an item-scoped expectation. **Impact:** The test
  harness uses a documented `match` plus explicit `panic!` with an item-scoped
  `expect` for `option_if_let_else`, and the BDD module carries a module-level
  expectation for the macro-generated `let_and_return`.
- **Observation:** `reqwest` cannot produce a chunked body without a stream
  dependency. **Evidence:** Its length-carrying bodies always set
  `Content-Length`. **Impact:** The chunked body-bound test writes HTTP/1.1
  framing over a raw TCP connection, which also keeps the client independent of
  RMCP.
- **Observation:** Shutdown ends open SSE streams. **Evidence:** A
  progress-reporting call with a 30-second backend delay ends when the serving
  future is shut down, the server task joins, and a later connection fails.
  **Impact:** V-8's stream-ending and stop-accepting claims are pinned without
  a timeout-shaped test.
- **Observation:** The `serve` signature exceeded the repository's argument
  limit. **Evidence:** Clippy's `too_many_arguments` rejected five parameters.
  **Impact:** The backend and admission policy are grouped in `Endpoint`, which
  also makes the injected services explicit.
- **Observation:** `nest_service` is not an exact route. **Evidence:** Axum's
  nested service also matches `/mcp/` and `/mcp/{*rest}`, so a subpath reached
  admission and left the status contract's 404 claim untrue. **Impact:** The
  router uses `route_service("/mcp", ...)`, and open and closed compositions
  both test `/mcp/missing` as 404.
- **Observation:** The interoperability smoke needs RMCP's client features,
  which production does not. **Evidence:** The two lifecycle tests compile only
  with `client` and `transport-streamable-http-client-reqwest`, which add
  `reqwest` 0.13 to the test graph. **Impact:** Those features are declared in
  `[dev-dependencies]` only; the shipped dependency set is unchanged.
- **Observation:** A warm-up setup script moves a budget contract outside the
  Rust gates. **Evidence:** The first hosted `lint` run on `9a9c6c2` failed
  `test_the_profile_keeps_the_coverage_action_budgets`: the branch raised
  `global-timeout` to 42 minutes for four warm-up scripts, but the contract
  still asserted 35 minutes. `make lint` does not run
  `make test-workflow-contracts`, so the local gate suite missed it.
  **Impact:** The contract now derives the allowance sum from
  `.config/nextest.toml`, requires the ceiling to exceed it and stay below the
  45-minute `coverage` job, and names the mcpd driver's test for its exact-name
  override. Run `make test-workflow-contracts` alongside the local gates for
  nextest changes.
- **Observation:** Cargo feature unification defeats a feature-gate fixture in
  the crate's own test target. **Evidence:** `trybuild` copies a package's
  dev-dependencies into its generated project, and the self-dependency that
  enables `test-support` for `repovec-mcpd`'s tests also enables it there, so
  `Caller::for_test` stayed visible. **Impact:** The negative check generates
  its own workspace under `target/` with a plain path dependency, and the
  driver runs `cargo check` over it. Removing both feature gates makes the
  fixture compile and the check fail with "cargo check accepted
  `Caller::for_test`".
- **Observation:** An isolated fixture workspace re-resolves dependencies and
  can select a yanked version. **Evidence:** Hosted `test` and `coverage` on
  `e90bc54` failed because the fixture's fresh offline resolution chose
  `chacha20 0.10.1`, which the registry index now marks yanked, although the
  workspace lock still pins it. **Impact:** The fixture creation copies the
  workspace `Cargo.lock` into the fixture before the check, so the offline
  resolution uses the versions the surrounding build fetched.

## Decision log

- **Decision:** Adopt MCP 2026-07-28 as the foundation and serve earlier
  Streamable HTTP revisions statelessly on the same endpoint. **Rationale:**
  The newer revision keeps every capability RepoVec uses and removes mechanisms
  it does not need; the versioning specification defines dual-era servers; and
  legacy clients remain in use. The user accepted this on 2026-11-26.
  **Date/author:** 2026-11-26, planning agent, on the user's review.
- **Decision:** Use RMCP's Streamable HTTP service on Axum, subject to the
  EP-M1 checks. **Rationale:** RMCP 3.11.0 documents both protocol eras,
  stateless serving, body limits, and Host and Origin validation. Writing the
  same protocol by hand would duplicate a maintained implementation.
  **Date/author:** 2026-11-26, planning agent.
- **Decision:** Treat a closed response stream as cancellation for both eras.
  **Rationale:** 2026-07-28 requires it. For legacy clients, 2025-11-25 says a
  disconnect should not be read as cancellation, but without replay the result
  cannot be delivered, and every tool is a read-only query. The deviation is
  recorded in ADR 0003 and was accepted on 2026-11-26. **Date/author:**
  2026-11-26, planning agent.
- **Decision:** Move admission limits, ownership evidence, and cancellation
  propagation to roadmap item 4.1.2. **Rationale:** With sessions gone, 4.1.2
  was redefined as request ownership, admission, and cancellation. Keeping
  4.1.1 to the endpoint and its negotiation gives the smallest useful
  increment; the shipped composition stays closed throughout. **Date/author:**
  2026-11-26, planning agent.
- **Decision:** Allow RMCP's model types in application ports. **Rationale:**
  The backend bridge in 4.2 will be an RMCP client, so a second, owned model of
  tools and results would only be translated back. Transport types stay in the
  adapter. **Date/author:** 2026-11-26, planning agent.
- **Decision:** Keep the shipped daemon fail-closed, while exposing the
  transport to real loopback end-to-end tests with injected fake backend and
  admission policies. **Rationale:** Authentication and Origin enforcement have
  separate roadmap owners, and the grepai bridge belongs to item 4.2.
  **Date/author:** 2026-10-20, planning agent; reaffirmed 2026-11-26.
- **Decision:** No Verus milestone is proposed. **Rationale:** The contracts
  are finite negotiation and dispatch partitions over a third-party protocol
  implementation. `rstest` tables and real HTTP tests exercise them directly.
  **Date/author:** 2026-10-20, planning agent; reaffirmed 2026-11-26.
- **Decision:** Treat Cranelift compatibility as out of scope for this work.
  **Rationale:** The Cranelift experiment found that its compile-time gain was
  outweighed by a threefold increase in binary size and slower test execution.
  Cranelift is retained only as an unsupported compile-time option, and the
  experiment is due to be revisited in about six months (May 2027).
  **Date/author:** 2026-11-18, planning agent, on the user's instruction.
- **Decision:** Treat `rmcp` 3.12.0 as the verified release while keeping the
  caret requirement `3.11.0`. **Rationale:** Cargo resolves the caret
  requirement to 3.12.0, so verifying 3.11.0 alone would leave the shipped
  resolution untested. The 3.12.0 changelog was reviewed and the whole EP-M1
  contract observed against it. **Date/author:** 2026-11-28, implementation
  agent.
- **Decision:** Model admission as one `Admission` port returning a semantic
  `Denial` of `Unauthorized`, `Forbidden`, or `Unavailable`. **Rationale:**
  4.1.1 needs the pre-body gate and its 401/403/503 outcomes; composing the
  Origin policy of 4.1.3 with the token policy of 4.3 belongs to those items,
  not to a second port. The adapter maps each denial to its status.
  **Date/author:** 2026-11-28, implementation agent.
- **Decision:** Make `Caller` opaque, with construction for test fakes behind
  the crate's `test-support` feature. **Rationale:** Admission is the only
  production producer; test composition must inject an accepting admission
  without opening a public constructor. **Date/author:** 2026-11-28,
  implementation agent.
- **Decision:** Implement the pre-body gate as Axum middleware
  (`from_fn_with_state`) rather than a handwritten Tower layer. **Rationale:**
  Axum is an approved dependency and its middleware is the same Tower layer
  contract; adding `tower` directly would be an unapproved dependency for no
  behavioural gain. EP-M1 observed the required 401/403/503 and caller
  propagation. **Date/author:** 2026-11-28, implementation agent.
- **Decision:** Keep the handler generic over the backend type rather than
  introducing an `async-trait` dependency. **Rationale:** RMCP's
  `StreamableHttpService` is generic over its handler, and the workspace has no
  `async-trait` requirement; generics keep the port's future-returning methods
  without another dependency. **Date/author:** 2026-11-28, implementation agent.
- **Decision:** Extract the loopback harness into the test-only
  `repovec-mcpd-test-support` crate. **Rationale:** The harness is shared by
  six integration-test binaries with different subsets of helpers. A normal
  library keeps unused helpers visible instead of hiding them behind a
  module-wide `dead_code` expectation, and its fallible helpers return
  `HarnessError` so a test propagates a setup failure instead of the harness
  panicking. The crate is `publish = false` and exists only for tests.
  **Date/author:** 2026-11-29, implementation agent.
- **Decision:** Use `route_service` for `/mcp`, not `nest_service`.
  **Rationale:** Only the exact path is the MCP route; a nested service would
  answer subpaths that the status contract sends to 404. **Date/author:**
  2026-11-29, implementation agent.
- **Decision:** Enable RMCP's client transport only in the crate's dev
  dependencies for the interoperability smoke. **Rationale:** The plan requires
  an RMCP client in both lifecycles, but shipping the client, its reqwest
  backend, and its TLS surface is unnecessary for the server. **Date/author:**
  2026-11-29, implementation agent.
- **Decision:** Group the endpoint's backend and admission policy in an
  `Endpoint` value passed to `serve`. **Rationale:** The serving function has
  to accept both injected services and lifecycle controls; grouping the two
  services satisfies the repository's argument limit and makes the dependency
  pair explicit. **Date/author:** 2026-11-29, implementation agent.
- **Decision:** Use a raw TCP client for the chunked body-bound test rather
  than add a stream dependency. **Rationale:** The plan permits one non-RMCP
  HTTP client; `reqwest` cannot send a chunked body without another crate, and
  a raw request keeps the test independent of both clients. **Date/author:**
  2026-11-29, implementation agent.
- **Decision:** Record the internal structure, port ownership, and reuse policy
  in `docs/repovec-mcpd-architecture.md` as the ports are introduced.
  **Rationale:** The repository's abstraction policy requires a new port's
  scope and reuse rules to be documented before it spreads; keeping the record
  beside the implementation avoids a late documentation catch-up.
  **Date/author:** 2026-11-29, implementation agent.
- **Decision:** Keep endpoint metrics out of 4.1.1 and add request-boundary
  tracing spans instead. **Rationale:** No metrics exporter is installed, and
  roadmap item 4.1.2 now explicitly owns endpoint admission-denial,
  backend-failure, and request-outcome metrics with bounded labels. The spans
  carry the method, path, and protocol version; they do not carry
  client-supplied tool names. Cancellation and dropped-progress transitions log
  at debug with stable event names and bounded fields, and denial and
  backend-failure events keep stable categories. **Date/author:** 2026-11-29,
  implementation agent.
- **Superseded (2026-11-26):** The first draft proposed pinning MCP
  2025-11-25, comparing a thin Axum adapter with the SDK, owning a GET stream
  per connection, rejecting `Last-Event-ID` as a documented replay gap, and
  letting POST work outlive a disconnect. ADR 0003 records that proposal as
  Option A and the evidence against it.

## Outcomes & retrospective

Planning delivered as a draft for approval, then reopened on 2026-11-26 before
any implementation. The lesson recorded so far is that the first draft accepted
the roadmap's mechanisms as requirements and designed carefully around them;
the review asked which capabilities those mechanisms served and found none.

Implementation completed on 2026-11-29.

- **Delivered transport.** `repovec-mcpd` serves one exact `/mcp` route on
  loopback `127.0.0.1:8080` with RMCP's stateless Streamable HTTP service. POST
  is answered with one JSON object or a request-scoped SSE stream;
  `server/discover` reports the supported versions and tools capability;
  earlier clients complete `initialize` for 2025-03-26, 2025-06-18, and
  2025-11-25 without a session. GET and DELETE return 405 once a request is
  admitted, and no response carries `Mcp-Session-Id`.
- **Delivered gate.** Admission runs before any body is read. The shipped
  composition supplies `ClosedAdmission`, so every `/mcp` method answers 503;
  there is no configuration that opens it. Startup checks still run before the
  serving runtime, and shutdown ends open streams and stops accepting.
- **Evidence.** Twenty-five `repovec-mcpd` unit tests, forty-four integration
  tests across the contract, partition, ownership, production, and interop
  files, six BDD scenarios, three wire snapshots, and nineteen doctests. The
  full workspace reports 942 nextest cases and 165 doctests passing at the
  rebased candidate; the original 2026-11-29 run reported 943 before main
  removed the environment-policy lint UI test.
- **Accepted deviations.** Legacy disconnect is treated as cancellation (ADR
  0003). The 2024-11-05 HTTP+SSE transport is not offered, and an `initialize`
  naming it falls back to 2025-11-25. Request limits, cancellation propagation,
  Origin policy, the grepai bridge, and tokens remain with their own roadmap
  items. No Verus milestone was selected.
- **Remaining limitations.** The endpoint is unauthenticated, loopback-only,
  and closed to real MCP work. HTTPS deployment and remote corpus access are
  not part of this item. The pinned resolution is `rmcp` 3.12.0; a later 3.x
  resolution must be rechecked against the contract tests.

## Context and orientation

`crates/repovec-mcpd` is the daemon binary. Its `main.rs` initializes tracing,
runs synchronous startup validation in `repovec-core`, and only then builds one
persistent async runtime and serves a loopback listener at `127.0.0.1:8080`; it
does not create a nested runtime. The listener returns 503 while backend or
security policies are absent. The crate declares `rmcp`, `axum`, and `tokio`
for the ports, protocol handler, and transport. `Cargo.toml` holds workspace
dependency versions, and RMCP's client features are dev-dependencies only for
the interoperability smoke.

The terms used below:

- A _modern_ client speaks MCP 2026-07-28. Each of its requests carries the
  protocol version, client identity, and client capabilities, in headers and in
  the JSON-RPC `_meta` field. It may call `server/discover` first.
- A _legacy_ client speaks an earlier revision. It begins with an
  `initialize` request and expects a negotiated version in the reply.
- A _dual-era_ server answers both. RMCP gates each behaviour on the version
  a request negotiates.
- An _application port_ is a Rust trait owned by the daemon's application
  layer and implemented by an adapter or a test fake.
- _Admission_ is the decision, made before a request body is read, whether a
  request may proceed and on whose behalf.

Read these references before implementation:

- [Technical design: remote endpoint and MCP transport/security
  invariants](../repovec-appliance-technical-design.md).
- [ADR 0003: MCP transport baseline](../adrs/adr-0003-mcp-transport-baseline.md).
- [ADR 0004: Terminate MCP and manage grepai backends](../adrs/adr-0004-grepai-backend-bridge.md).
- [Roadmap items 4.1.1–4.2.3](../roadmap.md).
- [Rust testing with rstest fixtures](../rust-testing-with-rstest-fixtures.md).
- [Rust doctest and DRY guide](../rust-doctest-dry-guide.md), for any public
  Rust API examples (not for private handler behaviour).
- [Dependency-injection testing guide](../reliable-testing-in-rust-via-dependency-injection.md).
- [Complexity antipatterns and refactoring strategies](../complexity-antipatterns-and-refactoring-strategies.md).
- [rstest-bdd user's guide](../rstest-bdd-users-guide.md).
- Skills: `hexagonal-architecture`, `rust-router`, `execplans`,
  `firecrawl-mcp`, plus the routed web-service, async, testing, and
  verification references selected during implementation.

Protocol and library references, checked through Firecrawl on 2026-11-26:

- [MCP 2026-07-28 Streamable HTTP](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http)
  defines the POST endpoint, request metadata headers, response modes,
  cancellation by stream closure, and how a modern-only server answers legacy
  traffic.
- [MCP 2026-07-28 versioning](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning)
  defines the era model, `server/discover`, and the compatibility matrix.
- [MCP 2025-11-25 transports](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports)
  defines the legacy behaviour that compatibility must not contradict.
- [RMCP README at 3.11.0](https://github.com/modelcontextprotocol/rust-sdk/blob/rmcp-v3.11.0/README.md)
  and
  [`StreamableHttpServerConfig`](https://docs.rs/rmcp/latest/rmcp/transport/streamable_http_server/tower/struct.StreamableHttpServerConfig.html)
  document the server transport this plan uses.

## Conformance basis

- `docs/roadmap.md`, item 4.1.1, as revised on 2026-11-26: one endpoint
  accepting POST; JSON single-response and SSE modes; `server/discover`; legacy
  clients served through `initialize` without sessions; GET and DELETE refused
  with 405; no `Mcp-Session-Id`. Items 4.1.2, 4.1.3, 4.2, and 4.3 remain
  explicitly out of scope.
- `docs/repovec-appliance-technical-design.md`, “MCP transport and security
  invariants” and “Bridging to grepai MCP tools”.
- `docs/adrs/adr-0003-mcp-transport-baseline.md`, accepted decision: modern
  stateless foundation, stateless legacy compatibility, RMCP, and a fail-closed
  shipping composition.
- `docs/adrs/adr-0004-grepai-backend-bridge.md`, accepted decision, for the
  shape of the backend port only.
- Repository baseline: `e8ed31007f784742620c8a73959c998964fae871`, inspected
  on 2026-11-24. This identifies the inspected source tree, not a specification
  revision.
- Governing standard: MCP Streamable HTTP 2026-07-28, with the earlier
  revisions' behaviour for clients that negotiate them.
- Any new durable architectural choice must update ADR 0003 and the technical
  design before the affected milestone is accepted.

Trace links:

```plaintext
ROADMAP-4.1.1 -> TDD-MCP-TRANSPORT -> ADR-0003 -> EP-M1..EP-M4 -> HTTP contract tests
ROADMAP-4.1.2/4.1.3/4.2/4.3 -> explicit exclusions -> no limits/origin/bridge/token work
```

## Verification plan

The contract has two owners. MCP defines the protocol outcomes, and RMCP
implements them; this plan pins them with tests so that a change in either is
noticed. RepoVec defines admission and the closed production composition, and
implements them in a layer placed in front of the RMCP service.

Admission runs first and reads no request body. Closed production admission
takes precedence over every other `/mcp` outcome. In an injected open
composition the order is Origin, then authentication, then the protocol.
Unknown paths return 404; no second MCP route is introduced.

| Input or outcome                                                            | HTTP result                                                       | Owner         |
| --------------------------------------------------------------------------- | ----------------------------------------------------------------- | ------------- |
| Production admission is closed                                              | `503` for every `/mcp` method, before the body is read            | RepoVec       |
| Injected Origin policy denies a request                                     | `403`, before the backend is called                               | RepoVec, MCP  |
| Injected authentication policy denies a request                             | `401`, before the backend is called                               | RepoVec       |
| GET or DELETE on `/mcp`                                                     | `405`                                                             | MCP, ADR 0003 |
| Modern request whose backend replies without notifications                  | `200`, `application/json`, one result object                      | MCP           |
| Modern request whose backend emits progress first                           | `200`, `text/event-stream`, notifications then one final response | MCP           |
| `server/discover`                                                           | `200`, supported versions, tools capability, server identity      | MCP           |
| Modern request with a version the server does not support                   | `400`, `UnsupportedProtocolVersionError` listing supported ones   | MCP           |
| Modern request whose header and `_meta` versions differ                     | `400`, `HeaderMismatch` error                                     | MCP           |
| Modern request for a method the server does not implement                   | `404`, JSON-RPC error `-32601`                                    | MCP           |
| Legacy `initialize`                                                         | `200`, negotiated legacy version, no `Mcp-Session-Id` header      | ADR 0003      |
| Legacy tool call after `initialize`                                         | `200`, served without a session                                   | ADR 0003      |
| Request carrying `Mcp-Session-Id` or `Last-Event-ID`                        | The header is ignored; no session header is returned              | MCP           |
| POST without both accepted media types in `Accept`                          | `406`                                                             | MCP, RMCP     |
| POST whose `Content-Type` is not `application/json`                         | `415`                                                             | MCP, RMCP     |
| 2026-07-28 request without `Mcp-Method`, or `tools/call` without `Mcp-Name` | `400`, JSON-RPC `-32020`                                          | MCP, RMCP     |
| `initialize` naming a version unavailable over the handshake                | `200`, newest supported handshake version (2025-11-25)            | MCP, RMCP     |
| Modern `tools/list`                                                         | `200`, catalogue with RMCP-supplied cache hints                   | MCP           |
| Request body larger than the configured limit                               | `413`                                                             | RMCP          |
| Any path other than `/mcp`                                                  | `404`                                                             | RepoVec       |

Caption: Status contract for the endpoint, and who defines each row. The
Accept, Content-Type, standard-header, initialize-fallback, and `tools/list`
rows were observed in EP-M1 and added before EP-M2, as the plan requires for
behaviour the specification leaves open.

Rows owned by MCP cite the 2026-07-28 transport and versioning pages. EP-M1
observes every row against the real RMCP crate. If RMCP's behaviour differs
from a row that MCP defines, stop: that is a conformance defect to report
upstream and to record in ADR 0003, not a row to edit quietly. Behaviour the
specification leaves open, such as a missing `Accept` header, is observed in
EP-M1 and added to this table before EP-M2 begins.

| Obligation               | What must hold                                                                                                                                                                               | Evidence                                                                                                            |
| ------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| V-1 Negotiation          | Every era, version, and method partition in the table above produces its stated result. No partition is left to an untested default.                                                         | `rstest` cases over a loopback socket with a non-RMCP client                                                        |
| V-2 No session artefacts | No response in any era carries `Mcp-Session-Id`. GET and DELETE never open a stream. A legacy client completes `initialize` and a tool call with no session.                                 | Loopback tests; an RMCP client in its `Initialize` lifecycle as an interoperability smoke                           |
| V-3 Wire representation  | JSON mode is one complete JSON object carrying the request's ID. SSE mode is valid event framing, each data payload a JSON-RPC message, ending with the one final response for that request. | Loopback tests; `insta` snapshots of normalized JSON and SSE bodies                                                 |
| V-4 Response ownership   | Two concurrent requests with equal JSON-RPC IDs each receive the result of their own call.                                                                                                   | One loopback test with a fake backend that returns a caller-specific marker                                         |
| V-5 Production gate      | The shipped composition answers 503 to every method without reading a body or calling a backend, and has no configuration that opens it.                                                     | Loopback tests against `serve_closed`; a closed BDD scenario with a recording fake backend                          |
| V-6 Contract examples    | The observable endpoint supports the scenarios listed under "Plan of work".                                                                                                                  | `rstest-bdd` scenarios backed by a real loopback server                                                             |
| V-7 Body bound           | A body over the limit is refused with 413 whether it arrives with `Content-Length` or chunked.                                                                                               | Loopback tests with both encodings                                                                                  |
| V-8 Startup and shutdown | Startup checks run before the runtime starts; a failed check starts no listener. Shutdown stops accepting and ends open streams.                                                             | Composition-function tests with injected startup checks and an ephemeral listener                                   |
| V-9 Caller boundary      | An external crate cannot forge a `Caller` with a struct literal or reach the crate-private constructor; the test-only constructor stays behind `test-support`.                               | `trybuild` fixtures for the private field and constructor; an isolated-workspace `cargo check` for the feature gate |

Caption: Verification obligations and their executable evidence.

Executed evidence (2026-11-29), in `crates/repovec-mcpd/tests/`:

- V-1 and V-2: `streamable_http_endpoint` covers the modern JSON call, the SSE
  call, and 405 for GET and DELETE; `streamable_http_versions` covers
  `server/discover`, three legacy versions with no session header, the version
  fallback, and the ignored session and replay headers.
  `streamable_http_partitions` covers unsupported versions, header/`_meta`
  mismatch, unknown methods, missing standard headers, media types, the body
  bound, subpaths, and the denial statuses. `streamable_http_interop` adds an
  RMCP client in its `Discover` and `Initialize` lifecycles; each completes one
  tool call.
- V-3: `insta` snapshots pin the modern JSON result, the SSE event sequence,
  and the discover result.
- V-4: `streamable_http_ownership` sends two concurrent requests with id 7 as
  different principals and asserts each response carries its own marker.
- V-5: `streamable_http_production` starts the shipped `serve_closed`
  composition and observes 503 for an oversized POST, GET, DELETE, and a tool
  call, while an unknown path and a `/mcp` subpath stay 404. One case declares
  an oversized `Content-Length` and withholds the body, proving the denial
  arrives before the body does. The closed BDD scenario separately proves the
  test-only counter records no backend call.
- V-6: the six `streamable_http_bdd` scenarios execute the feature file.
- V-7: `streamable_http_partitions` and `streamable_http_limits` send a
  `Content-Length` body and a raw chunked body over 1 MiB and observe 413 for
  both.
- V-8: `composition::tests` proves a failed startup check starts no runtime;
  `streamable_http_ownership` proves shutdown ends an open SSE stream and stops
  accepting connections.

- V-9: `tests/compile_time.rs` compiles two fixtures under `trybuild`; they
  prove the private field and the crate-private constructor are unreachable
  from an external crate. A third check generates a temporary workspace under
  `target/`, depends on `repovec-mcpd` without `test-support`, and runs
  `cargo check` over it; it proves `Caller::for_test` is unavailable in that
  build. The generated workspace is removed on drop. The driver is registered in
  `.config/nextest.toml` with the nested-build group, an exact-name
  slow-timeout override, and a warm-up script.
- Telemetry: `server::tests` captures `mcp_cancellation_propagated` and
  `mcp_cancellation_bridge_closed` through `capture_logs`; the endpoint
  telemetry tests assert `mcp_progress_dropped` and the propagated event
  through the same collection path; and `streamable_http_telemetry_process`
  runs the test-only `repovec-mcpd-telemetry-probe` with
  `RUST_LOG=repovec_mcpd=debug` and asserts the events in the child's output.

### Seeded-fault evidence

Each experiment changed one production behaviour or test fake, ran the owning
test, and restored the file before the next experiment. The failures below are
the observed output, not predictions.

| Obligation | Seeded fault                                                                                          | Observed failure                                                                                                                                                                                               |
| ---------- | ----------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| V-1        | Advertise `2024-11-05` in `SUPPORTED_PROTOCOL_VERSIONS`                                               | `server_discover_lists_the_supported_versions_and_tools` failed at `streamable_http_endpoint.rs:141`: discover versions differed from the contract                                                             |
| V-2        | Set RMCP `legacy_session_mode(true)`                                                                  | All three legacy cases failed at `streamable_http_endpoint.rs:166`: `initialize` did not succeed, and the legacy session path engaged                                                                          |
| V-3        | Drop progress updates in `PeerProgressSink::report`                                                   | `a_progress_notification_switches_the_response_to_sse` failed at `streamable_http_endpoint.rs:87`: the response used JSON instead of SSE                                                                       |
| V-4        | Make `FakeResult::CallerMarker` ignore the caller                                                     | `concurrent_requests_with_equal_ids_receive_their_own_result` failed at `streamable_http_ownership.rs:68`: alice did not receive her own marker                                                                |
| V-5        | Remove the admission route layer                                                                      | `the_shipped_composition_answers_before_the_body_arrives` failed at `common/wire.rs:16`: the denial deadline elapsed because the server waited for the body                                                    |
| V-6        | Remove the admission route layer                                                                      | The BDD scenario `Keep the shipped daemon closed` failed at `streamable_http_bdd.rs:398`: status was 200, not 503                                                                                              |
| V-7        | Set the default body limit to `usize::MAX`                                                            | `a_body_over_the_limit_is_refused_with_content_length` failed at `streamable_http_partitions.rs:229`: the body was not refused                                                                                 |
| V-8        | Reverse `run_daemon` to run the server before startup; then drop the service cancellation on shutdown | `a_failed_startup_check_starts_no_runtime` failed at `composition/tests.rs:26`; `shutdown_ends_an_open_stream_and_stops_accepting_connections` failed at `streamable_http_ownership.rs:130` after five seconds |
| V-9        | Remove both `#[cfg(any(test, feature = "test-support"))]` gates on `Caller`                           | `for_test_is_unavailable_without_test_support` failed: `cargo check accepted Caller::for_test without the test-support feature`; restoring the gates made it pass                                              |

Caption: Seeded faults and the failing test output observed for each
obligation. Line numbers refer to the tree at the time of each experiment; V-1
and V-2's tests now live in `streamable_http_versions`, and V-7's in
`streamable_http_limits`.

Each obligation needs a plausible wrong implementation that its test rejects.
For V-2, a server left in RMCP's default legacy session mode returns a session
header. For V-5, a composition that consults the admission policy after the
body is read lets an oversized body reach the 413 path. For V-4, a fake that
ignores the caller returns the same marker twice. Record the seeded fault and
the failing output for each obligation in this plan.

No Verus proof is selected. These obligations concern finite negotiation
partitions and the behaviour of a third-party protocol implementation over a
network boundary, and tests at that boundary are the appropriate evidence. Do
not add proof files, a stub gate, or solver plumbing. The repository has no
`tools/verus/` or `verus/` directory at this baseline.

Property tests are not selected either. Every negotiation result is a finite
partition of known versions, methods, media types, and header combinations, and
the `rstest` tables exercise each row. A generated string can only be refused
or fall back by the same rules, so a property test would restate the table
without adding an input class.

External axioms are limited to the MCP specification's normative contract; the
documented RMCP, Axum, and Tokio APIs; and the operating system's loopback
socket behaviour. Do not attempt to prove third-party internals. Test the
repository-owned composition against those actual interfaces.

## Plan of work

The work is test-first. Each implementation stage starts with the smallest
failing contract test, makes the smallest change that turns it green, then
refactors while retaining the same focused evidence. `repovec-mcpd` gains a
`src/lib.rs` target so that integration tests can drive the same composition
function the binary uses.

Use stable scenario and test names and injected clocks; never mutate the parent
process environment. Preserve the existing startup tests in
`crates/repovec-core/src/appliance/daemon_startup/`, and test the new serve
handoff through the production composition function with injected startup
checks and an ephemeral listener.

The structure has three parts:

- an application layer that owns the `ToolBackend` and `Admission` ports;
- a small RMCP server handler in `src/server/` that advertises tools only and
  delegates to the backend port;
- an inbound adapter that builds RMCP's Streamable HTTP service with legacy
  session mode disabled, sets the body limit, places the admission layer in
  front of it, and mounts both at `/mcp` on an Axum router; and
- a composition root that runs the startup checks, builds the runtime, binds
  the listener, and wires either the closed production policies or, in tests,
  injected fakes.

Use these initial defaults unless EP-M1 gives a reason to change them: loopback
bind `127.0.0.1:8080`, and a 1 MiB POST body limit. Concurrency limits and
request deadlines belong to item 4.1.2.

The behavioural scenarios are:

```gherkin
Feature: Streamable HTTP endpoint

  Scenario: Answer a modern tool call with JSON
    Given the MCP test server has an accepting fake backend
    When a modern client posts a tool call
    Then the response is one JSON result with status 200

  Scenario: Stream progress before the result
    Given the MCP test server has a fake backend that reports progress
    When a modern client posts a tool call with a progress token
    Then the response is an event stream ending with the result

  Scenario: Describe the server before any other request
    Given the MCP test server has an accepting fake backend
    When a modern client posts server/discover
    Then the response lists the supported versions and the tools capability

  Scenario: Serve a legacy client without a session
    Given the MCP test server has an accepting fake backend
    When a legacy client initializes and then posts a tool call
    Then both responses succeed and neither carries a session header

  Scenario: Refuse the removed stream endpoint
    Given the MCP test server has an accepting fake backend
    When a client sends GET to the MCP endpoint
    Then the response status is 405

  Scenario: Keep the shipped daemon closed
    Given the MCP daemon has no backend or accepted security policies
    When a client posts a tool call
    Then the response status is 503 and no backend is called
```

Use `googletest` matchers, `pretty_assertions` for structured values, `rstest`
tables for the negotiation partitions, and `insta` snapshots only for stable
multivariant wire output with nondeterministic fields normalized. Do not use
external grepai, TLS, or a public service in these tests.

Update `docs/repovec-appliance-technical-design.md` and ADR 0003 with the
verified RMCP version and features, the listener, the body limit, and the
observed legacy behaviour. Add `docs/repovec-mcpd-architecture.md` to document
the ports, their ownership, and their reuse rules. Update
`docs/developers-guide.md` with the adapter and test-injection convention.
Update `docs/users-guide.md` because the daemon changes from startup-and-exit
to a persistent loopback service returning 503 while disabled; state the bind
address, status behaviour, startup and shutdown behaviour, the protocol
revisions served, and that public authenticated access is not yet available.
Mark roadmap item 4.1.1 done only in the completed implementation milestone,
after documentation and all gates pass.

## Milestones and plateaus

### EP-M1 — RMCP verification

**Requirements and gaps:** ROADMAP-4.1.1 and the ADR-0003 choice of RMCP. **End
state:** A disposable prototype in repository scratch space, never a `/tmp`
build target, mounts RMCP's Streamable HTTP service with a trivial handler, and
each check below is observed over a loopback socket with a non-RMCP client.
Record the exact crate version, features, and observations in ADR 0003, then
delete the prototype before the milestone commit. The checks:

1. A modern tool call succeeds, and `server/discover` reports the supported
   versions.
2. With `legacy_session_mode` disabled, `initialize` and a following tool
   call succeed for 2025-11-25, 2025-06-18, and 2025-03-26, and no response
   carries `Mcp-Session-Id`.
3. GET and DELETE return 405; `Mcp-Session-Id` and `Last-Event-ID` request
   headers change nothing.
4. Every row of the status contract that MCP or RMCP owns behaves as stated.
5. A handler that emits a notification before its result switches the
   response to SSE; one that does not replies with JSON.
6. Closing the response stream cancels the handler, for a modern and for a
   legacy request.
7. A Tower layer in front of the service can answer 503, 401, or 403 without
   the body being read, and can pass an authenticated caller to the handler.
8. A server handler can be written by hand, without RMCP's macros, and passes
   this repository's Clippy and Whitaker configuration.
9. RMCP's HTTP stack unifies with the `axum` and `hyper` versions already in
   `Cargo.lock`, or the cost of a second copy is recorded.

Run `make check-fmt`, `make typecheck`, `make lint`, and `make test`
sequentially; the retained repository must be green. **Acceptance evidence:** A
table in ADR 0003 giving the observed result of each check. **Conformance
check:** Requirements match ADR 0003; no public interface, trust boundary, or
persisted format is introduced; trace links are current. **Recovery:** Delete
the disposable prototype and repeat. If any check fails, stop and report it;
the tolerance above forbids a bespoke adapter without renewed approval.
**Remaining gaps:** No shipped listener or application backend. **Compatibility
decision:** none.

### EP-M2 — application ports and server handler

**Requirements and gaps:** The tool catalogue, tool calls, and capability
advertisement for ROADMAP-4.1.1. **End state:** Add failing tests, capture the
intended red evidence, then add `src/lib.rs`, the `ToolBackend` and `Admission`
ports, a fake backend for tests, and the RMCP server handler that advertises
tools only and delegates to the port. Add the `rmcp` dependency with the
features verified in EP-M1. No ignored, expected-failure, or staged-away tests
are permitted at this milestone boundary. Run `make check-fmt`,
`make typecheck`, `make lint`, and `make test` sequentially and commit only the
green plateau. **Acceptance evidence:** Handler tests show that the advertised
capabilities are tools only, that the catalogue and call results come from the
port, and that a backend error becomes an MCP error and never a fabricated
success. **Conformance check:** Recheck ROADMAP-4.1.1 clauses, port ownership,
dependency changes, and trace links. Ports are owned by the daemon application
and carry no transport type. **Recovery:** Revert the complete milestone commit
if necessary; preserve red and green transcripts in this plan. **Remaining
gaps:** Executable HTTP endpoint and socket evidence. **Compatibility
decision:** none.

### EP-M3 — HTTP endpoint, admission, and composition

**Requirements and gaps:** One `/mcp` endpoint, both response modes,
negotiation in both eras, the body bound, the closed production composition,
and runtime wiring. **End state:** The injected test composition serves the
status contract over loopback; the production composition answers 503. The
daemon's startup checks still run synchronously before the serve runtime
starts, and shutdown ends open streams. Run `make check-fmt`, `make typecheck`,
`make lint`, and `make test` sequentially after the milestone. **Acceptance
evidence:** Obligations V-1 to V-8 pass, each with its recorded seeded fault.
**Conformance check:** Confirm the wire contract in both eras; no session,
concurrency-limit, Origin-policy, bridge, or token implementation leaked into
this milestone; no unapproved public API, dependency, trust boundary, or
persisted format; keep trace links current. **Recovery:** Revert adapter wiring
while retaining tests and port contracts. **Remaining gaps:** Request limits
and cancellation propagation (4.1.2), Origin allowlist (4.1.3), grepai bridge
(4.2), tokens (4.3), HTTPS deployment, and remote corpus queries.
**Compatibility decision:** none.

### EP-M4 — documentation and acceptance

**Requirements and gaps:** Design traceability and complete observable
acceptance for ROADMAP-4.1.1. **End state:** Design, ADR, and developer
documentation reflects implementation; the users guide documents the persistent
listener and its unavailable response; roadmap item 4.1.1 is marked done only
after all implementation evidence passes. Run `make fmt`, `make markdownlint`,
and `make nixie` sequentially after documentation changes. Then run
`make check-fmt`, `make typecheck`, `make lint`, and `make test` sequentially.
**Acceptance evidence:** All gate transcripts are recorded in this plan, the
roadmap checkbox and design are accurate, and a loopback client can exercise
the injected transport while the shipped composition remains closed.
**Conformance check:** Reconcile discoveries against the roadmap, technical
design, ADR 0003, and the specification; verify all trace links and boundaries.
**Recovery:** Keep the implementation complete but leave the roadmap unchecked
if any required gate fails; correct the evidence and rerun the affected
sequential gates. **Remaining gaps:** Explicitly list the later roadmap items
above. **Compatibility decision:** none.

## Concrete steps

Run repository commands from the root of the candidate worktree. Delegate gates
to the `scrutineer` agent, the exclusive full-gate runner for this candidate.
Run formatting before format checks, lint, and tests; never overlap gates. At
each major implementation milestone, run the four project code gates
sequentially in this order; do not run them concurrently:

```sh
set -o pipefail
make check-fmt 2>&1 | tee /tmp/repovec-check-fmt-4-1-1.out
set -o pipefail
make typecheck 2>&1 | tee /tmp/repovec-typecheck-4-1-1.out
set -o pipefail
make lint 2>&1 | tee /tmp/repovec-lint-4-1-1.out
set -o pipefail
make test 2>&1 | tee /tmp/repovec-test-4-1-1.out
```

For documentation changes, also run in sequence:

```sh
set -o pipefail
make fmt 2>&1 | tee /tmp/repovec-fmt-4-1-1.out
set -o pipefail
make markdownlint 2>&1 | tee /tmp/repovec-markdownlint-4-1-1.out
set -o pipefail
make nixie 2>&1 | tee /tmp/repovec-nixie-4-1-1.out
```

The anticipated focused command is `cargo test -p repovec-mcpd`; the full
`make test` target is authoritative. Do not invent a passing test count: record
actual counts and concise output after execution. Expected acceptance
transcripts will include examples such as:

```plaintext
POST /mcp tools/call, 2026-07-28, backend replies directly -> 200 application/json
POST /mcp tools/call, 2026-07-28, backend reports progress -> 200 text/event-stream
POST /mcp server/discover                                  -> 200, tools capability only
POST /mcp initialize, 2025-11-25                           -> 200, no Mcp-Session-Id
GET  /mcp                                                  -> 405
production composition, any method                         -> 503, no backend call
```

## Validation and acceptance

Acceptance is behavioural. A loopback client that is not RMCP's can complete a
modern tool call in both response modes, call `server/discover`, complete a
legacy `initialize` and tool call without receiving a session, and be refused
on GET; and the shipped binary refuses MCP work until its real backend and
security policies are wired. An RMCP client completes one call in each of its
`Discover` and `Initialize` lifecycles as an interoperability smoke. The
protocol revisions served and the limitations must be stated accurately in the
design and ADR.

## Idempotence and recovery

Contract tests and loopback servers use ephemeral ports and injected
dependencies, so repeated test runs create no persistent state. Keep the `rmcp`
dependency and lockfile change only after EP-M1 passes. If a test process stops
midway, rerun the focused command; do not reuse a stale listener. If a
milestone fails, keep the last coherent commit and plan evidence, correct the
smallest failed contract, and rerun that milestone's gates sequentially.

## Artefacts and notes

Commit each coherent green milestone after its gates; never commit a red
intermediate state. Record conformance evidence and rollback commit IDs here.

Expected implementation artefacts include handler unit tests, the BDD feature
and step bindings, stable normalized snapshots for the JSON and SSE variants,
and a loopback end-to-end test. Exact module paths may be refined in EP-M1, but
that choice must not change port ownership or protocol contracts.

Implementation evidence:

- EP-M1 commit: `c5046d8`. Evidence in ADR 0003, "Verification record".
- EP-M2 (2026-11-29): `make check-fmt`, `make typecheck`, `make lint`,
  `make test`, `make markdownlint`, `make nixie`, and `make spelling` pass.
  `make test` reports 888 nextest cases passed (4 skipped) and 160 doctests
  passed, of which 15 unit tests and 14 doctests belong to `repovec-mcpd`. Logs:
  `/tmp/repovec-*-4-1-1.out`.
- Milestone review (2026-11-29):
  `coderabbit review --agent --committed --base-commit e8ed3100` completed over
  all 19 changed files with three findings, all dispositioned:
  `Caller::admitted` now shares the test-support gate,
  `Cancellation::cancelled` rechecks the value after every notification, and
  the stale Outcomes/Context/contents wording was corrected. Log:
  `/tmp/repovec-coderabbit-ep-m2-4-1-1.out`.
- Review round 2 (2026-11-29): the loopback harness moved to the test-only
  `repovec-mcpd-test-support` crate with fallible `HarnessError` helpers; a
  trybuild `compile_time` driver pins the `Caller` privacy boundary and is
  registered in `.config/nextest.toml`; five pre-merge coverage tests were
  added; the closed backend exposes a test-only call counter; cancellation and
  dropped-progress transitions log at debug; endpoint metrics are recorded as
  roadmap item 4.1.2's responsibility. Final gates report 934 nextest cases (4
  skipped) and 165 doctests.
- EP-M4 (2026-11-29): final `make check-fmt`, `make typecheck`, `make lint`,
  `make test`, `make markdownlint`, `make nixie`, and `make spelling` all pass;
  `make test` reports 934 nextest cases (4 skipped) and 165 doctests after the
  partition table replaced eight similar test functions. Roadmap item 4.1.1 is
  marked done only after these results. Logs: `/tmp/repovec-*-4-1-1.out`.
- Final review (2026-11-29):
  `coderabbit review --agent --committed --base-commit e8ed3100` completed over
  all 42 changed files with eight minor findings, all addressed: `is_cancelled`
  now agrees with `cancelled` on a closed channel, the cancellation and
  ownership tests coordinate deterministically, the BDD assertions reject
  JSON-RPC errors, the roadmap qualifies the 405 criterion and the pooling
  fallback, and the seeded-fault evidence above is recorded. Log:
  `/tmp/repovec-coderabbit-final-4-1-1.out`.
- Pre-merge reconciliation (2026-11-29): CodeRabbit's focused reply asked for
  the remaining allowlisted Host values, a proof that `Caller::for_test` is
  unavailable without `test-support`, and telemetry exercised through the
  collection path. `the_host_allowlist_refuses_an_unlisted_host` now accepts
  `127.0.0.1`, `localhost`, and `[::1]`; the `no-test-support` fixture is its
  own workspace and the compile-time driver checks it with `cargo check`
  (seeded fault: removing both gates makes the fixture compile and the check
  fail); `mcp_cancellation_propagated` reports successful cancellation and
  `endpoint_events_report_progress_and_cancellation` asserts both event names
  and bounded fields through `capture_logs`. The developers' guide records the
  `RUST_LOG=repovec_mcpd=debug` collection path. The first hosted run of this
  round failed in `test` and `coverage` because the fixture's fresh offline
  resolution selected the yanked `chacha20 0.10.1`; the fixture creation now
  copies the workspace lock through `cap_std` handles before the check, and
  both lanes pass locally with the seeded lock.
- Verification round 3 (2026-11-29): the reconciliation reply asked for the
  binary's `RUST_LOG` path, deterministic `mcp_cancellation_bridge_closed`
  coverage, direct `serve_closed` tests, and the 400-line splits. The
  cancellation forwarder is extracted and unit-tested for both outcomes; the
  test-only `repovec-mcpd-telemetry-probe` binary runs the production
  subscriber and two process tests assert the events with
  `RUST_LOG=repovec_mcpd=debug`; `streamable_http_production` now starts
  `serve_closed`; `streamable_http_versions`, `streamable_http_limits`, and
  `streamable_http_bdd/support` split the oversized files; the discover
  snapshot moved to the versions binary; `server/tests.rs` became
  `server/tests/mod.rs` with the telemetry tests in `server/tests/telemetry.rs`
  to satisfy Whitaker's module limit. The closed BDD scenario retains the
  observed backend-call counter. Follow-up:
  `the_startup_handoff_reaches_the closed_composition` runs `run_daemon` around
  `serve_closed` on an ephemeral listener, and `Probe`'s child guard reaps the
  telemetry probe when readiness fails, covered by
  `a_live_probe_is_reaped_when_readiness_fails`. Final gates report 943 nextest
  cases (4 skipped) and 165 doctests.
- Verification round 4 (2026-11-29): the whole-plan assessment asked for
  bounded request telemetry, a stable progress-failure category, corrected
  header-order semantics, a source-tree-free compile fixture, and a stronger
  probe-cleanup test. Admission spans and events now record `GET`/`POST`/
  `DELETE`/`OTHER` and `/mcp`/`other`, with a custom-method capture test;
  progress failures log `error_category = "progress_delivery"` without the RMCP
  text; `RequestHead` documents map order and keeps duplicates, with a
  duplicate test; the compile fixture is generated under `target/` and removed
  on drop; and the probe test starts a live shell, proves its `/proc` entry is
  observable while it is alive, then proves the readiness failure reaped it. An
  independent reaper shares the child and stops it even if the primary guard is
  disabled or an assertion unwinds; a no-op `ChildGuard` makes the test fail
  with "ChildGuard did not take and reap the child" while the independent
  reaper still stops the process. Hosted CI run
  <https://github.com/leynos/repovec-appliance/actions/runs/46296162977> passes
  build, check-fmt, coverage, docs-gate, lint, spelling, systemd-gate, and
  test; the local unit-test gate was terminated by compile-queue saturation in
  its setup scripts, and its affected cases pass individually.
- Hosted CI repair (2026-11-29): the hosted `lint` job's workflow contract
  rejected the raised `global-timeout`. `nextest_budget_test.py` now derives
  the warm-up allowance sum from the configuration, requires the 42-minute
  ceiling to exceed it and stay below the coverage job's 45-minute ceiling, and
  lists the mcpd driver's test alongside the core and daemon drivers.
  `make test-workflow-contracts` passes with 370 cases. The coverage-ownership
  and developers-guide budget paragraphs were updated to four scripts and 41
  minutes of allowances.
- Telemetry regression control (2026-11-29): the integration test captures the
  handler span through a real request. Restoring `tool = %request.name` on the
  span makes the captured handler line carry `tool=secret-client-tool` and the
  test fails; the delivered span has no such field. The unit test also captures
  the debug event.
- EP-M3 review (2026-11-29):
  `coderabbit review --agent --committed --base-commit f888c85` completed over
  all 24 changed files with five minor findings, all fixed: the route is exact
  (`route_service`, so `/mcp/missing` is 404), the production gate has a
  with-held-body case, the users guide distinguishes shipped 503 from admitted
  405, the RMCP client interoperability smoke now exists, and stop helpers
  propagate task failures. Log: `/tmp/repovec-coderabbit-ep-m3-4-1-1.out`.

Planning validation (2026-10-20): `make fmt`, `make check-fmt`,
`make markdownlint` (including spelling), `make nixie`, and `git diff --check`
passed.

Rebase validation (2026-11-18 and 2026-11-24): the planning commits replayed
onto `main` at `df8c445` and then `e8ed310` without conflict.

Design review evidence (2026-11-26): sources were read through Firecrawl. The
MCP changelog, transport, and versioning pages, the RMCP release notes, README,
and configuration reference, the grepai changelog and `mcp-serve` reference,
and the MCP release-cycle announcement are linked from ADR 0003 and ADR 0004.
Nothing was executed against RMCP or grepai; EP-M1 and the ADR 0004 spike own
that evidence.

## Interfaces and dependencies

Create `crates/repovec-mcpd/src/application/` for the ports,
`crates/repovec-mcpd/src/server/` for the RMCP handler, and `src/transport/`
for the Axum and RMCP wiring. Use these conceptual signatures, refining the
async spelling and the RMCP type names to the verified release without changing
their contracts:

```rust,ignore
/// Supplies the tool catalogue and executes tool calls for one caller.
trait ToolBackend {
    async fn catalogue(&self, caller: &Caller) -> Result<Vec<Tool>, BackendError>;
    async fn call(&self, caller: &Caller, call: ToolCall, context: CallContext)
        -> Result<ToolOutcome, BackendError>;
}

/// Decides, before a body is read, whether a request may proceed.
trait Admission {
    fn admit(&self, head: &RequestHead) -> Result<Caller, Denial>;
}
```

`Tool`, `ToolCall`, and `ToolOutcome` stand for RMCP's tool, call-parameter,
and call-result model types. `Caller` is an opaque value produced only by
admission; it identifies who is asking and will carry the authorized corpus
scope once item 4.3 defines it. Every backend call receives it, which is what
lets item 4.2.2 authorize tool arguments. `CallContext` carries the request's
cancellation signal and a sink for progress notifications, so item 4.1.2 can
propagate cancellation without changing the port. `RequestHead` is an
application-owned view of the method, path, and headers; it is not an HTTP
framework type. `BackendError` and `Denial` are semantic error enums, not
opaque reports.

The production composition supplies an `Admission` that denies every request
with "service unavailable", and no backend. Tests supply an accepting admission
and a fake backend. There is no other way to open the endpoint.

`rstest`, `rstest-bdd`, `googletest`, `pretty_assertions`, `insta`, and
`proptest` are authorized test tools for the specified cases. All six are
already workspace dependencies; add to the `repovec-mcpd` manifest only what
the tests require.

## Revision note

Initial draft (2026-10-20): added the approved-scope candidate, versioned
transport contract, verification sketch, test-first milestones, and explicit
approval gate, pinned to MCP 2025-11-25.

Revision (2026-11-18): rebased onto `main`, recorded the Cranelift exclusion
and the newer repository rules, and added `make typecheck` to each milestone.

Revision (2026-11-24): rebased onto `main` at `e8ed310`; renumbered the ADR to
0003 under `docs/adrs/`; refreshed the repository baseline and observations.

Revision (2026-11-26): reopened the architectural decision on the user's
review. Replaced the 2025-11-25 pin with a 2026-07-28 stateless foundation and
stateless legacy compatibility; replaced the adapter comparison with
verification of RMCP; removed GET streams, the replay gap, and work that
outlives a disconnect; moved request limits and cancellation propagation to
item 4.1.2; and aligned the plan with ADR 0004 and the revised roadmap. The
user accepted the recommendations the same day, so ADR 0003 and ADR 0004 are
Accepted and the plan is approved. No implementation has started.
