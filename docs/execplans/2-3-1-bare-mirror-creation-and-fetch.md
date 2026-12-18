# Implement bare mirror creation and fetch (2.3.1)

Status: DRAFT — awaiting explicit approval before implementation.

This ExecPlan is a living document. Keep Constraints, Tolerances, Risks,
Progress, Surprises & discoveries, Decision log, Outcomes & retrospective,
Conformance basis, and Verification plan current at each milestone boundary.

## Purpose / big picture

Roadmap task 2.3.1 gives the control plane a callable operation that creates a
bare Git mirror at `/var/lib/repovec/git-mirrors/{owner}/{repo}.git` and
fetches updates into that same mirror on subsequent calls. A bare repository
stores Git objects and references without a checked-out source directory. A
mirror copies the remote's advertised reference names, including branches,
tags, and notes, rather than creating only remote-tracking branches.

Success is observable with a temporary upstream repository: synchronize it,
change commits and refs upstream, synchronize again, and compare the mirror's
ref names and object identifiers with the upstream advertisement. Its directory
and existing object store survive the second operation. Private GitHub access
uses the credential that repository listing (2.2.1) already acquires, either
the stored OAuth user token or an operator-supplied installation token, without
storing it in Git configuration.

This task delivers a library/application boundary plus a runnable example and
end-to-end tests. It does not add repository discovery, a scheduler, worktrees,
a new operator CLI, or automatic daemon startup synchronization. Those belong
to 2.2.2, 2.2.3, 2.3.2, and 2.3.3; 2.2.1 repository listing is already
delivered and supplies the identities and credentials this task consumes. The
roadmap remains unchecked during planning.

## Constraints

- Implementation starts only after explicit approval of this plan.
- Keep pure identity validation and the mirror port in `repovec-core`; put
  filesystem, subprocess, authentication wiring, and orchestration in
  `repovecd`. Dependencies point inward. Adapters do not call token-store or
  discovery adapters directly; the composition root supplies credentials.
- Reuse `RuntimePaths::git_mirrors_root()`. Production uses the provisioned
  private root, owned by `repovec`, with mode `0700`. Tests inject temporary
  roots. Use `cap_std::fs_utf8` and `camino` for owned filesystem operations.
- Never overwrite an invalid existing destination, follow an escaping symlink,
  delete another repository, or print/persist a bearer credential. Git command
  arguments contain no secrets. Do not change parent-process environment.
- Serialize operations on the same canonical repository across processes.
  Different repositories must not share a global operation lock.
- No shallow or partial clones, automatic worktree resets, branch filtering,
  Git pushes, automatic credential refresh, or repository removal in this task.
- Keep Rust modules below 400 lines, use semantic error enums, and retain the
  strict lint baseline. No compatibility wrappers for new or private APIs.
- Run formatting, format checks, type checks, lint, and tests sequentially. Use
  the shared Cargo cache and normal compiler admission. Disk exhaustion stops
  the work.
- Follow the development build standard in `docs/developers-guide.md`: the
  gates require the pinned mold linker and toolchain checked by
  `make check-build-tools`. Do not add a codegen backend to any Cargo profile.
- Cranelift compatibility is out of scope. The Cranelift experiment found that
  its build-time gains were outweighed by a threefold increase in binary size
  and slower test execution, so it remains only an unsupported compile-time
  option, to be revisited after about six months (not before May 2027). Make no
  dependency, design, linking, or test accommodation for Cranelift beyond
  normal Rust code hygiene, and do not treat a Cranelift-only failure as a
  defect of this task.
- `clippy.toml` disallows reading or mutating the process environment and
  `std::env::set_current_dir`. Give each Git child its working directory through
  `Command::current_dir`, never by changing the process directory.
- Every `assert!`, `assert_eq!`, and `assert_ne!` carries a diagnostic message
  stating the failed expectation, as `AGENTS.md` now requires.
- Before adding the mirror identity, `GitCommandRunner`, or any extracted
  helper, apply the abstraction policy in `AGENTS.md`: sweep the repository for
  equivalent behaviour, record the new item's scope and reuse policy, and
  document the decision in the technical design or developers' guide.
- Do not add a test that starts an example binary. Developers' guide section
  9.5 forbids it: on a clean target directory `cargo test --all-targets`
  produces no runnable example, and a nested build contends for compile
  admission. Command-line behaviour lives in a library `cli` module that tests
  drive in process.
- `make lint` enforces complete Python docstring coverage through
  `interrogate` over `integration-tests`, `scripts`, and `tests`. Any Python
  fixture added by this task carries full docstrings and lives under one of
  those targets, or its directory is added to `INTERROGATE_TARGETS`.

## Tolerances (exception triggers)

Stop, record a proposed deviation, set status to BLOCKED, and seek approval if
implementation needs a different transport, a new daemon/CLI workflow, changes
to provisioning ownership, a persistent metadata database, or more than 30
non-snapshot source/configuration files. The proposed Git CLI dependency and
new direct `base64` and `rustix` crate requirements are within scope; both are
already in `Cargo.lock` as transitive dependencies. Other new runtime
dependencies require review. `rustix` is reserved for safe Unix process-group
termination and no-replace rename where the standard library lacks the required
operation. `googletest` and `pretty_assertions` are already workspace
dependencies and `repovecd` development dependencies, so reuse them rather than
adding requirements. A necessary locking library is not silently added: first
assess the pinned standard library's file-lock API.

Stop after three unsuccessful attempts at the same focused regression and
report evidence rather than weakening its assertion. No elapsed-time limit is
imposed. A failing baseline gate is a blocker, not permission to suppress a
lint or skip a suite. New invariants or unapproved trust-boundary changes
require revisiting the contract and its verification before further coding.

## Risks

R1: configuration or environment can redirect Git or expose credentials (high
impact, medium likelihood). Build a child-only allowlisted environment,
validate managed configuration, and test hostile inherited configuration.

R2: process death, failed fetch, or competing writers can expose incomplete
state (high impact, medium likelihood). Stage creation privately, serialize
writers, publish once, and use Git's atomic ref transaction for fetch. Test
failure before publication and during a conflicting ref update.

R3: mirror semantics can invalidate later worktree assumptions (high impact,
medium likelihood). Mirror branches are remote-owned. Future worktrees must use
detached commits or a separately designed ref policy. Do not add
`--update-head-ok` to bypass checked-out-branch protection.

R4: subprocess paths are not capability-confined merely because Rust uses
`cap_std` (high impact, low likelihood within the service-owned tree). Validate
ownership and symlinks and require a private, cooperative service account.
Malicious root or same-UID writers are outside this isolation model.

R5: Git version and credential transport behaviour vary (medium impact, medium
likelihood). Record `git --version`, require the flags used here in integration
tests, and validate authenticated smart HTTP locally. Do not use live GitHub
accounts as a normal test dependency.

R6: GitHub repositories can be renamed or transferred, which changes
`{owner}/{repo}` while the numeric `RepositoryId` from 2.2.1 stays fixed
(medium impact, low likelihood within this slice). The roadmap and technical
design fix the owner/name layout, so this task keeps it. A rename yields a
second mirror at the new path; detecting, moving, or retiring the old one
belongs to reconciliation (2.2.3 and 2.3.3). Record this in the ADR rather than
keying the path by identifier without design approval.

## Progress

- [x] (2026-10-20) Renamed the clean session branch to the requested name.
- [x] (2026-10-20) Completed two Wyvern reconnaissance passes and Git manual
  research; shared source references in context pack `pk_43viskd3`.
- [x] (2026-10-20) Completed Pandalump/Wafflecat, Telefono/Dinolump, and
  Buzzy Bee/Doggylump reviews; revised commit-point, deadline, configuration
  inspection, process draining, deployment, and shared composition contracts.
- [x] (2026-10-20) Validated and committed the planning documents; pushed and
  opened draft pull request #191.
- [x] (2026-11-18) Rebased onto `main` at `df8c445` without conflicts and
  revised this plan for the build standard, relocated ADRs, the extended gate
  set, and the removal of Cranelift from scope.
- [x] (2026-12-09) Rebased onto `main` at `c7e90cb` without conflicts.
  Revised the plan for delivered 2.2.1 repository listing (identity newtypes,
  `GitHubCredential`, `UserTokenLoader`, in-process `cli` convention, and the
  `test-support` feature), ADRs 0002 to 0004, workspace `googletest` and
  `pretty_assertions`, the assertion-message and abstraction policies, and the
  telemetry collection requirement. Replaced the example-subprocess smoke test
  with an in-process `cli::run` test.
- [x] (2026-12-15) Replayed all three planning commits onto `origin/main` at
  `d2f4d59` without conflicts. Checked the toolchain schedule and serial test
  execution against the updated baseline.
- [ ] Obtain explicit plan approval.
- [ ] M1: establish contracts, identity model, and executable test seams.
- [ ] M2: implement safe initial mirror publication.
- [ ] M3: implement incremental fetch and authenticated transport.
- [ ] M4: complete end-to-end evidence and documentation; mark 2.3.1 done.

## Surprises & discoveries

The baseline has no Git clone/fetch implementation or `git2`/`gix` dependency.
`RuntimePaths` and secure directory provisioning already exist. The OAuth
implementation provides redacted `AccessToken` values and
`EncryptedGitHubTokenStore::load_token()`, so another token store is
unnecessary.

Repository listing (2.2.1, merged in `ffacb2f`) supplies more of the boundary
than this plan originally assumed. `repovec_core::repository_listing` provides
`RepositoryId`, `RepositoryOwner`, and `RepositoryName`, but they validate only
emptiness and control characters and are documented as metadata, never
filesystem paths. The mirror identity therefore cannot reuse them as path
components unchanged; it is constructed from them by applying the stricter
path-safety rules below. `repovecd` provides `GitHubCredential` (`User` holding
`AccessToken`, `Installation` holding `InstallationAccessToken`), the explicit
`PrincipalKind`, and the `repository_listing_command::UserTokenLoader` seam
with a bounded standard-input installation token reader. The mirror composition
reuses those seams rather than defining its own token loading.

ADR numbers 0002 to 0004 are now taken (shared GitHub REST traversal, MCP
transport baseline, grepai backend bridge), so the mirror ADR is `adr-0005` or
the next free number at implementation time. ADR 0004 proposes a pooled grepai
subprocess bridge, but it is gated on a spike and ships no reusable process
supervisor, so the mirror runner cannot reuse one yet. If such a supervisor
lands before M2, reassess under the abstraction policy before writing a second.

CodeGraph was requested and its skill loaded, but no CodeGraph tools were
exposed in this session, including after tool discovery. Wyvern used focused
source reads; no graph-indexing success is claimed. The pinned toolchain was
`nightly-2026-03-12` when this plan was drafted. At the 2026-12-15 baseline,
`rust-toolchain.toml` pins `nightly-2026-12-02`. Dependabot checks for updates
on Thursdays at 09:00 UTC. Read the pin again before implementation. No design
decision depends on a particular borrow-checker mode.

`make lint` runs `interrogate`, `yamllint`, `actionlint`, documentation
generation, Clippy, and Whitaker. `make typecheck` runs `cargo check` with the
gate flags. `make test` runs the Python runner tests serially to collect
coverage in one process, prepares nested builds, then runs the Rust tests and
doctests. Keep the offline Git fixture in the Rust integration suite so this
gate exercises it without the separate container provisioning targets.

Between drafting and the 2026-11-18 rebase, `main` adopted the development
build standard (pinned mold linker, `make check-build-tools`, composed gate
`RUSTFLAGS`), the estate rustfmt profile and lint tables, source-file spelling
enforcement, `rstest` 0.28, and the `docs/adrs/adr-nnnn-title-slug.md` naming
scheme. None of these changes alters the mirror design. `main` also recorded
that Cranelift is not adopted; the constraint above takes it out of scope for
this task altogether.

Between the 2026-11-18 and 2026-12-09 rebases, `main` delivered 2.2.1
repository listing and the 4.1.1 Streamable HTTP endpoint, raised `rstest` to
0.29, replaced Clippy's cognitive-complexity gate with Whitaker's macro-aware
lint at a ceiling of 9 (`dylint.toml`), made the doctest gate require doctests,
moved the `compile_time` warm-ups out of nextest's kill timers, and added a
YAML lint baseline. Developers' guide sections 9 and 10 now record the listing
and MCP adapter conventions this plan follows.

## Decision log

D1 (2026-10-20, proposed): use the installed Git CLI behind an injected runner.
Its mirror/refspec and atomic-fetch contracts avoid reimplementing Git protocol
or reference transactions. `git2` and `gix` would introduce another transport
and transaction contract without a demonstrated requirement.

D2 (2026-10-20, proposed): mirror all advertised `refs/*`, force remote-owned
updates, and prune disappeared refs, including tags. Exclude pseudorefs such as
`HEAD` from the equality contract. Clone establishes `HEAD`; fetch does not
promise to update the remote default-branch symref. Future branch discovery
supplies that information independently.

D3 (2026-10-20, proposed): validate repository identity before constructing
paths or URLs; use a private staging directory and a per-repository advisory
lock for publication/fetch. Reject suspicious existing repositories rather than
repairing arbitrary user-created Git configurations automatically.

D4 (2026-10-20, proposed): select property testing and real Git integration
rather than Verus for this slice. There is no custom ref reconciliation
algorithm: Git owns it. The only pure mapping is validated identity to two path
components. The verification section states its abstract obligations and why an
unbounded proof would not establish the filesystem/transport guarantee. If
implementation introduces a substantial pure reconciliation algorithm, return
to proof-sketch-first design and use Verus for any selected lemmas.

D5 (2026-10-20, expert-review revision): rename and Git ref transaction are
commit points. Indeterminate completion is distinct from known pre-commit
failure. The expert panel rejected rollback claims after timeout. A reusable
adapter receives a duration budget, not a construction-time deadline. Shared
composition and an example subprocess smoke test close the wiring evidence gap.
All six perspectives supported retaining the CLI and proportionate testing;
operational assurance takes precedence over a smaller runner.

D6 (2026-12-09, rebase revision, proposed): align with the delivered 2.2.1
conventions. The mirror composition accepts a `GitHubCredential`, reusing
`UserTokenLoader` for the user store and the bounded standard-input reader for
installation tokens, instead of loading `AccessToken` itself. The mirror
identity is built from `RepositoryOwner` and `RepositoryName` with stricter
path-safety validation, so a listing observation feeds synchronization without
a parallel parser. Operator command-line behaviour moves into an in-process
`git_mirror_command::cli` module, replacing D5's example-subprocess smoke test,
which developers' guide section 9.5 now forbids. The wiring evidence D5 wanted
still comes from the end-to-end harness and `cli::run` driving the same
composition the example calls.

## Outcomes & retrospective

Planning only. No runtime behaviour or completed roadmap status is claimed. The
implementor must record red/green evidence, gate logs, conformance checks, and
residual limitations here, and reconcile upstream documents before marking this
plan COMPLETE.

## Context and orientation

`crates/repovec-core/src/lib.rs` owns `RuntimePaths` and shared domain modules.
`crates/repovec-core/src/appliance/directory_layout/mod.rs` specifies directory
ownership/modes. `crates/repovecd/src/lib.rs` declares the runtime adapter
boundary. Existing examples are in `crates/repovecd/examples/`; OAuth ports are
in `crates/repovecd/src/github_device_flow/mod.rs`, while the command runner
and encrypted token loading are in `crates/repovecd/src/github_token_store/`.
Follow their injection patterns, without expanding the credential-transform
runner into a generic process framework. Repository listing lives in
`crates/repovec-core/src/repository_listing/` (port, identity newtypes, and
errors) and `crates/repovecd/src/repository_listing_command/` (credential
acquisition, `cli`, and output), with `GitHubCredential` in
`crates/repovecd/src/github_rest/credential.rs` re-exported through
`repovecd::github_repository_client`. It is a one-shot composition with no
reconciler, so `repovecd` still has no discovery caller to wire here.
`repovecd` has a `test-support` feature for exposing crate-private seams to
integration tests, and `repovec_test_helpers::capture_logs` records `tracing`
output for telemetry assertions.

Create pure mirror types under `crates/repovec-core/src/git_mirror/` and the
runtime implementation under `crates/repovecd/src/git_mirror/`. Split identity,
errors, process execution, filesystem publication, and tests by responsibility.
Keep only genuinely shared fixtures in `crates/repovec-test-helpers`; feature
fixtures stay beside mirror tests.

## Conformance basis

The 2026-12-15 baseline is `origin/main` at
`d2f4d590a3d90f1ea4ab6e0d11d7b9388b75c4aa`. Earlier baselines were `c7e90cb`
(2026-12-09), `df8c445` (2026-11-18), and `7763a99` (drafting). There is no
separate terms of reference document or mirror-specific ADR. The labels below
trace the requirements within this plan.

- C1: `docs/roadmap.md`, task 2.3.1, and
  `docs/repovec-appliance-technical-design.md`, “Worktrees and checkout
  layout”: canonical bare clone and incremental fetch → M2/M3 → real-Git ref
  comparison.
- C2: `docs/adrs/adr-0001-repovec-directory-provisioning.md` and
  `docs/users-guide.md`, directory ownership contract → M1/M2 → traversal,
  symlink, ownership, and permission tests.
- C3: technical design, “Authentication: device flow” and “Repository listing
  (2.2.1)”, and `docs/developers-guide.md`, environment access policy and
  section 9.4 credential seams → M3 → credential injection for both principal
  kinds, redaction, and child-environment tests.
- C5: `docs/developers-guide.md` section 9.5 and
  [ADR 0002](../adrs/adr-0002-shared-github-rest-traversal.md) for composition,
  in-process command-line testing, and fixture reuse → M4 → `cli::run` and
  end-to-end tests through the shared composition.
- C4: user verification and testing requirements → M1–M4 → the obligation
  evidence below and sequential milestone gates.

Read `docs/rust-testing-with-rstest-fixtures.md` for fixtures,
`docs/reliable-testing-in-rust-via-dependency-injection.md` for boundary seams,
`docs/rstest-bdd-users-guide.md` for scenario binding, and
`docs/rust-doctest-dry-guide.md` for shared executable examples. Consult
`docs/complexity-antipatterns-and-refactoring-strategies.md` before extracting
helpers. `docs/ortho-config-users-guide.md` is the configuration reference;
this task does not add configuration precedence or require adopting that
library. Follow `docs/documentation-style-guide.md` for prose and ADRs.

Load `$codegraph-mcp`, `$hexagonal-architecture`, `$rust-router`, and
`$execplans` before implementation. Rust Router's `rust-verification` guidance
informs the assurance choice. Use `$firecrawl-mcp` for unresolved external
contracts; use `$verus` if the proof escalation described below is triggered.

## Behavioural contracts and abstract specification

Let an identity be a pair `(owner, repository)`, constructed from a 2.2.1
`RepositoryOwner` and `RepositoryName` (or equivalent operator input), of
nonempty validated ASCII components, normalized to lower case for GitHub's
case-insensitive identity. Reject separators, control characters, dot/dot-dot
components, URL syntax, and anything outside an explicit allowlist. Owner uses
letters, digits, and hyphens; repository additionally permits underscore and
dot. Apply a local safety bound of 100 ASCII bytes per component, leaving room
for the storage suffix within Linux component limits. This is an appliance
input bound, not a claim to validate every GitHub account-naming rule. Preserve
a literal `.git` suffix in a repository name: the storage suffix is appended,
never stripped. `name` and `name.git` therefore map to distinct directories.

Define `P(owner, repo) = [owner, repo + ".git"]`, relative to the trusted
mirror root. Define `R` as a finite map from advertised names in `refs/*` to
object identifiers during a successful Git transfer. Hidden server refs are
outside `R`. Symbolic refs contribute their advertised object identifiers;
preserving symbolic-ref topology is not promised. A local mirror state is
Absent, Valid(identity, refs), or Invalid. Transient staging state is never a
published mirror. Local objects not reachable from refs may remain after fetch.

Preconditions: the root is private and owned by the service; the identity and
production URL are validated; the writer holds the repository lock; the
upstream offers a successful transfer; and an existing mirror has validated
bare configuration, matching origin, and the intended refspec. A successful
create publishes Valid(identity, R). A successful fetch preserves repository
identity and storage location and replaces the mirrored ref map with R.
Repeated synchronization against unchanged R preserves that ref map, although
Git may update internal metadata. No byte-for-byte or zero-I/O claim is made.

Before publication, failed creation leaves the final destination absent.
Publication is the create commit point: after rename, reporting failure or
process death cannot imply absence. For fetch, the Git ref transaction is the
commit point. A known transaction rejection leaves refs unchanged; timeout or
lost completion after that point produces an indeterminate-completion error,
not a rollback claim. Ref changes are all-or-none under `--atomic`, while
downloaded objects and maintenance metadata may remain. Retry inspects the
existing mirror under its lock and fetches again; it never deletes a valid
mirror to resolve uncertain completion. Invalid destinations are rejected
without mutation. A network changing during fetch is not a linearizable global
snapshot: equality is to the refs Git successfully negotiated, not a later
independent network query.

The representation relation maps the canonical identity to its relative
components and maps `git for-each-ref` output to the abstract ref map. It does
not equate directory existence with validity. Successful exit status alone is
insufficient to identify a previously unknown directory as a managed mirror.

Candidate semantic arguments, stated before implementation, are: validated
components cannot introduce a parent/root component; component concatenation
with a fixed suffix is injective over canonical identities; staged publication
cannot expose a failed clone; and Git's forced mirror refspec plus pruning
implements replacement of advertised refs. These are proof sketches and
boundary obligations, not claims of machine-checked theorems. The last two
necessarily depend on external filesystem/Git behaviour.

## Interfaces and dependencies

Proposed names are `RepositoryIdentity`, `MirrorOutcome::{Created, Fetched}`,
`MirrorError`, and a domain-owned `MirrorStore` trait with
`synchronize(&self, identity: &RepositoryIdentity) -> Result<MirrorOutcome, MirrorError>`.
The runtime adapter receives its root, credential context, Git executable,
runner, monotonic clock, and timeout duration at construction. Credentials are
not part of identity, outcome, path, or public diagnostic formatting. The shared
`git_mirror_command` composition owns orchestration through this port; avoid a
separate pass-through service whose only purpose is a fake-port test. The
composition acquires one `GitHubCredential` through the 2.2.1 seams
(`UserTokenLoader` or the bounded standard-input installation reader) and
constructs the concrete adapter; that adapter does not load tokens or invoke
discovery itself. Provide a fallible conversion from a `RepositorySummary`'s
owner and name to `RepositoryIdentity` so a later reconciler needs no second
parser.

Use one synchronous operation, consistent with the current blocking OAuth
adapters. Future async callers must schedule it off executor threads. A
`GitCommandRunner` seam accepts a structured command, child environment, and
deadline, and returns status plus bounded captured output. Each synchronize
call establishes a fresh ten-minute budget covering lock acquisition,
validation, and transfer; lock waiting is additionally capped at five seconds.
All subprocesses share that invocation deadline rather than resetting it. Allow
at most two seconds of termination/drain grace. Inject shorter budgets in tests
and cover adapter reuse and exhaustion across several commands. Retain at most
1 MiB stdout and 64 KiB stderr independently, continue draining both streams
after truncation, and return truncation flags. Metadata parsing fails closed on
truncated stdout. The runner owns child termination and reaping, including Git
transport descendants on timeout; use a dedicated process group and safe
`rustix` signalling. A descendant holding pipe handles cannot extend the drain
grace indefinitely. Do not expose infrastructure types through the domain port.

Use `/usr/bin/git` in production with arguments, never a shell string. Initial
creation uses `clone --mirror --no-local -- <url> <staging-path>`. Incremental
fetch uses
`--git-dir=<mirror> fetch --atomic --prune --no-write-fetch-head
origin +refs/*:refs/*`.
The plus permits non-fast-forward branch and tag updates. Disable
auto-maintenance during the bounded operation; do not add custom object pruning
or packing policy. Verify stored origin URL, bare flag, `remote.origin.mirror`,
and the single exact fetch refspec before each fetch. Reject conflicting
remotes, includes, URL rewrites, external object stores, and unexpected
repository extensions rather than executing their effects. Inspect
directory/config/object-path metadata without following symlinks first. Read
the local config explicitly with
`git config --file <config> --no-includes --null --list` in an isolated
non-repository working directory, with system/global config disabled. Allow
only the keys emitted by the managed clone and explicitly owned settings;
reject unknown keys before any repository-aware command. Check alternates and
Git-directory indirection without opening arbitrary external paths. Keep Git
template selection empty and disable automatic maintenance so managed config
stays auditable.

A production remote is constructed as `https://github.com/{owner}/{repo}.git`;
arbitrary user URLs, redirects, and credential-bearing URLs are rejected.
Authenticate using a child-only HTTP Authorization header via Git's
`--config-env` facility, encoding `x-access-token:<token>` as HTTP Basic
authentication for either principal kind. In M1, confirm from GitHub's
documentation that this username convention holds for OAuth user tokens as well
as installation tokens. If it does not, select the username from the explicit
`PrincipalKind`, never from a token prefix. Never use `-c` with the secret
value. Reset inherited HTTP headers and credential helpers, disable prompts and
redirects, retain TLS verification, and disable hooks. Clear inherited Git
configuration, tracing, askpass, proxy, and repository-location variables using
`Command::env_clear`; explicitly supply the minimal required locale, executable
search path, and isolated configuration paths. The adapter must not log the
child environment or raw Git stderr. Same-UID/root process inspection is
outside the credential confidentiality boundary.

Use existing `thiserror`, `camino`, `cap-std`, `tempfile`, and `tracing`. Add
caret requirements for `base64` and `rustix` after checking their current
compatible releases. Reuse `rstest`, `rstest-bdd`, `insta`, `proptest`,
`googletest`, and `pretty_assertions` from the workspace. Tests may inject
local file or loopback smart-HTTP transports through a test fixture boundary;
the production constructor must retain HTTPS/GitHub restrictions.

## Verification plan

V1 (identity/path): `rstest` tables and `proptest` in
`crates/repovec-core/src/git_mirror/tests.rs` exercise canonicalization,
rejection, relative component count, and injectivity modulo case. Generate
valid components directly, arbitrary invalid strings separately, and distinct
canonical pairs without heavy rejection. Include `a/b`, `..`, control bytes,
`name.git`, mixed case, and maximum accepted lengths. A mutation removing the
separator check or stripping `.git` must fail. This tests the executable
representation relation over broad inputs, without claiming an unbounded proof
of filesystem confinement.

V2 (publication and confinement): integration tests in
`crates/repovecd/tests/git_mirror.rs` create isolated real Git remotes and
private temporary roots. Exercise missing root, wrong ownership/mode where
portable, owner/repository symlinks, existing file/nonbare/wrong-origin
repositories, failed clone, retry, and two competing processes. Assert no
outside sentinel changes and no incomplete final mirror becomes visible. Inject
process failure after staging and before publication. Also inject failure after
rename and require a preserved valid mirror plus indeterminate completion. A
mutation that clones directly into the final destination must be detected. Root
ownership assumptions require a separate Linux appliance check; temporary-root
tests must not claim to prove deployment ownership.

V3 (faithful incremental fetch): use real Git to create branches, annotated and
lightweight tags, notes, divergent force updates, deletions, empty
repositories, and unchanged repeats. Compare sorted name/object-ID maps; assert
existing object-store identity survives fetch. A ref-lock conflict must leave
all refs unchanged, including any candidates for pruning, and return an error.
Omitting force or prune must fail named tests. Generate short sequences of ref
additions, updates, and removals with `proptest`, recording coverage classes
and shrunk counterexamples. Bound histories to 1–12 actions and 1–4 branches;
named tests cover empty and unchanged states independently. This is sampled
integration evidence, not an exhaustive Git proof.

V4 (authentication/process contract): fake-runner `rstest` cases inspect argv
and environment without printing secrets. A local smart-HTTP Git server checks
the header and returns authentication denial, a redirect, and interrupted pack
transfers. Real Git must clone/fetch with the synthetic credential and fail
safely when it is wrong. Inspect persisted config, tracing capture, errors, and
child arguments for raw and encoded token leakage. Exercise a hung child,
simultaneous stdout/stderr flooding, and a descendant retaining a pipe after
parent exit to verify bounded output, timeout, and reaping. Seed secret-bearing
stderr, inherited URL rewrites, repository-local HTTP overrides, config
includes, and object alternates as negative controls. Add a commit-then-hang
fake runner case: timeout must not claim unchanged refs. Use `googletest`
matchers for semantic results and `pretty_assertions` for ref-map/config
comparisons. No live token is used in automated tests.

V5 (behaviour and diagnostics): bind the following feature with `rstest-bdd` in
`crates/repovecd/tests/git_mirror_bdd.rs`, with feature text at
`crates/repovecd/tests/features/git_mirror.feature`. Use fallible fixtures and
real Git through the application port for happy-path scenarios. `insta`
snapshots cover stable, redacted `Display`/`Debug` error variants only where
both formats are exposed; no raw version-dependent Git output snapshots.

```gherkin
Feature: Maintain a bare repository mirror
  Scenario: Create a mirror for a repository
    Given an accessible repository with two branches and a tag
    And no mirror exists
    When the repository is synchronized
    Then a bare mirror exists at the canonical path
    And its advertised refs match the upstream

  Scenario: Fetch into an existing mirror
    Given a valid mirror of a repository
    And upstream has a forced branch update and a deleted tag
    When the repository is synchronized
    Then the existing mirror contains the new branch tip
    And the deleted tag is absent

  Scenario: Recover from a failed initial transfer
    Given no mirror exists
    And the upstream transfer fails
    When the repository is synchronized
    Then no final mirror is published
    And a subsequent successful synchronization can create it

  Scenario: Refuse an unrelated existing destination
    Given the canonical mirror path contains an unrelated repository
    When the repository is synchronized
    Then a typed destination error is returned
    And the unrelated repository is unchanged

  Scenario: Reject invalid credentials
    Given a repository requires authentication
    And the supplied credential is rejected
    When the repository is synchronized
    Then synchronization fails without exposing the credential
```

V1–V5 rely on Git's documented refspec/transaction semantics, normal Linux
filesystem rename and advisory-lock semantics, a private service-owned tree,
and the upstream's advertised object availability. They do not prove Git, TLS,
the kernel, or protection against malicious same-UID mutation. Witnesses include
`owner/repo` for valid identity, an empty upstream for empty state, and a
two-ref conflicting transaction for failure atomicity. Missing scenario
classes, excessive generator filtering, or surviving negative controls leave
the corresponding obligation undischarged.

Verus is not warranted for diagnostics, command construction, subprocess I/O,
or the delegated Git transaction. There is no Verus milestone in this design.
If a custom pure state/ref reconciliation kernel becomes necessary, stop and
amend this plan: specify its abstract maps and transitions, premises,
postconditions, representation relation, and candidate lemmas first. Require
substantive Verus proofs over the executable kernel (or an explicitly checked
refinement), with satisfiable premises and negative controls. Add a pinned
`make verify-mirrors` target invoking Verus and make it an explicit milestone
acceptance gate alongside `make check-fmt`, `make typecheck`, `make lint`, and
`make test`. Never use `assume`, `admit`, external proof bodies, or equivalent
shortcuts. Keep unproved theorem statements in documentation until
implementation exposes the actual verification conditions. Integration tests
remain mandatory.

## Milestones and plateaus

### M1: contracts and test seams

Record the installed Git version and verify support for `--config-env`,
`clone --mirror`, and atomic pruning fetch. Establish the offline smart-HTTP
fixture early: a Python standard-library HTTP server invokes `git http-backend`
with an isolated CGI environment and fixture repository root, validates a
synthetic Authorization header, and supplies denial/redirect/abort cases. The
fixture starts on an ephemeral loopback port and owns/reaps its children.
Python is already required by the test gate; verify `http-backend`
availability. No third-party server or live GitHub credential is required.

After approval, establish a passing baseline, then add the smallest failing
identity test before implementing validation. Add the pure identity, outcomes,
errors, port, and port-contract tests with a fake implementation. Extend
core/runtime `lib.rs` exports and Cargo dev-dependencies together. Deliver V1
and the no-I/O port contract, with `rstest`, `googletest`, `pretty_assertions`,
and `proptest`. Capture the expected red failure, green rerun, and refactor
gates. C2/C4 are advanced; clone/fetch remain absent. Commit only the coherent
green state; rollback is a normal commit revert with no persistent data
migration.

### M2: private initial publication

Start with failing V2 and creation/recovery BDD tests, then implement the
runtime runner, root validation, per-identity lock, staging clone, validation,
and publication. Use a lock outside the published `.git` directory so creating
or publishing the repository cannot replace the lock inode. Create staging
under the same owner directory and keep it private. Never unlink a lock file
while writers may hold it. Inspect the final destination again under the lock.
Publish by same-filesystem no-replace rename only after successful clone and
validation. Reject an existing destination; do not replace it. Publication is
the final fallible state-changing step: best-effort logging/cleanup cannot
convert a known successful rename into an ordinary creation failure. If
completion cannot be observed, preserve the mirror and report indeterminate
completion when possible.

Deliver C1 creation and C2 confinement evidence, including two-process races.
Authentication/fetch remain for M3; a local-transport integration fixture is
the acceptance surface for this plateau. On failure, remove only the staging
directory created by this invocation; retry under the lock. Retain crash-left
staging safely for diagnosed cleanup rather than deleting paths by a broad name
pattern. Run all milestone gates and commit.

### M3: incremental fetch and authenticated transport

Add failing V3/V4 tests and the remaining BDD scenarios before implementation.
Implement existing-mirror validation, atomic forced/pruning fetch, secret
injection, and bounded process lifetime. Typed errors distinguish invalid
identity/destination, lock contention, unavailable Git, timeout, and failed Git
operation, including indeterminate completion after a possible commit point. Do
not infer precise authentication causes from localized stderr when Git supplies
only a generic failure; retain a sanitized operation/status category. Record
canonical identity, operation phase, lock-wait duration, execution duration,
outcome, and sanitized failure category through tracing without raw stderr.
Assert those events through `repovec_test_helpers::capture_logs` and document
the operator collection path, as `AGENTS.md` now requires for new operational
telemetry. This slice needs no metric. If one is later required, use the
`metrics` crate with low-cardinality labels; never label by repository.

Deliver C1 fetch and C3 authentication evidence. A repeated call returns
Fetched even when no ref changes; it does not imply downloaded bytes. Retry
failed fetch in place; never delete/reclone a valid mirror as automatic
recovery. Gates and real-Git failure-atomicity tests must pass before commit.
Reconciler and worktree delivery remain explicitly outside the plateau.

### M4: executable workflow, documentation, and completion

Add `crates/repovecd/examples/sync_git_mirror.rs`, following
`list_github_repositories`: it supplies only the process streams and the
production `UserTokenLoader`. Put argument parsing, usage text, and exit-status
mapping in `crates/repovecd/src/git_mirror_command/cli/`, accepting explicit
owner/repo inputs and the same `--user-store` and `--installation-token-stdin`
credential modes as the listing command. Use appliance paths by default, invoke
the application port, and report a redacted result. Put the callable
composition in `crates/repovecd/src/git_mirror_command/mod.rs` with an injected
credential loader and validated transport settings, returning a status that
maps to documented exit codes; the `cli` module and end-to-end harness must
both call it. Keep test transport construction out of the production example
CLI. Keep environment access at the composition root; fixture code injects
values. Provide an end-to-end harness that executes this same wiring with
temporary paths, a fake credential loader, and the local smart-HTTP server.
Cover first clone, second fetch, restart/reopen, invalid credentials, and
failure retry. Run those lifecycle tests in process through the shared
composition. Drive `cli::run` in process to verify argument parsing,
usage/error exit status, and redacted output; do not start the example binary.
This tests persistence and transport end to end without provisioning secrets or
contacting GitHub in normal CI.

The baseline has packaging assets but no cloud-init implementation; roadmap
6.3.1 owns that later work. Document `/usr/bin/git` and its HTTPS transport as
an explicit host prerequisite, and test the typed unavailable-Git outcome. Run
the example smoke check on the target Linux environment and record its Git
version, running the example by hand rather than from the test suite. Add a
dependency note to roadmap 6.3.1 so future provisioning installs Git; do not
claim that this task provisions a complete appliance.

Update `docs/repovec-appliance-technical-design.md` and add the next available
`docs/adrs/adr-nnnn-git-mirror-synchronization.md` (`adr-0005` at the
2026-12-15 baseline, following the documentation style guide's ADR template)
for transport, publication, credentials, ref ownership, rename handling (R6),
and verification boundaries. Reference the ADR from the design and
`docs/contents.md`. Document internal interfaces in the technical design's
mirror component section, beside “Repository listing (2.2.1)”, and reuse/test
conventions in a new mirror section of `docs/developers-guide.md` modelled on
section 9. Update `docs/users-guide.md` with path, Git prerequisite,
permissions, example invocation, failure/retry behaviour, and explicitly
pending automatic reconciliation. Update the repository-layout section if
module structure changes.

Reconcile all obligations and source-document decisions, run the full gates,
and mark only roadmap item 2.3.1 checked with a `Done:` explanation. Update
this plan to COMPLETE only when evidence exists. Commit the coherent delivery
state; do not claim 2.3.2 or 2.3.3 complete.

At every milestone record: assigned C/V obligations satisfied or remaining;
continued inward dependencies; upstream assumptions still valid; no unapproved
API/dependency/trust-boundary or persistent-format change; and current trace
links. A departure is a proposed deviation requiring acceptance. No milestone
needs a compatibility shim; there is no existing mirror API or deployed mirror
metadata format to migrate.

## Concrete steps and acceptance commands

Run from the repository root on the feature branch. The focused targets below
are planned additions, not commands claimed to pass at the planning baseline.
Use `set -o pipefail` so `tee` cannot hide failures. Preserve log paths and
summaries in Progress; do not commit temporary logs.

```bash
cargo test -p repovec-core git_mirror
cargo test -p repovecd --test git_mirror
cargo test -p repovecd --test git_mirror_bdd
cargo test -p repovecd --test git_mirror_e2e
```

For each focused test, first record a missing-API compile failure or assertion
failure that specifically identifies the absent behaviour; an infrastructure
failure does not count as red evidence. After implementation require passing
assertions with no ignored new cases. Unit and behavioural tests run both
before and after each affected change.

Delegate full milestone gates to `scrutineer`, sequentially, with logs under
`/tmp/231-M<N>-<gate>.out`. Run `make build`, `make check-fmt`,
`make typecheck`, `make lint`, and `make test` after each major milestone, with
`make fmt` first if formatting changed. These targets need the pinned build
tools; run `make check-build-tools` first and `make install-build-tools` if it
reports a missing prerequisite. Documentation changes additionally require
`make markdownlint` and `make nixie`. `make markdownlint` includes spelling
generation; never edit `typos.toml` manually. Unrelated generated spelling
changes require a separate base PR under repository policy. Follow compiler
admission; do not create a private Cargo cache or bypass wrappers.

An authorized operator can later run the example against an accessible GitHub
repository, then inspect the result:

```bash
cargo run -p repovecd --example sync_git_mirror -- --user-store /etc/repovec OWNER REPO
/usr/bin/git --git-dir=/var/lib/repovec/git-mirrors/owner/repo.git rev-parse --is-bare-repository
/usr/bin/git --git-dir=/var/lib/repovec/git-mirrors/owner/repo.git for-each-ref
```

Expected observations are Created on the first call, Fetched thereafter, `true`
for the bare check, and refs matching the successful transfer. The example's
exact rendering must be documented when implemented. Normal tests must exercise
this workflow offline; live GitHub validation is optional and must never expose
a real token in logs.

## Idempotence and recovery

A stable repository identity selects one path and one lock. Concurrent callers
serialize; the second inspects the published mirror and fetches rather than
recloning. Lock contention has a bounded typed outcome rather than an unbounded
wait. A process exit releases the advisory lock; the lock file remains. Failure
before publication leaves no final repository; failure after a possible commit
point requires inspection on retry. A crash may leave private staging or newly
downloaded unreachable objects; neither is a valid published synchronization
result.

Existing invalid paths require operator diagnosis, not automatic deletion. A
valid mirror is never discarded to recover a fetch failure. Reverting code must
preserve source data and credentials. Power-loss durability of every Git object
is not promised beyond Git/filesystem guarantees; document this limit rather
than equating rename atomicity with durable storage.

## Artefacts and research notes

Official Git manuals were inspected through Firecrawl on 2026-10-20:

- [git-clone](https://git-scm.com/docs/git-clone): `--mirror` implies bare
  layout and maps all refs; `--no-local` exercises transport for local tests.
- [git-fetch](https://git-scm.com/docs/git-fetch): `--atomic` groups ref
  updates, and pruning follows the refspec, including mirrored tags.
- [git](https://git-scm.com/docs/git): `--config-env` supplies a per-command
  configuration value without putting the secret itself in argv.

The broad `git-config` extraction was incomplete. A follow-up read of Git
upstream
[HTTP configuration documentation](https://github.com/git/git/blob/master/Documentation/config/http.adoc)
confirmed empty `http.extraHeader` resets the header list,
`http.followRedirects=false` rejects redirects, and `http.sslVerify` defaults
to true. Supply these explicitly and test the real boundary. URL-specific
configuration can override generic HTTP policy, so existing mirror config
validation must reject such unowned keys before any authenticated operation.

Revision note (2026-10-20): initial draft joins repository reconnaissance,
abstract contracts, proportionate verification, and four implementation
plateaus. Implementation remains subject to explicit approval.

Revision note (2026-10-20, expert review): clarified commit points and
indeterminate completion, shared per-call budgets, bounded draining, safe
configuration inspection, and deployment/E2E prerequisites. These refine
acceptance without expanding into worktrees or reconciliation scheduling.

Revision note (2026-11-18, rebase): rebased onto `main` at `df8c445`. Updated
the conformance baseline, ADR paths, toolchain note, and gate list (adding
`make typecheck`, the build-tool prerequisites, `interrogate`, and the
`set_current_dir` prohibition). Recorded that Cranelift compatibility is out of
scope. The contracts, verification obligations, and milestones are unchanged.

Revision note (2026-12-09, rebase): rebased onto `main` at `c7e90cb`. Updated
the baseline, toolchain, dependency, and ADR-number references, and recorded
what delivered 2.2.1 repository listing now supplies. D6 aligns credential
acquisition, identity construction, and command-line testing with those
conventions, replacing the example-subprocess smoke test with an in-process
`cli::run` test. Added R6 (repository renames), C5, the assertion-message and
abstraction-policy constraints, and the telemetry collection requirement. The
mirror contracts, verification obligations V1 to V5, and milestone sequence are
otherwise unchanged.

Revision note (2026-12-15). The rebase incorporates the weekly toolchain update
schedule and the rationale for serial pytest runs. The toolchain pin, mirror
contracts, and implementation milestones remain unchanged.
