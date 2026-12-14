# Documentation contents

- [Documentation contents](contents.md): index of the repository documentation
  set.

## Contributor guides

- [Users guide](users-guide.md): contributor and operator view of the
  user-visible continuous integration (CI) and documentation-gate behaviour.
- [Developers guide](developers-guide.md): maintainer workflow, quality gates,
  and repository automation policy.
- [Coverage ownership](coverage-ownership.md): which lane measures coverage,
  which workflow publishes it, and the verified gaps in baseline freshness.

## Design and architecture

- [repovec-appliance technical design](repovec-appliance-technical-design.md):
  system architecture, constraints, and design rationale for the appliance.
- [repovec-mcpd architecture](repovec-mcpd-architecture.md): internal structure,
  ports, ownership, and reuse policy for the MCP daemon.
- [ADR 0002: Share one confined traversal for GitHub REST listings](adrs/adr-0002-shared-github-rest-traversal.md):
  why every GitHub REST listing uses one crate-private, profile-driven, bounded
  traversal.
- [ADR 0003: MCP transport baseline](adrs/adr-0003-mcp-transport-baseline.md):
  stateless protocol foundation, legacy compatibility, and security boundary
  for the HTTP transport.
- [ADR 0004: Terminate MCP and manage grepai backends](adrs/adr-0004-grepai-backend-bridge.md):
  separation of the protocol lifecycle from pooled grepai subprocesses, with
  authorization of each tool call.
- [Nursery crates](nursery-crates.md): experimental crate interfaces,
  dependency boundaries, adoption constraints, and graduation evidence.
- [Complexity antipatterns and refactoring strategies](complexity-antipatterns-and-refactoring-strategies.md):
  maintainability and refactoring reference for contributors working in the
  codebase.

## Architecture decision records

- [ADR 0005: Retire the custom OAuth device flow](adrs/adr-0005-retire-custom-oauth-device-flow.md):
  delegates RFC 8628 protocol mechanics to the `oauth2` crate.
- [ADR 0006: Rationalize systemd and Quadlet analysis](adrs/adr-0006-rationalize-systemd-and-quadlet-analysis.md):
  separates parser adapters, appliance policy, official-tool verification, and
  live systemd control.
- [ADR 0007: Centralize unit contract policy](adrs/adr-0007-centralize-unit-contract-policy.md):
  defines parser-neutral rules and structured diagnostics.
- [ADR 0008: Manage extraction candidates in a nursery](adrs/adr-0008-manage-extraction-candidates-in-a-nursery.md):
  establishes the in-repository incubation and graduation model.
- [ADR 0009: Rationalize secret persistence](adrs/adr-0009-rationalize-secret-persistence.md):
  separates systemd credential delivery, protection codecs, durable storage,
  and Podman secret synchronization.
- [ADR 0010: GitHub token lifecycle](adrs/adr-0010-github-token-lifecycle.md):
  one serialized credential source, generations, durable retirement, and the
  proof scope for stored user tokens.

## Plans and execution

- [GitHub repository listing ExecPlan](execplans/2-2-1-repository-listing-via-git-hub-api.md):
  implementation plan and delivery evidence for roadmap item `2.2.1`.
- [Roadmap](roadmap.md): staged implementation plan and task tracking for the
  appliance.
- [GitHub device-flow OAuth client ExecPlan](execplans/2-1-1-implement-device-flow-oauth-client.md):
  pre-implementation plan for roadmap item `2.1.1`.
- [GitHub device-flow OAuth client retrospective](execplans/2-1-1-implement-device-flow-oauth-client-retrospective.md):
  execution evidence and validation notes for roadmap item `2.1.1`.
- [Token refresh and expiry handling ExecPlan](execplans/2-1-2-token-refresh-and-expiry-handling.md):
  approval-gated implementation and verification plan for roadmap item `2.1.2`.
- [Qdrant API-key authentication ExecPlan](execplans/1-2-2-configure-qdrant-api-key-authentication.md):
  delivery plan and validation notes for roadmap item `1.2.2`.
- [Qdrant liveness validation ExecPlan](execplans/1-2-3-validate-qdrant-liveness-from-rust.md):
  delivery plan and validation notes for roadmap item `1.2.3`.
- [Execution plan for 1.1.3: CI gating pipeline](execplans/1-1-3-ci-gating-pipeline.md):
  detailed delivery plan and implementation log for the CI-gating workstream.
- [Execution plan: Repovec target and static unit files (1.3.1)](execplans/1-3-1-define-repovec-target-and-static-unit-files.md):
  operator and maintainer plan for the appliance systemd target and static
  service units.
- [Migration notes for 0.2.0](migrations/0-2-0.md): compatibility guidance for
  callers updating to the Qdrant Quadlet observer trait-object API.
- [Streamable HTTP endpoint ExecPlan](execplans/4-1-1-streamable-http-endpoint.md):
  implementation plan and delivery evidence for roadmap item `4.1.1`.

## Reference and style

- [Documentation style guide](documentation-style-guide.md): repository
  standards for writing and structuring documentation.
- [Ortho-config users guide](ortho-config-users-guide.md): dependency reference
  for the `ortho-config` configuration model used by the project.
- [Reliable testing in Rust via dependency injection](reliable-testing-in-rust-via-dependency-injection.md):
  guidance on deterministic test design and dependency boundaries.
- [rstest-bdd users guide](rstest-bdd-users-guide.md): behavioural-testing
  reference used by this repository.
- [Rust doctest Don't Repeat Yourself (DRY) guide](rust-doctest-dry-guide.md):
  guidance for keeping Rust documentation examples maintainable.
- [Rust testing with rstest fixtures](rust-testing-with-rstest-fixtures.md):
  unit and integration testing reference for fixture-based Rust tests.
- [Scripting standards](scripting-standards.md): repository guidance for shell
  and CI glue scripts.
