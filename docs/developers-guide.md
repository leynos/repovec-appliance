# Developers guide

This guide is for maintainers and contributors working on repovec-appliance. It
describes the repository-level build, test, lint, and continuous integration
(CI) workflow that must remain true as the project evolves.

## Spelling policy

Run `make spelling` to enforce en-GB-oxendict spelling. Every run regenerates
`typos.toml` from the live shared dictionary and the `typos.local.toml`
overlay, then uses `--scope all` to check tracked files, including source,
configuration and Markdown, subject to the exclusions configured in
`typos.local.toml`. One exclusion is the authored negative fixture
`tests/workflow_contracts/fixtures/spelling_precision_cases.json`; the contract
tests materialize those examples separately in isolated repositories, so
ordinary source and prose remain checked. Never edit generated entries by hand;
add narrow repository-specific entries to `typos.local.toml` instead. Because
the dictionary is live, `typos.toml` must never be drift checked in continuous
integration. The builder refreshes its untracked dictionary cache only when the
authoritative copy is newer, and a valid cache remains usable when the network
is unavailable. The gate also enforces the exact phrase corrections that the
token-based Typos scanner cannot represent.

`TYPOS_CONFIG_BUILDER_VERSION` in the `Makefile` pins the
`typos-config-builder` release the gate runs (currently `v0.1.3`). Raise it
together with the regenerated `typos.toml`, never on its own.

## Fetching dependencies before tests

The environment-policy lint test starts its own `cargo clippy` on a fixture
crate. Cargo resolves dependencies while it holds the package-cache lock in
`$CARGO_HOME`, so a nested `cargo` that resolves cold can wait on another
repository's build for many minutes. The fixture has no dependencies, so that
spawn sets `CARGO_NET_OFFLINE=true` and needs nothing from the network.

In CI, `ci.yml` and `coverage-main.yml` run `cargo fetch --locked` as an
unconditional step before the test and coverage steps, with no `|| true`.
`make test` has no fetch of its own: its recipe must stay one runner command,
which the workflow contracts hold. The nested-build warm-up targets it depends
on (`make prepare-nested-builds`) each run `cargo fetch --locked` before they
build `--frozen`, so the Rust tests that `make test` runs start after the fetch
(`script-test` runs first, so its Python tests run before it). Run
`cargo fetch --locked` yourself before a direct or offline `cargo` run.

The estate lint rule `nested-cargo-offline-tests` checks the CI steps and the
spawn.

## Development build standard

Development, test, lint, docs and typecheck builds use the pinned `mold` linker
and the parallel `rustc` frontend (`-Zthreads=8`). Both are the default rather
than an opt-in: `.cargo/config.toml` applies to a bare `cargo build`, and the
Make targets restate the flags for the paths that assign `RUSTFLAGS` themselves.

Cargo reads a single `rustflags` source. A matching `[target.*]` table replaces
`[build] rustflags`, and an externally assigned `RUSTFLAGS` replaces both, so
the configuration repeats every flag that must survive. The Linux-only linker
flag lives in a target table gated on `cfg(target_os = "linux")`; other
platforms keep their platform default linker. Release builds are excluded
deliberately: `make release` assigns `RUSTFLAGS` to displace the configuration
and does not need the tools.

The toolchain is the repository's own nightly from `rust-toolchain.toml`.
Install the pinned `mold` release and that toolchain with:

```sh
make install-build-tools
```

`BUILD_TOOLS_PREFIX` selects the install prefix (default `$HOME/.local`). The
Makefile puts that prefix's `bin` first on `PATH`, which is how `-fuse-ld=mold`
finds the pinned binary. Only the Make targets prepend
`$BUILD_TOOLS_PREFIX/bin`; a bare `cargo` invocation on Linux does not, so it
needs the prefix on `PATH` explicitly:

```sh
BUILD_TOOLS_PREFIX="${BUILD_TOOLS_PREFIX:-$HOME/.local}"
export PATH="$BUILD_TOOLS_PREFIX/bin:$PATH"
```

Verify an installation with `make check-build-tools`; every standard target
runs the same check before compiling and fails with the installation command
when a component is missing.

CI runs `make install-build-tools` in each job that compiles or links Rust,
after Rust setup and before the compiling step. Formatting and spelling do not
install it. The contracts for the configuration, the Make routes, the CI
placement and the installer live in `tests/workflow_contracts/`. The installer
contracts are hermetic: they drive the real script with the real checksum and
archive tools over an archive the test builds, stubbing only the download, host
detection and toolchain installation.

### Development build footprint

The Concordat `rust-dev-build-footprint` rule keeps default development builds
small. The workspace `Cargo.toml` sets `incremental = false` and `debug = 0` in
`[profile.dev]`, which the test profile inherits, and `.cargo/config.toml` sets
`[unstable] embed-metadata = false`, the native Cargo setting for dated
nightlies from 2026-07-31; read the pin from `rust-toolchain.toml`, because
stable Cargo ignores the table. The trade-off is that a debugger sees no
source-level debug information or line tables in a default development build
and every rebuild recompiles whole crates. To debug, run with
`CARGO_PROFILE_DEV_DEBUG=true`; to rebuild incrementally, set
`CARGO_INCREMENTAL=1`. The Concordat rule is the check for the three settings.

### Quoting the composed flags

The gate routes write `RUSTFLAGS="$(call shell_dquote_escape,...)"` rather than
single-quoting the value, so the composed flags stay visible to a static reader
of the recipe. The escape function covers the four characters a double-quoted
shell word treats specially (backslash, double quote, `$` and the backtick),
and the contract's property test checks that a caller's value arrives unchanged.

### Cranelift is not adopted

The estate baseline prefers Cranelift as a development default where the suite
passes under it. This repository's does not, and the exclusion is recorded with
its measurement rather than left as a policy preference.

An earlier version of this section rested on a `catch_unwind` probe and a
spawned-thread probe. Those checked the toolchain, not the product, and the
section no longer relies on them. No test in the workspace needs a panic to
unwind.

Measured on `nightly-2026-11-13` on 2026-11-13, on the same commit, with the
standard flags:

- Under LLVM, with no backend variables set,
  `cargo nextest run --workspace --all-targets --all-features --no-fail-fast`
  ran 629 tests and all passed (4 skipped).
- Under Cranelift, the same command with
  `CARGO_UNSTABLE_CODEGEN_BACKEND=true`,
  `CARGO_PROFILE_DEV_CODEGEN_BACKEND=cranelift` and
  `CARGO_PROFILE_TEST_CODEGEN_BACKEND=cranelift` does not build: the
  `github_oauth_client` test target of `repovecd` fails to link, with
  `mold: error: undefined symbol: aws_lc_0_42_0_*` from `aws-lc-rs` and
  `jsonwebtoken`. Those come in through the `oauth2-test-server` development
  dependency. The `repovecd` binary itself links under Cranelift.
- Excluding `repovecd`, the other 580 tests passed under Cranelift (4 skipped).
- The doctests passed under Cranelift.

Development builds therefore keep the LLVM backend. `.cargo/config.toml` names
no codegen backend for any profile, and
`tests/workflow_contracts/build_standard_config_test.py` refuses one. Revisit
the decision when the `repovecd` test target links under Cranelift.

## Normative references

- [Documentation contents](contents.md) if present
- [repovec-appliance technical design](repovec-appliance-technical-design.md)
- [Roadmap](roadmap.md)
- [Execution plan for 1.1.3: CI gating pipeline](execplans/1-1-3-ci-gating-pipeline.md)

## 1. Local quality gates

Before proposing a code change, run the repository gate targets:

```sh
set -o pipefail
make build 2>&1 | tee /tmp/repovec-make-build.log
set -o pipefail
make check-fmt 2>&1 | tee /tmp/repovec-make-check-fmt.log
set -o pipefail
make lint 2>&1 | tee /tmp/repovec-make-lint.log
set -o pipefail
make test 2>&1 | tee /tmp/repovec-make-test.log
set -o pipefail
make spelling 2>&1 | tee /tmp/repovec-make-spelling.log
```

When a change touches Markdown or documentation-tooling configuration, also run:

```sh
set -o pipefail
make fmt 2>&1 | tee /tmp/repovec-make-fmt.log
set -o pipefail
make markdownlint 2>&1 | tee /tmp/repovec-make-markdownlint.log
set -o pipefail
make nixie 2>&1 | tee /tmp/repovec-make-nixie.log
```

These Make targets are the source of truth for local validation and for CI. Do
not duplicate or partially reimplement them in workflow YAML.

### 1.1 Markdown tool installation

Install the local linter through Bun, using the same release bundled by the CI
action:

```sh
bun add --global --exact markdownlint-cli2@0.23.2
markdownlint-cli2 --version
```

The [pinned CI action's package manifest][markdownlint-action-package] selects
`markdownlint-cli2` 0.23.2. Its [release manifest][markdownlint-cli-package]
requires Node.js 22 or later. When updating the action pin, reconcile this
local release with the version in its package manifest.

`MDLINT` finds the executable on `PATH`, then falls back to
`$HOME/.bun/bin/markdownlint-cli2`. If another installation appears first,
verify its version or set `MDLINT="$HOME/.bun/bin/markdownlint-cli2"` when
running the Make targets. Both local and CI linting read
`.markdownlint-cli2.jsonc`. The format targets also require mdtablefix 0.6.0 or
later; CI selects its binary release 0.6.1.

Workflow contracts also run the real CLI 0.23.2 against an isolated Git
repository. Supply its executable explicitly when running those contracts, for
example `MDLINT=/absolute/path/markdownlint-cli2 make test-workflow-contracts`.
CI installs the pinned action's manifest and lock into its temporary tool
directory before running the contracts; no test downloads or installs tools.

[markdownlint-action-package]: https://github.com/DavidAnson/markdownlint-cli2-action/blob/21c1be1b93ad9ed58fa840aacc3f279cde2a72ff/package.json
[markdownlint-cli-package]: https://github.com/DavidAnson/markdownlint-cli2/blob/v0.23.2/package.json

### 1.2 Gate sequencing lives in a script, not in a recipe

A Make recipe is one shell invocation and runs without `set -e`, so its exit
status is that of its *last* command. A recipe that chains commands with `;`
reports only the last one, and a rejection from any earlier command is
discarded.

The `test` recipe used to chain the unit-test run and a conditional doctest run
this way. Measured on 2026-09-07, with one deliberately failing unit test in
the workspace, `make test` exited 0: nextest reported `1 failed`, and the
doctest step that ran afterwards supplied the recipe's zero status. The CI
`test` job would have passed with failing tests.

Guarding each command with `|| exit 1` fixes the symptom. The rule, from
[scripting standards](scripting-standards.md), fixes the cause: multi-command
gate logic does not live as shell in a recipe. It lives in a Python script with
a `uv` script block, Cyclopts parameters and Plumbum for the child processes,
and the recipe invokes it as one command.

So `make test` runs `scripts/run_rust_tests.py`, which decides whether nextest
is available, runs the gates in order, and exits at the first rejection with
the gate named and Cargo's own code propagated. Only the unit-test runner
varies. The doctest gate is unconditional and runs under its own flags on both
paths, because every condition the recipe applied to it could remove it
silently: an unreadable manifest answered "no target declares doctests", and the
`cargo test` path assumed its unit-test run covered doctests, which
`--all-targets` makes false. With the same failing test the recipe now exits 2,
reports `the unit tests gate rejected the workspace (exit code 100)`, and never
reaches the doctest gate.

A green doctest gate is not enough on its own. Cargo exits zero when it
collects no doctests at all, so a gate that asks only for a zero status cannot
tell a workspace whose examples were lost from one that documents its API. The
runner therefore reads the harness summary and rejects a run that reported no
passing doctests, naming the gate and exiting 1. Every crate that reports a
summary contributes to the count, so one empty binary cannot hide examples that
ran in another.

Because the logic is a script, it has unit tests. `make script-test` runs
`scripts/tests/test_run_rust_tests.py`, which uses `cmd-mox` to supply `cargo`
and covers a failing unit-test run, a failing doctest run, an empty doctest
collection and the all-pass case, asserting the recorded invocation sequence
rather than only the exit code. It runs as a prerequisite of `make test`, so
the runner is tested before it gates anything.

Two contracts hold the shape. `tests/workflow_contracts/makefile_gate_test.py`
fails if the `test` recipe grows a second command or stops invoking the runner,
and fails if any recipe chains two gate commands in one shell invocation without
`|| exit 1` on all but the last. A tool invoked inside an `if` condition is
exempt, because a non-zero status there is an answer rather than a rejection.
Both are mutation-proven.

### 1.3 Lint routes: interrogate, Clippy and Whitaker

`make lint` depends on `make interrogate`, which requires a docstring on every
module, class and function in the Python files under `integration-tests`,
`scripts` and `tests`. The target runs interrogate 1.7.0 through `uv tool run`
with `-vv --fail-under 100`, so it needs `uv` on the path, and it also fails on
any `MISSED` row because the rounded percentage can hide a single gap. Add a
new Python directory to `INTERROGATE_TARGETS` in the Makefile.
`tests/workflow_contracts/interrogate_gate_test.py` holds the wiring: it checks
that `lint` reaches the target, the pin and the flags, that every directory
holding Python is a target, and that a failing or `MISSED` report fails the
target.

`make lint` then delegates to two routes and runs them in order. `lint-clippy`
builds the documentation with `--cfg docsrs` and `-D warnings`, then runs
Clippy across every target and feature with warnings denied. `lint-whitaker`
runs the Whitaker Dylint suite over every workspace package.

The order is explicit because a prerequisite list is unordered under `make -j`.
The `lint` recipe therefore runs `$(MAKE) lint-clippy` and then
`$(MAKE) lint-whitaker`; each recipe line is a separate shell and Make stops at
the first rejection, so the Whitaker route cannot start before the Clippy route
has passed. Recursive make is used rather than GNU Make 4.4's `.WAIT` because
the Ubuntu 24.04 CI runners ship GNU Make 4.3.

Whitaker is a binding gate, not an optional extra. The recipe used to ask
`command -v` whether `whitaker` existed and print a skip when it did not, so an
absent suite produced the same green result as a passing one. The recipe now
invokes `scripts/run_whitaker.py` as one command. That script resolves the
executable, exits non-zero with a message naming `WHITAKER` when it is missing,
and propagates the suite's own exit status. Its behaviour is covered by
`scripts/tests/test_run_whitaker.py`.

The suite is a rolling release and is deliberately not pinned. CI installs it
through `leynos/shared-actions/.github/actions/install-whitaker` at a full
commit SHA; that action's installer default is 0.2.12, it refuses
`suite-version`, and it always passes `--no-source-fallback`. A local run on
2026-11-02 observed suite revision `nightly-2026-05-28` under
`$HOME/.local/share/whitaker/lints/`, as reported by `whitaker list`.

Whitaker also gates cognitive complexity. Clippy's `cognitive_complexity`
scores code after macro expansion, so it counts branching a macro generated,
and neither `Cargo.toml` nor `clippy.toml` enables it. Whitaker's experimental
`macro_aware_cognitive_complexity` gates it at `max_complexity = 9`,
CodeScene's ceiling. `dylint.toml` opts in with
`[whitaker] experimental = ["macro_aware_cognitive_complexity"]`. Fix a finding
by extracting named helpers, never by raising the threshold.

### 1.4 Formatting workflow

Rust formatting uses the nightly `rustfmt` selected by `rust-toolchain.toml`.
The toolchain pin supplies the formatter, so contributors do not install or
select a separate nightly. `rustfmt.toml` carries the shared estate options,
including the unstable features that require nightly, import grouping and
granularity, comment wrapping, and string formatting.

`make fmt` applies every formatter the repository uses: `cargo fmt --all`,
`mdtablefix --in-place` for Markdown tables, and `markdownlint-cli2 --fix` for
Markdown lint rules. `make check-fmt` validates only the first two, so it
checks Rust formatting and Markdown table formatting without modifying files.
Markdown lint rules are checked separately by `make markdownlint`. Run
`make check-fmt` and `make markdownlint` before proposing a change; run
`make fmt` to apply the formatting they report.

`rustfmt.toml` excludes `crates/repovec-core/tests/ui` through its `ignore`
list. A trybuild-style test asserts on the exact text of those fixtures, so
formatting them would change what the test proves.

### Nursery crate interfaces

The non-publishable crate interfaces under `crates/nursery/` are excluded from
the production Cargo workspace. Their ownership, API boundaries, and adoption
limits are documented in the [nursery crate guide](nursery-crates.md).

Changes to nursery sources use the dedicated nursery workflow. It checks
formatting, all-target compilation, Clippy with warnings denied, tests and
Rustdoc. The nursery test command includes doctests. Its separate MSRV job
checks Rust 1.85. These jobs do not replace the production workspace gates.

When adding a nursery crate, also list it under `extra-crate-dirs` in
`.github/workflows/mutation-testing.yml`. The daily mutation run cannot find
the crate otherwise, and a workflow contract test fails until it is listed.

Run the workflow commands from the repository root with
`--manifest-path crates/nursery/Cargo.toml` and `--locked`. The normal job uses
the repository nightly toolchain. Rustdoc receives `RUSTDOCFLAGS=-D warnings`.
The MSRV job uses `RUSTFLAGS=''` with Rust 1.85 because the repository Cargo
configuration contains nightly-only flags; it runs `cargo check` for all
workspace targets. The nightly commands also require the development build
tools installed by `make install-build-tools`.

## 2. GitHub Actions gate set

The repository CI workflow exposes seven stable, required job names:

- `spelling`
- `build`
- `check-fmt`
- `lint`
- `test`
- `docs-gate`
- `systemd-gate`

The first five jobs run on pull request updates, pushes to `main`, and manual
workflow dispatch.

`docs-gate` always reports a result so it can be configured as a required
check. It runs `make markdownlint` and `make nixie` only when the changed-file
set includes a documentation input. Markdown inputs use one of these extensions:

- `.md`
- `.markdown`
- `.mdx`

Documentation-tooling configuration changes also count as documentation input:

- `.markdownlint-cli2.jsonc`

When the changed-file list is unavailable, the workflow runs the documentation
gate conservatively instead of risking a skipped validation. That fallback
requires both `make markdownlint` and `make nixie`.

`make nixie` is narrower than `make markdownlint`: Mermaid validation runs only
when one of the changed Markdown files contains a Mermaid diagram, or when a
documentation-tooling configuration change or missing changed-file input
requires the conservative path. The user-visible flow is documented in
[users-guide.md](users-guide.md).

`systemd-gate` always reports a result so it can be configured as a required
check. It runs `make validate-systemd`, which builds the `repovec-ci` helper
and calls `repovec-ci systemd-gate`. That subcommand runs two validators: the
systemd-unit validator checks the service-layout contract, and the
directory-layout validator parses the checked-in `sysusers.d` and `tmpfiles.d`
assets against the same path, owner, group, and mode contract the live
pre-flight enforces. A non-zero exit from either is a fatal CI failure.

Run `make validate-systemd` locally before proposing a change to any file under
`packaging/systemd/`, `packaging/sysusers.d/`, `packaging/tmpfiles.d/`, or
`crates/repovec-core/src/appliance/systemd_units/`.

### 2.1 Workflow pins and Dependabot

Dependabot owns the upgrade of GitHub Actions and reusable workflows, including
calls into `leynos/shared-actions`. Contract tests that assert a caller's exact
commit SHA create a lockstep dependency: every time Dependabot opens a bump PR,
the test fails until a human edits the pinned constant to match. That defeats
the purpose of automated dependency updates and turns a routine bump into a
manual chore.

Contract tests may still verify the *shape* of a reusable-workflow caller. They
must not verify the specific SHA value.

- Do assert the workflow references the correct reusable workflow path.
- Do assert the ref is pinned to a full 40-character commit SHA, not a
  mutable branch such as `main` or `rolling`.
- Do assert the expected `on:` triggers, least-privilege `permissions:`, and
  the inputs the caller relies on.
- Do not hard-code the current SHA value as an expected string. Match it with
  a pattern instead.
- Do not fail a test purely because Dependabot bumped the pinned SHA.

```python
import re

SHA_RE = re.compile(r"^[0-9a-f]{40}$")


def test_uses_pinned_full_sha(caller_step):
    ref = caller_step["uses"].split("@")[-1]
    assert SHA_RE.match(ref), f"expected a 40-hex commit SHA, got {ref!r}"
```

If a workflow's behaviour genuinely depends on a feature only present from a
particular commit onwards, express that as a comment or a changelog note, not
as a test assertion on the SHA string.

### 2.2 Runner placement and job ceilings

Every `ci.yml` job runs on Ubicloud, except on a pull request from a fork,
which cannot obtain an Ubicloud runner and falls back to a GitHub-hosted one.
So does a pull request Dependabot opened: hosted minutes cost nothing on a
public repository, and Dependabot opens many pull requests, which therefore
build cold. The guard tests the pull request's author, not `github.actor`,
because the actor is whoever triggered the run, so a person pushing to a
Dependabot branch would flip the runner. Six jobs use `ubicloud-standard-2`;
`lint` uses `ubicloud-standard-4`, for the reason given under "Right-sizing
`lint`" below:

```yaml
runs-on: >-
  ${{ (github.event.pull_request.head.repo.fork
  || github.event.pull_request.user.login == 'dependabot[bot]')
  && 'ubuntu-latest' || 'ubicloud-standard-2' }}
```

The continuation line sits at the same indent as the line above it. A
more-indented continuation in a folded scalar keeps its line break, putting a
newline inside the expression. GitHub evaluates the broken value and the job
runs, so a green run is not evidence that the scalar is well formed.

`mutation-testing.yml` and `dependabot-automerge.yml` stay where they are. Both
are thin callers of reusable workflows, so this repository declares no runner
for them; scheduled and administrative lanes also keep free public-repository
minutes on GitHub-hosted runners.

`.github/actionlint.yaml` registers the Ubicloud labels with the estate's
`ubicloud-*` entry, because actionlint validates `runs-on` against GitHub's own
label set and would otherwise report every migrated lane as an unknown runner.
An entry is an exact label or ends in `*`. The contract compares the registry
against the labels in use in both directions, so a label no entry covers fails,
and so does an entry that covers no label in use; a wildcard stays in use while
any label matches it.

#### Why the lanes moved

Queueing, not execution, was the cost. Two samples from `ci.yml`, taken about
six hours apart on 2026-09-16, with the seconds each job spent waiting for a
GitHub-hosted runner beside the seconds it then ran for:

| Job          | Queue (run 1) | Run 1 | Queue (run 2) | Run 2 |
| ------------ | ------------- | ----- | ------------- | ----- |
| spelling     | 41            | 13    | 1348          | 9     |
| docs-gate    | 1094          | 42    | 1217          | 81    |
| lint         | 1117          | 215   | 1541          | 244   |
| test         | 1686          | 157   | 1009          | 169   |
| build        | 2586          | 37    | 1761          | 37    |
| check-fmt    | 2601          | 37    | 552           | 35    |
| systemd-gate | 2702          | 46    | 1687          | 35    |

*Table 1: Seconds queued and seconds run per CI job on GitHub-hosted runners,
two samples taken about six hours apart on 2026-09-16.*

Summed across the seven jobs, execution totalled 547 s and 610 s while queueing
totalled 11 827 s and 9 115 s, a wait of twenty-two and fifteen times the work.
(The sums are per job, not wall clock: the jobs queue in parallel.) Both runs
put the longest single job under four and a half minutes, which is why
`ubicloud-standard-2` is the reviewed shape and not a larger one.

#### Ceilings

Every job declares `timeout-minutes`. A per-minute runner bills until something
stops it, so GitHub's six-hour default is the expensive failure mode; a ceiling
close to the measured work is the other one, because it cancels the run at the
moment an overrun becomes interesting and discards the log that would explain
it. The values are a generous multiple of the measured maximum:

| Job          | Longest measured run | Ceiling |
| ------------ | -------------------- | ------- |
| spelling     | 13 s                 | 10 min  |
| check-fmt    | 37 s                 | 15 min  |
| build        | 37 s                 | 15 min  |
| systemd-gate | 46 s                 | 15 min  |
| docs-gate    | 81 s                 | 30 min  |
| test         | 169 s                | 25 min  |
| lint         | 244 s                | 30 min  |
| coverage     | 1,050 s (cold)       | 45 min  |

*Table 2: Longest measured run per CI job against its reviewed ceiling.*

#### Right-sizing `lint`

`lint` is the critical path. On `ubicloud-standard-2` it ran for 613 s while no
other job exceeded 325 s, and its time is work a compilation cache cannot
avoid: linking, and the analysis passes of Clippy, `cargo doc` and the Whitaker
dylint suite. sccache was healthy in that run, with 2584 compile requests, 2175
hits, 26 misses and no cache errors, so the cost is cores rather than cache.

`lint` therefore runs on `ubicloud-standard-4`. Four vCPU bills at twice the
per-minute rate, so the change pays if the work roughly halves. Measured, it
does: 613 s became 338 s, which is 0.55 of the time at twice the rate, so about
1.1 times the cost for 275 s less wall clock. The cache stayed healthy at the
larger shape, 98.73 per cent of 2584 compile requests.

No other job earns a larger shape, and `lint` has stopped earning more. At 338
s it is level with `test` at 333 s, so it is no longer the critical path on its
own and enlarging it further alone would buy almost nothing. Every other job
finishes inside two minutes.

`lint` carries the widest margin because it has an install path neither sample
exercised: it falls back to building `whitaker-installer` from crates.io when
its cache misses and `cargo binstall` is unavailable. That is a source build,
so the ceiling covers work that has not been timed here. `docs-gate` installs
Nixie and Merman with the shared `install-nixie` action when a changed Markdown
file contains a Mermaid diagram; the action downloads prebuilt, verified Merman
release assets, so it needs no source build.

The separate `nursery` and `nursery-msrv` jobs use `ubicloud-standard-2` with
the same fork and Dependabot fallback. Their initial 15-minute ceilings match
the build job. Both compile only the isolated workspace. Reassess the limits
against hosted timings as the nursery grows.

#### The contract

`tests/workflow_contracts/ci_runner_placement_test.py` holds all of the above,
and runs in the `lint` job through `make test-workflow-contracts`. It reads
every job's `runs-on` from the parsed document, so an embedded line break is a
failure rather than something only GitHub sees. It compares the guard
expression and both arms against exact strings, so a sibling field such as
`head.repo.private` cannot stand in for `head.repo.fork`, and `github.actor`
cannot stand in for the Dependabot author. It pins placement by
`(workflow, job id)` coordinate and compares the pinned set against the tree's
jobs in both directions, so a new lane cannot appear unplaced. It requires a
ceiling on every job that can select an Ubicloud label, whether or not that job
is in the pinned table. It asserts that the two reusable callers declare no
runner. Finally, it compares the actionlint registry against the labels
actually in use in both directions, because a stale entry silently permits a
runner family nobody reviewed, for whatever lane adopts it next.

The module docstring records the mutation that proves each of those, with the
failures observed rather than intended.

### 2.3 Cancelling superseded pull-request runs

A push to a pull request starts a fresh run of every job above, and the run
already in flight is answering a question about a commit nobody will merge.
Left alone it holds its runners until it finishes, so the branch pays twice for
one answer. `ci.yml` therefore declares:

```yaml
concurrency:
  group: ${{ github.workflow }}-${{ github.event.pull_request.number || github.run_id }}
  cancel-in-progress: ${{ github.event_name == 'pull_request' }}
```

When there is no pull request the group falls back to `github.run_id`, so two
pushes to `main` or two dispatches never share a group. A shared ref group
would let a third run replace a still-pending second one, and that commit would
never get CI; two trunk runs overlapping is the cheaper risk, because
compiler-cache writes are content-addressed and a cache save of an existing key
is refused harmlessly (estate rule "PR-lane concurrency fallback").

The group keys on the pull request, so one branch never cancels another's run,
and a group built from `github.run_id` alone would match no predecessor and
cancel nothing. Cancellation is conditioned on the event rather than set to a
literal `true`, so a push to `main` is never cancelled by the next merge: it is
the only check of the merged tree and the run that writes the caches pull
requests read. Each push to `main` gets its own group, so none is cancelled or
replaced. A cancelled pull-request run leaves its required checks to the newer
run on the newer head, which reports every one of them.
`dependabot-automerge.yml` runs on `pull_request_target` and merges, so it is
out of scope.

### 2.4 Coverage ownership

Coverage has two owners. Pull requests measure in `ci.yml`'s `coverage` job,
guarded to `github.event_name == 'pull_request'` because the workflow also
answers a push to `main`. The measurement feeds the pull request's own ratchet
and is neither uploaded nor published. A push to `main` runs
`coverage-main.yml`, the single publisher, which refreshes the ratchet baseline
and uploads the report to CodeScene under the `codescene` environment.

The publisher is split three ways. `coverage-upload` measures and uploads on a
GitHub-hosted runner with no compiler cache. Because a baseline saved there
would land in GitHub's store, which the Ubicloud pull-request lane cannot read,
it sets `publish-baseline: never` and hands the figure over as the
`coverage-baseline-handover` artefact. `coverage-baseline`, on
`ubicloud-standard-2`, needs it and runs `publish-coverage-baseline` on that
artefact and the same baseline path; the contract refuses a hand-over with no
unconditional receiver. `coverage-warmup`, also on Ubicloud, compiles the
pull-request lane's tests build-only (a build-only step is not a coverage lane
to the contracts), so main's Ubicloud compiler cache stays warm.

Tests that start a nested build (the `compile_time` trybuild drivers) are
warmed by `make prepare-nested-builds`, one target per binary, with no
wall-clock cap, so a cold `target` directory or a busy compile pool is spent in
a step that names itself instead of inside a timed test body or a kill timer
(#270). `make test` depends on the target and sets `NESTED_BUILDS_PREPARED`. A
coverage or direct `cargo nextest run` reaches the matching setup script in
`.config/nextest.toml`, which delegates to the same target with
`NESTED_WARMUP_INHERIT=1` (so the warm-up builds under exactly the caller's
`RUSTFLAGS`) and carries no `terminate-after`. A new test of that kind needs
its own Make target, script and selector. The delegated warm-up runs inside the
profile's 42-minute `global-timeout`, which sits below the `coverage` job's
45-minute ceiling. The coverage action's `cargo-wait-timeout` watchdog (1,800 s
by default, and neither coverage workflow overrides it) covers the whole
`cargo llvm-cov nextest` run, workspace build and delegated warm-up included,
so it is the limit that bites first. That is the remaining limit, and
`make test` is not exposed to it. The first cold coverage run measured the
warm-ups at 476 s, 428 s and 69 s (about 16 minutes, with the timed tests then
taking about a second each).

The two lanes must select the same measurement, at the same pin, or the ratchet
compares one thing with another. The contracts under `tests/workflow_contracts`
read both workflows and refuse: a pull request lane that reaches CodeScene or
its token, directly or through a called workflow; a publisher that answers
anything but a push to main, cancels itself, or binds the token outside the
upload input; a lane whose selection drifts from the publisher's; and the
`codescene` environment on any job but the uploader. Because the Dependabot
automerge workflow merges with `GITHUB_TOKEN`, its merges fire no push event
and the baseline advances only on the next ordinary push; see
[Coverage ownership](coverage-ownership.md) for that gap, the evidence limits
around the unverified secret, and the mutation proof for each clause.

### 2.5 Automated review services and their limits

CodeRabbit, Sourcery, CodeScene and Codex review pull requests here. None of
them is a required check, and each can decline to review a diff at all. The
limits below were observed on this repository during the Rust estate refresh on
2026-11-02 and 2026-11-03, quoted from the services' own messages:

- Sourcery refuses a single diff larger than 150,000 characters: "your pull
  request is larger than the review limit of 150,000 diff characters" (PR #225).
- Sourcery also holds a rolling budget of 250,000 diff characters per author
  per seven days: "you've used your own review budget of 250,000 diff
  characters for the last 7 days" (PRs #226, #227 and #231). Its message names
  when another review can be requested.
- CodeRabbit rate-limits reviews and command invocations. PR #227 carried a
  "Review limit reached" banner, and command replies on PRs #225 and #227
  reported "Review rate limited".

The consequence is that a missing review is the normal case for a busy week,
not an anomaly. #226 merged with Sourcery silent, and #227 merged with both
Sourcery and CodeRabbit silent.

**A skip is not a pass.** When a service declines, quote its message in the
pull request and say what carries the review instead. Absence of findings is
not evidence that there are none, and a green merge on a skipped review must
not be recorded as a reviewed one.

The compensating evidence is the required checks plus the deterministic local
gates: `make check-fmt`, `make lint`, `make test`, `make markdownlint`,
`make spelling` and `make test-workflow-contracts`. CodeScene's approval and
Codex's comments are read when they arrive. When they do not, a person reads
the diff for the defect classes the missing reviewer would have caught —
correctness, security, and API misuse — and that reading is recorded in the
pull request.

Two habits keep the budget usable. Keep layers under the per-PR limit; a layer
that would exceed it is split, because a diff above the limit receives no
review at all. Spend the weekly budget on layers with behaviour changes, and
accept deterministic-gate-only review for documentation and configuration
layers, which is what those layers would have got in a busy week anyway.

A bot finding is a claim, not a verdict. PR #231's CodeRabbit review asked for
a line to be wrapped to 80 columns, claiming 114 characters; the line was 79
characters and the repository's own `mdtablefix` wrap had produced it. Measure
before editing: `awk 'NR==86{print length}'` decided that one in a second, and
complying would have produced a diff that fails `make check-fmt`.

## 3. CI policy helper

### 3.1 Public API

```rust
/// Reason the documentation gate should or should not run.
pub enum DocsGateReason {
    DocumentationChanged,
    MissingChangedFiles,
    NoDocumentationChanges,
}
impl DocsGateReason { pub const fn as_str(self) -> &'static str }

/// Computed plan for the documentation gate.
pub struct DocsGatePlan { /* opaque */ }
impl DocsGatePlan {
    pub const fn should_run(&self) -> bool;
    pub const fn docs_gate_required(&self) -> bool;
    pub const fn nixie_required(&self) -> bool;
    pub const fn reason(&self) -> DocsGateReason;
    pub fn matched_files(&self) -> &[String];
    pub fn conservative_fallback_files(&self) -> &[String];
}

/// Whether a Markdown file contains a Mermaid diagram (or could not be read).
pub enum MermaidDetection { Present, Absent, Unknown }

/// Evaluates the docs-gate policy using the real file system.
pub fn evaluate_docs_gate_in<I, S>(
    root: &cap_std::fs_utf8::Dir,
    changed_files: I,
) -> DocsGatePlan
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>;

/// Evaluates the docs-gate policy with an injected Mermaid detector.
/// Use this in tests to avoid real file I/O.
pub fn evaluate_docs_gate_with<I, S, F>(
    changed_files: I,
    path_contains_mermaid: F,
) -> DocsGatePlan
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
    F: FnMut(&str) -> MermaidDetection;
```

`DocsGateReason` records why the documentation gate should run or be skipped.
`DocsGatePlan` is the computed result that the workflow consumes.
`MermaidDetection` captures whether a Markdown file contains Mermaid content or
falls back to the conservative unreadable-file path. `evaluate_docs_gate_in`
evaluates the policy with the real file system, and `evaluate_docs_gate_with`
evaluates the same policy with an injected detector.

`evaluate_docs_gate_in` uses `cap_std::fs_utf8::Dir` to read file contents.
`evaluate_docs_gate_with` accepts an injected closure, making the policy fully
testable without any file I/O.

### 3.2 `cap-std` dependency rationale

`cap-std` (with the `fs_utf8` feature) is used instead of `std::fs` because it
provides capability-safe, UTF-8-native file-system access; this makes the
file-reading boundary explicit and keeps the core policy logic
(`evaluate_docs_gate_with`) free of ambient authority, making it
straightforward to test with a stub closure.

### 3.3 The credential-lease lock primitive

`repovecd` takes its writer lease with `rustix::fs::flock` on the
capability-rooted `cap_std::fs_utf8::File` for the sibling lock file, rather
than `std::fs::File::try_lock`. `std::fs` would leave the capability-based
filesystem policy, which Whitaker's `no_std_fs_operations` lint denies, and the
lock is an advisory `flock(2)` operation on a descriptor the capability API
already owns. `rustix` is therefore a Unix-only dependency of `repovecd`; the
non-Unix build reports a typed lock failure instead of writing without
exclusion. The appliance is a Linux system service, so no other platform is
supported.

### 3.4 `repovec-ci` binary

```text
USAGE:
    repovec-ci [docs-gate] [--changed-file <path> [--changed-file <path>]...] [--help]
    repovec-ci [docs-gate] --stdin
    repovec-ci systemd-gate
```

| Subcommand / Flag       | Description                                                                                                                                     |
| ----------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| *(no subcommand)*       | Equivalent to `docs-gate`; retained for backwards compatibility.                                                                                |
| `docs-gate`             | Evaluate the documentation-gate policy and print `key=value` lines for `$GITHUB_OUTPUT`.                                                        |
| `systemd-gate`          | Validate the checked-in systemd unit files and directory-layout assets against the appliance contract; exit non-zero on any contract violation. |
| `--changed-file <path>` | (docs-gate only) Treat `<path>` as a changed file; repeatable; mutually exclusive with `--stdin`.                                               |
| `--stdin`               | (docs-gate only) Read newline-delimited changed-file paths from stdin; mutually exclusive with `--changed-file`.                                |
| `-h`, `--help`          | Print usage text and exit.                                                                                                                      |

In `docs-gate` mode the binary writes `key=value` lines to stdout for use with
`$GITHUB_OUTPUT` and is invoked by the `docs-gate` CI job. The output keys are:

- `should_run`
- `docs_gate_required`
- `nixie_required`
- `reason`
- `matched_files_count`
- `matched_files`
- `conservative_fallback_files_count`
- `conservative_fallback_files`

`systemd-gate` writes a single confirmation line to stdout on success:

```text
checked-in systemd units and directory layout satisfy the appliance contract
```

On failure it writes a human-readable error to stderr and exits with status 1.

Path normalization, documentation-input classification, and Mermaid-fence
detection live in the private `documentation_inputs` child module. Its helpers
use `pub(super)` where the `repovec-ci` parent needs them; the extraction does
not add crate-public API.

## 4. Required-check enforcement

The desired repository ruleset is versioned in
[`/.github/rulesets/main-ci-gating.json`](../.github/rulesets/main-ci-gating.json).
Apply that payload only after the workflow changes that produce the required
checks are available on the default branch.

Example application command:

```sh
gh api \
  --method POST \
  repos/leynos/repovec-appliance/rulesets \
  --input .github/rulesets/main-ci-gating.json
```

If a ruleset named `main-ci-gating` already exists, update it instead:

```sh
RULESET_ID="$(
  gh api repos/leynos/repovec-appliance/rulesets \
    --jq '.[] | select(.name == "main-ci-gating") | .id'
)"
gh api \
  --method PUT \
  "repos/leynos/repovec-appliance/rulesets/${RULESET_ID}" \
  --input .github/rulesets/main-ci-gating.json
```

Keep the workflow job names and the ruleset payload synchronized. Changing a
required job name without updating the ruleset will block merges.

## 5. Appliance module

### 5.1 Appliance module overview

`crates/repovec-core/src/appliance/` contains appliance-specific validation
helpers. Keep these helpers close to the assets they validate and avoid placing
appliance policy in unrelated core modules.

Each appliance asset gets its own submodule under `appliance/`. The submodule
owns the checked-in asset contract, any local parsing needed for that asset,
the typed validation error, and focused tests for the contract.

### 5.2 `qdrant_quadlet` validation surface

The `qdrant_quadlet` module exposes the public validation surface for the
checked-in Qdrant Podman Quadlet:

- `checked_in_qdrant_quadlet() -> &'static str` returns the repository's
  embedded Quadlet source.
- `validate_checked_in_qdrant_quadlet(...)` validates the embedded Quadlet
  asset.
- `validate_qdrant_quadlet(...)` validates caller-provided Quadlet contents
  against the same appliance contract.
- `QdrantQuadletObserver` is the telemetry boundary for validation events. Pass
  `TracingQdrantQuadletObserver` when events should be emitted through
  `tracing`.
- `QdrantQuadletError` is the typed error enum for validation failures. See
  `crates/repovec-core/src/appliance/qdrant_quadlet/error.rs` for the full
  variant list.

Keep the Qdrant contract split along the same boundary as the module Rustdoc:

- domain invariants belong in `qdrant_quadlet/mod.rs`;
- API-key contract checks belong in `qdrant_quadlet/api_key.rs`;
- appliance host bindings belong in `qdrant_quadlet/platform_bindings/`.

The domain invariants describe what Qdrant itself requires: the supported image
reference, the in-container storage target, and the REST and gRPC container
ports. The platform binding adapter describes how the appliance satisfies that
contract on the host: loopback `PublishPort=` values, the storage source path,
the SELinux relabel option, and the Podman auto-update policy. Do not add host
paths, SELinux rules, or other appliance infrastructure constants directly to
the domain validation body in `mod.rs`; route them through the adapter and keep
the module Rustdoc synchronized with the boundary.

The validation entry points make telemetry dependencies explicit:

```rust
pub fn validate_checked_in_qdrant_quadlet(
    observer: &dyn QdrantQuadletObserver,
) -> Result<(), QdrantQuadletError>;

pub fn validate_qdrant_quadlet(
    contents: &str,
    observer: &dyn QdrantQuadletObserver,
) -> Result<(), QdrantQuadletError>;
```

The validator also enforces the Qdrant API-key authentication contract. A valid
Quadlet must require and start after `repovec-qdrant-api-key.service`, expose
the Podman secret `repovec-qdrant-api-key` as `QDRANT__SERVICE__API_KEY`, and
reject any inline `Environment=QDRANT__SERVICE__API_KEY=...` value. Keep this
validation pure: it parses strings and reports policy errors, but it must not
call Podman, systemd, or the filesystem.

The provisioning assets live beside other appliance packaging inputs:

- `packaging/systemd/repovec-qdrant-api-key.service`
- `packaging/libexec/repovec-qdrant-api-key`
- `packaging/sysusers.d/repovec.conf`

The helper is host-facing packaging code. It owns filesystem, user, permission
and Podman-secret operations; `repovec-core` only validates the static contract
that those assets expose.

### 5.3 `qdrant_liveness` runtime surface

The `qdrant_liveness` module exposes the public runtime validation surface for
the local Qdrant service:

- `QdrantLivenessConfig` carries the gRPC endpoint, validated API-key material,
  and timeout. `for_appliance()` reads the fixed provisioned path internally;
  `new(...)` is the deliberate in-memory seam for tests and integration callers
  that supply validated key material.
- `check_qdrant_liveness(&config).await ->`
  `Result<QdrantLivenessReport, QdrantLivenessError>` connects to Qdrant over
  gRPC with the stored key and returns non-secret server metadata when Qdrant
  is ready.
- `QdrantLivenessError` is the typed error enum for missing key files,
  unreadable key files, invalid key material, invalid endpoints, connection
  failures, timeouts, authentication failures, and non-ready replies.

Keep this module split from `qdrant_quadlet`. `qdrant_quadlet` validates static
Quadlet text; `qdrant_liveness` performs runtime filesystem and network I/O.
The liveness policy currently requires both `health_check()` and an
authenticated, read-only `list_collections()` request because the health
endpoint alone does not prove API-key validity.

`repovec_core::appliance::daemon_startup` is the composition layer. It first
validates checked-in systemd-unit contracts, then checks the live directory
layout, and only then establishes authenticated Qdrant startup liveness. Both
daemon binaries are thin delegates to that shared process boundary. Unit tests
inject the live-layout and liveness checks so they can prove ordering, retry
policy, exit-code mapping, and structured logging without opening sockets; the
ignored Podman integration test covers the real network and authentication
boundary. Run that integration test explicitly on a host with Podman:

```sh
cargo test -p repovec-core --test qdrant_liveness_integration -- --ignored
```

### 5.4 `systemd_units` validation surface

The `systemd_units` module exposes the public validation surface for the five
checked-in units: the repovec target, the provisioning oneshot, both daemon
service files, and the grepai indexer template:

- `checked_in_repovec_target() -> &'static str` returns the embedded
  `packaging/systemd/repovec.target` source.
- `checked_in_repovecd_service() -> &'static str` returns the embedded
  `packaging/systemd/repovecd.service` source.
- `checked_in_repovec_mcpd_service() -> &'static str` returns the embedded
  `packaging/systemd/repovec-mcpd.service` source.
- `checked_in_repovec_provision_service() -> &'static str` returns the embedded
  `packaging/systemd/repovec-provision.service` source.
- `checked_in_repovec_grepai_template() -> &'static str` returns the embedded
  `packaging/systemd/repovec-grepai@.service` source.
- `CHECKED_IN_REPOVEC_PROVISION_SERVICE_PATH` names the repository path for the
  checked-in `packaging/systemd/repovec-provision.service` unit.
- `CHECKED_IN_REPOVEC_GREPAI_TEMPLATE_PATH` names the repository path for the
  checked-in `packaging/systemd/repovec-grepai@.service` template.
- `validate_checked_in_systemd_units() -> Result<(), SystemdUnitError>`
  validates the embedded unit set.
- `validate_systemd_units(target, repovecd, mcpd) -> Result<(), SystemdUnitError>`
  validates caller-provided target and daemon unit contents against the
  pre-indexer appliance contract.
- `validate_systemd_units_with_grepai_template(target, repovecd, mcpd, grepai)`
  validates caller-provided target, daemon, and grepai template contents
  against the full service-layout contract.
- `validate_and_trace_checked_in_units() -> Result<(), SystemdUnitError>`
  verifies the embedded unit set and emits a `tracing::trace!` event on
  success. It serves as the entry point daemon binaries call during startup.
- `run_startup_validation(validator) -> Result<(), i32>` runs an injected
  systemd-unit validator at a daemon startup boundary, emits structured
  `tracing::error!` diagnostics with `unit` and `error` fields on failure,
  emits a `tracing::debug!` confirmation on success, and maps validation
  failures to process exit code `1`.
- `SystemdUnitError` is the typed error enum for validation failures. See
  `crates/repovec-core/src/appliance/systemd_units/error.rs` for the full
  variant list.
- `SystemdUnitError::unit() -> &str` returns the logical systemd unit name
  associated with the validation failure. Use this field when emitting
  structured log events, so operators can identify the failing unit without
  parsing the display string.

This module validates static unit-file policy only. It must not call
`systemctl`, start processes, read `/etc/systemd/system`, or otherwise perform
runtime installation work.

Four appliance units consume provisioning: `repovecd.service`,
`repovec-mcpd.service`, `repovec-qdrant-api-key.service`, and the
`qdrant.container` Quadlet. Each declares `Requires=repovec-provision.service`,
which blocks its start if provisioning fails; `After=` alone only orders start
jobs.

Keep the three-argument `validate_systemd_units` API for callers that only need
the base target and daemon contract. New callers that need the complete
checked-in appliance layout should use
`validate_systemd_units_with_grepai_template`.

Daemon binaries call the systemd startup adapter near the start of `main()`,
before Qdrant liveness validation or other long-running work. Treat
`SystemdUnitError` as fatal at that process boundary: log `error.unit()` and
`error` as structured fields and exit non-zero, so systemd reports a failed
startup rather than running under a broken checked-in unit contract.

#### Observability

`repovec-core` uses `tracing 0.1` as its logging facade. Library crates depend
only on the facade crate. Binary crates and test harnesses choose and configure
the subscriber, such as `tracing-subscriber`, at the application boundary.

Qdrant Quadlet validation reports telemetry through `QdrantQuadletObserver`.
The validation pipeline receives the observer explicitly, making logging side
effects visible at call sites. `TracingQdrantQuadletObserver` is the production
adapter that maps observer callbacks to `tracing` events. The unit type `()`
implements `QdrantQuadletObserver` as a no-op sink for test and silent paths
that should validate without telemetry overhead.

Provisioning dependency callbacks are general:
`missing_provisioning_dependency` reports a missing required provisioning unit,
and `incorrect_provisioning_dependency` reports an incorrect dependency. Their
default implementations forward the Qdrant API-key service case to the older
`missing_api_key_provisioning_dependency` and
`incorrect_api_key_provisioning_dependency` callbacks, respectively. This keeps
existing observers source-compatible; observers can override the general
callbacks to handle other provisioning dependencies as well.

Qdrant Quadlet observer adapters follow these instrumentation conventions:

- Define a module `LOG_TARGET` constant, such as
  `repovec_core::qdrant_quadlet`, and pass it as the `target:` argument from
  the tracing observer. This keeps per-module filtering predictable with
  `RUST_LOG`.
- Emit `info!` from observer callbacks at validation entry and success
  boundaries.
- Emit `warn!` from observer callbacks for each contract-violation return
  point, with at least one structured field carrying the offending value, the
  expected value, or both.
- Emit `error!` from observer callbacks for malformed input parse failures,
  including `line_number` and redacted line-content fields.
- Redact sensitive values, including API key literals, before placing them in
  any log field.

When adding instrumentation:

- Define or reuse the module's `LOG_TARGET` constant in the tracing observer.
- Add a `QdrantQuadletObserver` callback for the validation boundary, and call
  it from the validator before returning.
- Emit at the operator-facing level in the tracing observer; do not use
  `debug!` or `trace!` for contract violations operators must act on.
- Carry structured fields instead of embedding variable values in the message
  string.
- Redact secrets before logging.
- Add a test that fails if the observer callback or tracing adapter event is
  removed.

#### Mutual exclusion in the provisioning helper

##### `LOCK_FILE`

The helper uses `/etc/repovec/repovec-qdrant-api-key.lock` as its lock file. It
opens the file on descriptor 9 with `exec 9>"${LOCK_FILE}"` and acquires an
exclusive lock via `flock 9`.  The lock file is placed in `/etc/repovec` rather
than `/var/lock` because `/etc/repovec` is a root-owned directory with mode
`0750` that is not world-writable.  This prevents unprivileged users from
substituting the lock file in a way that could interfere with the mutual
exclusion protocol.

##### Critical section boundaries

The lock is acquired after the initial `install -d -o root -g root` bootstrap
step.  That bootstrap runs unlocked so the lock file's parent directory already
exists when the helper attempts to open it.  Once held, the lock covers
`ensure_repovec_user`, the group-ownership `install -d`, secret inspection,
secret removal, key generation, and secret creation.  The lock is released via
the explicit `release_lock` helper, which calls `flock -u 9` and emits a debug
log.  Signal handlers on `EXIT`, `HUP`, `INT`, and `TERM` also call
`release_lock` before cleaning up temporary files, ensuring the lock is not
held by a signal-interrupted process for longer than necessary.

##### Fail-closed invariant

Unexpected failures from `podman secret rm` (anything other than "in use")
cause the helper to exit non-zero.  This fail-closed behaviour ensures the
caller observes a failure rather than silently proceeding with the existing
secret, which might be stale or compromised.  The "in use" case exits zero
because the existing secret remains valid and usable.

##### Debug logging

Setting `REPOVEC_DEBUG=1` causes the helper to emit debug-level log lines to
stderr via the internal `debug_log()` function.  When enabled, the helper logs
when it is waiting to acquire the lock, when it has acquired the lock, and when
it has released the lock.  `REPOVEC_DEBUG` is intended for local
troubleshooting only and must not be set in production service units.

The `debug_log()` function is internal to the provisioning helper.  It writes a
line to stderr when `REPOVEC_DEBUG=1` is set; under the systemd service, the
journal timestamps that stderr line.  It is not a public API, and callers
outside the provisioning helper must not rely on its output format.  Every lock
lifecycle event (waiting to acquire, acquired, and released) is instrumented
through this function, and its output is suppressed when `REPOVEC_DEBUG` is
unset or set to any value other than `1`.

### 5.5 Daemon startup test helpers

The `repovec-test-helpers` crate owns the shared daemon startup test harness
used by `repovec-core`, `repovecd`, and `repovec-mcpd`. It exposes a generic
`capture_logs(action)` helper that captures formatted `tracing` output in
memory for the duration of an injected closure, plus the `ensure` and
`ensure_log_line_contains` assertion primitives. On top of these, it provides
the binary-facing `assert_startup_*` wrappers that the daemon crates call.

Use the `assert_startup_*` wrappers for binary-level daemon startup tests
whenever the behaviour is the same across daemons and only the unit name
differs. Keep unit tests for `run_startup_validation()` itself in
`repovec-core`; those tests reuse `capture_logs` (via a dev-dependency on
`repovec-test-helpers`) and should assert the core adapter emits the expected
`TRACE`, `DEBUG`, and `ERROR` events, so the logging contract cannot disappear
while return-code tests still pass.

Snapshot helpers in `repovec-test-helpers` are behind its `snapshots` feature
because `insta` is only needed by daemon test targets. Daemon crates enable
that feature in `[dev-dependencies]` and commit the generated snapshots under
`crates/repovec-test-helpers/src/snapshots/`.

### 5.6 Extension pattern

To add validation for a new appliance asset:

1. Create a submodule directory under `appliance/` with `mod.rs`, `error.rs`,
   `parser.rs` if a custom parser is needed, and `tests.rs` when tests would
   otherwise make the module too large.
2. Re-export the submodule from `appliance/mod.rs`.
3. Embed the checked-in asset with `include_str!` and expose a
   `checked_in_*()` function.
4. Write `validate_*()` returning a typed error enum that implements
   `std::error::Error` and `fmt::Display`.
5. Cover all error variants in `tests.rs` using `rstest` fixtures and add BDD
   scenarios under `crates/repovec-core/tests/features/`.

### 5.7 Test patterns

The appliance validation modules use `rstest` for unit tests and `rstest-bdd`
with `rstest-bdd-macros` for behavioural tests. Unit tests should exercise each
typed error variant directly. Behavioural tests should describe the appliance
contract in feature files and keep the executable scenarios thin.

**Display and message snapshots (`insta`).** Operator-visible `fmt::Display`
strings for typed appliance errors (for example every [`QdrantQuadletError`][])
should be derived from **`validate_*` failures**, not from errors constructed
solely in tests. Mutate an embed or copy of the checked-in asset (or compose a
deliberate invalid parse input), invoke the real validator, assert the canonical
`PartialEq/Eq` typed error variant, then compare `error.to_string()` against a
committed YAML snapshot from the [`insta`][] crate (workspace-pinned under
`[workspace.dependencies]` and pulled in via `[dev-dependencies]`). Direct
literal assertions for `error.to_string()` are acceptable when committing one
snapshot file per diagnostic would exceed the active ExecPlan's file-count
tolerance. Prefer one `#[rstest]` harness with cases that enumerate
scenario-specific mutations alongside their stable snapshot labels, colocated
under the module `snapshots/` directory (see
`crates/repovec-core/src/appliance/qdrant_quadlet/`). Duplicate labels across
distinct cases remain valid whenever the reachable diagnostic matches the same
operator-facing wording (for instance two malformed `PublishPort=` inputs that
both surface `MissingGrpcPort`). Update snapshots deliberately via
`cargo insta` (or `INSTA_UPDATE=…`) when message wording changes.

[`QdrantQuadletError`]: ../crates/repovec-core/src/appliance/qdrant_quadlet/error.rs
[`insta`]: https://docs.rs/insta

Property-based tests use `proptest` (workspace dev-dependency). `proptest` is
appropriate for invariants that must hold across arbitrary inputs, as a
complement to example-based `rstest` unit tests.  When writing property tests,
`prop_assume!` filters must not be used to exclude cases that the domain code
under test must handle — filters are reserved for excluding inputs that are
structurally invalid for the strategy, not for narrowing the test's coverage of
the invariant.  See
`crates/repovec-core/src/appliance/qdrant_quadlet/tests_proptest.rs` for a
worked example.

See [rstest BDD users guide](rstest-bdd-users-guide.md) and
[Rust testing with rstest fixtures](rust-testing-with-rstest-fixtures.md) for
the project-local testing guidance.

Compile-fail fixtures for `repovec-core` belong in the single driver in
`crates/repovec-core/tests/compile_time.rs`. `trybuild` drivers in one package
share generated project state and fixture binary names, so parallel drivers can
overwrite one another's state and produce misleading results. Add new fixtures
to that driver's existing test case list.

### 5.8 `directory_layout` validation surface

The `directory_layout` module validates the checked-in assets that establish the
`repovec` system user and its private on-disk directory tree. It follows the
`systemd_units` pattern: pure, I/O-free parsing of embedded asset text with
typed errors, a bidirectional drift guard, and inline snapshots.

**Embedded assets and installed locations.** The module embeds two packaging
inputs with `include_str!` and exposes their repository and installed paths:

- `packaging/tmpfiles.d/repovec.conf` — installed to
  `/usr/lib/tmpfiles.d/repovec.conf`. Exposed via
  `checked_in_repovec_tmpfiles()`, `CHECKED_IN_REPOVEC_TMPFILES_PATH`, and
  `INSTALLED_REPOVEC_TMPFILES_PATH`.
- `packaging/sysusers.d/repovec.conf` — installed to
  `/usr/lib/sysusers.d/repovec.conf`. Exposed via
  `checked_in_repovec_sysusers()`, `CHECKED_IN_REPOVEC_SYSUSERS_PATH`, and
  `INSTALLED_REPOVEC_SYSUSERS_PATH`.

The canonical user identity is exposed as constants: `REPOVEC_USER` (`repovec`),
`REPOVEC_HOME` (`/var/lib/repovec`), and `REPOVEC_SHELL` (`/usr/sbin/nologin`).

**Validation entry points.** `validate_checked_in_directory_layout()` validates
the two embedded assets; `validate_directory_layout(tmpfiles, sysusers)`
validates caller-supplied asset text against the same contract. Both return
`Result<(), DirectoryLayoutError>`, a `thiserror`-derived typed error enum
whose variants carry a `Mode(u16)` newtype (rendered as `{:04o}`),
`Utf8PathBuf` paths, `&'static str` expected values, and an `.asset()`
discriminator for structured logging — the analogue of
`SystemdUnitError::unit()`. The `NonExplicitField` and `InvalidField` variants
are deliberately distinct: the first means the `-` placeholder was used where
SI-5 requires an explicit value, the second means the value is present but
unparsable, and the operator fix differs in each case.

**Spec-table contract.** The per-directory mode/owner/group policy is a single
spec table, `layout_contract(&RuntimePaths)`, inside `directory_layout` whose
paths come from `RuntimePaths` (including the added `qdrant_storage_root()`
accessor): the data root, `git-mirrors/`, `worktrees/`, and `.grepai/` are
`0700 repovec:repovec` (SI-1); `qdrant-storage/` is `0700 root:root` (SI-2).
The validator also checks the sysusers `u` line (SI-5 explicit fields; home
`/var/lib/repovec`, shell `/usr/sbin/nologin`) and rejects any `/etc/repovec`
entry (SI-4 single authority). `RuntimePaths` stays a pure path type — the
policy lives in the spec table, not on `RuntimePaths`.

**`repovec-provision.service` trigger.** The checked-in
`packaging/systemd/repovec-provision.service` oneshot runs `systemd-sysusers`
before `systemd-tmpfiles --create` at target start, so provisioning does not
depend on a reboot. `repovec.target` declares
`Wants=repovec-provision.service`, and the `systemd_units` validator rejects a
target without it (the negative test covers this drift case). Every consuming
unit — `repovecd.service`, `repovec-mcpd.service`,
`repovec-qdrant-api-key.service`, and the `qdrant.container` Quadlet — declares
`Requires=repovec-provision.service` alongside its ordering directive, because
`After=` alone does not cancel a dependent start job when provisioning fails.
The oneshot sets `RemainAfterExit=no`, so it returns to inactive after a
successful run. A later `systemctl restart repovec.target` runs the idempotent
provisioning commands again; an operator can also restart
`repovec-provision.service` directly. The direct restart also restarts active
consumers because they declare `Requires=repovec-provision.service`. These
provide reapply paths after an asset update or directory drift. The
`systemd_units` validator checks the ordered `ExecStart` sequence and both
rerun settings, so an active-after-exit setting or an
`[Unit] RefuseManualStop=` directive fails the gate. `RefuseManualStop=` is a
`[Unit]` directive, and the validator rejects it under `[Service]` as well so a
misplaced copy cannot mislead a reader. Details are in
`docs/repovec-appliance-technical-design.md`, "Service layout".

**Live pre-flight adapter and purity boundary.** Ownership of the real tree is
checked separately by `directory_layout::live`, which stats the on-disk
directories via `cap_std` and fails closed on any owner, group, mode, type, or
missing-dir violation. It is a distinct, explicitly I/O-bound adapter: the pure
validator parses embedded asset text only and never invokes `systemd-tmpfiles`,
`systemd-sysusers`, `useradd`, `podman`, reads `/etc/passwd`, or touches the
live filesystem. The live pre-flight is wired into
`daemon_startup::validate_daemon_startup_contracts_with_live` after
systemd-unit validation, surfaces as `DaemonStartupError::LiveLayout`, is
logged with the violating path, and maps to the startup-failure exit code
shared by `repovecd` and `repovec-mcpd`.

The expected owner ids are resolved by name rather than assumed: the uid comes
from `directory_layout::account::find_repovec_account` reading `/etc/passwd`,
and the gid from `directory_layout::group::find_group_gid` reading
`/etc/group`. Both lookups consult the database for their own account because
`systemd-tmpfiles` resolves its group column through the group database;
deriving the expected gid from the user's primary GID would reject a correctly
provisioned tree on a host where the `repovec` user and group do not share a
numeric id.

The `passwd` record is parsed in full, not just for its uid, because
`systemd-sysusers` reports an existing account as provisioned and leaves every
column untouched. A host that already carried a `repovec` entry therefore keeps
that uid, home, and shell whatever the checked-in asset declares, and
`systemd-tmpfiles` will hand the data tree to whatever account the row names.
`validate_repovec_account` therefore rejects a root uid, a home other than
`/var/lib/repovec`, and a shell other than `/usr/sbin/nologin` before any
directory is statted. The parse itself requires the full
`name:password:uid:gid:gecos:home:shell` shape, so a truncated row is treated
as absent rather than as a provisioned account.

The mode comparison is exact, not a permission mask: a directory more
restrictive than the contract is as unusable to the daemon as one that is too
permissive. The mask is `0o7777` rather than `0o777`, so the set-user-ID,
set-group-ID, and sticky bits are compared and reported too: `02700` does not
satisfy a `0700` contract, and the diagnostic renders the observed mode as
`2700` rather than `0700`.

The tokenizer rejects a line that ends inside a quoted section, matching the
`Syntax error.` that `systemd-sysusers` reports for the same input. Without
that check the scan silently absorbed the remainder of the line, so a stray
quote — for example a trailing `"` after the shell column — left the
interpreted columns intact and the malformed declaration passed the static gate.

The `sysusers.d` view also rejects columns after the optional shell field. For
persistent `tmpfiles.d` `d` entries, the cleanup age must be omitted or `-`,
and the unused argument must be omitted or `-`. This keeps time-based cleanup
from deleting repository, worktree, or Qdrant state and rejects fields that
systemd does not accept for a `d` entry.

## 6. Provisioning integration tests

The Rust workspace's unit and behavioural tests cover the helper's contract on
paper. End-to-end behaviour of the `repovec-qdrant-api-key` service — system
user creation, key-file mode and ownership, rootful Podman secret lifecycle —
is exercised by a Python-based integration harness rooted at
`integration-tests/`. The harness is opt-in: it is **not** part of `make test`
and does not run in default CI, because its lifecycle suite requires privileges
that CI runners typically do not grant.

### 6.1 Suite layout

| Suite                                         | Marker        | Runtime requirement                                                   |
| --------------------------------------------- | ------------- | --------------------------------------------------------------------- |
| `provisioning/test_qdrant_api_key_cmd_mox.py` | `cmd_mox`     | Python and the harness dependencies. No container runtime needed.     |
| `provisioning/test_qdrant_api_key.py`         | `integration` | A Docker-compatible runtime able to host privileged Podman-in-Podman. |
| `provisioning/test_directory_layout.py`       | `integration` | A container runtime able to run a Fedora image with systemd tools.    |

The `cmd_mox` suite exercises the helper's external command orchestration by
running the real shell script through a `PATH` populated with `cmd-mox` shims.
The `integration` suite runs the real helper inside a privileged Fedora
container managed by `testcontainers-python`, and uses rootful nested Podman to
validate the full secret lifecycle.

`provisioning/test_directory_layout.py` runs the checked-in `sysusers.d` and
`tmpfiles.d` assets inside the same kind of container by invoking
`systemd-sysusers` and then `systemd-tmpfiles --create` directly. That ordered
pair is the exact lifecycle `repovec-provision.service` performs, but the
container does not run systemd as PID 1 (`CMD ["sleep", "infinity"]`), so the
suite does not start the unit. It asserts the resulting `var/lib/repovec` tree:
the account exists with the documented home and nologin shell, the data tree is
`repovec:repovec`, `qdrant-storage` is `root:root`, and every mode matches the
contract. It then re-runs the pair to prove idempotence. The `/etc/repovec`
contract (`0750 root:repovec`) belongs to the `repovec-qdrant-api-key` helper
and is asserted by `provisioning/test_qdrant_api_key.py`, not by this suite.
Asserting unit *activeness* and authenticated loopback gRPC still needs a real
systemd host; those checks remain part of the manual acceptance procedure in
the 1.3.3 execplan.

### 6.2 Prerequisites

- Python 3.13 (managed by [`uv`](https://github.com/astral-sh/uv)).
- The harness dependencies, installed via `cd integration-tests && uv sync`.
  This matches the contract the `integration-test` and
  `integration-command-test` Makefile targets advertise in their skip-message
  hint, so a `uv sync` here is sufficient to satisfy their prerequisite checks.
  It brings in `pytest`, `testcontainers-python`, `cuprum`, `cmd-mox`, and the
  `docker` SDK that `testcontainers` uses to talk to the runtime.
- For the `integration` suite only: a reachable Docker API socket and the
  ability to launch privileged containers. On Linux, the canonical
  configuration is rootless Podman exposing its socket via
  `podman system service`; see `integration-tests/README.md` for the exact
  environment variables (`DOCKER_HOST`, `TESTCONTAINERS_RYUK_DISABLED`).

### 6.3 Make targets

```sh
set -o pipefail
PYTHON=$(pwd)/integration-tests/.venv/bin/python \
    make integration-command-test 2>&1 \
    | tee /tmp/repovec-integration-command-test.log
set -o pipefail
PYTHON=$(pwd)/integration-tests/.venv/bin/python \
    make integration-test 2>&1 \
    | tee /tmp/repovec-integration-test.log
```

Set `PYTHON` to the path of an interpreter whose environment has the harness
dependencies installed (typically the `uv`-managed `.venv`). Pass extra options
to pytest via `PYTEST_FLAGS`, for example
`PYTEST_FLAGS=--no-skip-on-missing-runtime` to convert any "no runtime" skips
inside the harness into hard failures — useful for CI jobs that must guarantee
the suite ran.

### 6.4 Internal harness APIs

The harness exposes a small surface intended for use by tests, not by the
appliance itself. None of these symbols ship in any wheel.

- `lib.container.ContainerSession` — argv-first wrapper around the running
  `DockerContainer`. Tests prefer
  `session.must_run("getent", "passwd", "repovec")` over hand-rolled
  `subprocess` calls, so failures surface rendered stdout/stderr/exit-code
  rather than opaque traceback fragments.
- `lib.commands.run_host` — `cuprum`-backed host-side command runner with a
  curated allowlist (`python3`, `podman`, `git`, `gh`, `coderabbit`, `sh`).
  Anything off the allowlist raises `UnknownProgramError`; that is the safety
  rail against ad hoc shell-outs leaking into test code.
- `lib.assertions` — domain-level assertion helpers (`assert_repovec_user`,
  `assert_key_file_contract`, `assert_podman_secret_exists`) that hide raw
  container shell-outs behind named predicates, so failures point at the
  contract being violated rather than the shell incantation.
- `integration_container` / `container_session` pytest fixtures — session-
  scoped privileged container plus a per-test wrapper whose `cleanup_state`
  runs both before and after every test, isolating lifecycle scenarios without
  paying for a fresh container build per case.
- `patched_helper` / `helper_env` pytest fixtures — `cmd-mox` analogue that
  copies the real helper script into `tmp_path`, rewrites `CONFIG_DIR`,
  `KEY_FILE`, and `LOCK_FILE` to point at the tmp tree, and supplies a minimal
  environment overlay (`HOME` + `LANG` only; `PATH` is sourced live from
  `os.environ` at invocation time so `cmd-mox` shims are always picked up).

`integration-tests/README.md` is the operator-level entry point for running the
suite; this section is the developer-level reference for extending it.

## 7. GitHub OAuth device-flow implementation

Device-flow authentication follows the repository's boundary rule:
`repovec-core` owns protocol policy and `repovecd` owns runtime adapters.

The pure policy module is `repovec_core::github_oauth`. Keep device-flow error
classification, poll-interval decisions, terminal errors, and redacted secret
wrappers in this module. This code must remain independent of HTTP, clocks,
sleeping, `systemd-creds`, and the filesystem.

The runtime modules live in `repovecd`:

- `github_device_flow`: application orchestration and ports for the OAuth API,
  token store, and sleeper.
- `github_oauth_client`: blocking HTTP adapter for the device-code and token
  endpoints.
- `github_token_store`: encrypted credential persistence under
  `/etc/repovec/`.

The `github_device_flow` parent owns application orchestration: it begins the
authorization, calls `poll_until_token`, and stores the completed token. Its
private `polling` child owns the polling state and loop. Only
`poll_until_token` is `pub(super)` for the parent; the polling helpers remain
private.

The `github_token_store` parent owns persistence and the `CredentialEncryptor`
and `CommandRunner` traits. Its `command_runner` child implements
`CommandRunner` for `SystemCommandRunner`, spawning each child in its own
process group so a timeout or output overflow terminates descendants that would
otherwise keep the pipes open. Its private `streams` child drives the
nonblocking standard-input, stdout, and stderr pipes from one event loop, owns
the record-derived stdout cap, and closes every pipe before returning, so no
reader or writer thread can remain blocked on a descendant's descriptor. Its
private `wait` child holds the deadline-bounded wait, process-group
termination, and reaping helpers; its private `outcome` child maps a skipped
spawn, a late-spawned child, and a normal child onto one `CommandOutput` shape.
The runner signals a process group only while the direct child is unreaped; it
also signals on stdout overflow when the direct child has already exited or
overflow surfaces during the post-exit grace wait, so a same-group descendant
that redirects both output streams cannot outlive the run. Post-exit output
draining is capped at the invocation deadline; if the deadline expires with
output still open, the runner terminates the group and reports a timeout. If it
terminates a group while standard output is still open, or a grace wait expires
with standard output still open, it reports `StdoutCapture::Incomplete` rather
than accepting an interrupted prefix as complete. The `credential_transform`
child builds the `systemd-creds` arguments and maps command output and failures
into the transform result. `SystemdCredsTransform`, its fields, and
`run_systemd_creds_file_transform` are `pub(super)` for the parent's encrypt
and decrypt implementations. The transform carries an absolute `deadline` and
an optional cancellation predicate; it checks both immediately before invoking
the command runner and passes the same absolute deadline and predicate in
`CommandInvocation`. `SystemCommandRunner` rechecks the deadline and
cancellation state before spawning and again immediately after spawning
returns; a child whose spawn returns at or after the deadline is killed and its
streams are not used, and the wait uses the original absolute deadline rather
than a fresh timeout. Termination reaps the child within its allowance or
reports `reaped = false` and hands the wait to a detached reaper thread; a
child that blocks `spawn` past the deadline can still start, and is terminated
only when spawn returns, with the same bounded reaping and possible
`reaped = false` outcome. The wait also checks expiry and cancellation before
each stream poll and after the child exit is observed, so a completion first
observed at or after the deadline is reported as a timeout and its process
group is terminated. The blocking `spawn` call cannot be preempted in safe
Rust: a worker already aborted or past its deadline at the pre-spawn check
starts no `systemd-creds`, while a spawn that blocks past the deadline is
terminated as soon as it returns. The encryptor caps the deadline at the
30-second `COMMAND_TIMEOUT`.

These helpers were extracted before their private-item Rustdoc was added, so
the documentation could stay beside each responsibility without pushing the
parent modules past the 400-line file limit. The extraction preserved the
implementation bodies, public APIs, and observable behaviour. Keep future
private-item documentation with its owning module, and expose it to a parent
only when that call requires `pub(super)` visibility.

Device-flow expiry and polling deadlines must use the `monotony`
`MonotonicClock` port over `std::time::Instant`; do not use wall-clock time
(`SystemTime`, UTC, local time, or chrono timestamps) for elapsed-time
decisions. The runtime adapter should inject the clock alongside the sleeper so
tests can drive deterministic instants without sleeping. Test clocks should use
`monotony`'s `test-util` helpers and be queued or otherwise explicitly advanced
across `now()` calls, and expiry tests should fail if production code bypasses
the injected clock by calling `Instant::now()` directly.

Do not pass GitHub access tokens on command lines or include them in formatted
diagnostics. The token-store adapter encrypts through `systemd-creds` with
`--name=repovec-github-oauth-token`, writes `github-oauth-token.cred`
atomically, and redacts known GitHub token prefixes in captured stderr. The
decrypted plaintext is a magic-prefixed, versioned JSON record holding the
access and refresh secrets, the conservative issuance time, the last recorded
observation, the advertised lifetimes, the durable status, and the credential
generation. Scopes returned by the OAuth server remain response metadata and
are not persisted. A prefixed record that fails to decode is corrupt and is
never retried as a legacy bare bearer; pre-2.1.2 bare bearers are accepted only
through the explicit legacy branch and must be validated and migrated before
release.

Use dependency injection at every network, persistence, and time boundary. Unit
tests should use `rstest` fixtures. Behavioural tests should use `rstest-bdd`
for policy scenarios. The `repovecd` example binary `device-flow-test` is the
externally observable success criterion: it starts `oauth2-test-server`,
completes a local device-flow exchange, stores the token through the
encrypted-store boundary, reloads it, and verifies the same token secret is
recovered.

### 7.1 Token lifecycle policy and proof

`repovec_core::github_oauth::lifecycle` owns the pure expiry, recovery,
publication, and rejection-report policy for stored user tokens. Its
`CredentialMetadata` predicates are the only definition of "expired": equality
with a deadline counts as expiry, an unrepresentable lifetime fails closed, and
a monotonic elapsed bound constrains use inside one process. The kernel is
independent of clocks, I/O, `serde`, and tracing; adapters supply
`TimeEvidence` and act on `LifecycleDecision`.

ADR 0010 records the surrounding decision: one serialized lifecycle operation,
credential generations, durable `Refreshing` and `NeedsDeviceFlow` retirement,
and a single credential source. Do not add another token-returning load path.

The proof inventory is:

- `verus/github_token_lifecycle.rs` is the entry point and declares
  `github_token_lifecycle_model` (decision relation and total shape),
  `github_token_lifecycle_history` (durable transitions and invariants),
  `github_token_lifecycle_trace` (events and emitted outputs),
  `github_token_lifecycle_proof` (decision, release, rejection, and checked
  arithmetic theorems), `github_token_lifecycle_mirror` (the executable branch
  mirror), `github_token_lifecycle_history_proof` (commit and persistence
  invariant preservation, retirement permanence, and rejection),
  `github_token_lifecycle_step_proof` (event invariant and output safety), and
  `github_token_lifecycle_trace_proof` (the finite-history induction).
- The proved properties include the full decision relation and its uniqueness
  (`allowed_decision_iff_spec`, `allowed_decision_is_unique`, and
  `mirror_decide` including `ConfigurationRequired`); release safety
  (`use_is_safe`); invariant initialization and preservation over applied and
  failed durable commits (`empty_store_establishes_invariant`,
  `decoded_store_establishes_invariant`, `commits_preserve_invariant`,
  `intent_preserves_generation`, and `restart_preserves_invariant`); retirement
  permanence (`retirement_is_permanent`); matching and stale rejection behaviour
  (`matching_rejection_retires`, `stale_rejection_preserves_store`, and
  `rejection_preserves_invariant`); applied-token invalidation safety
  (`invalidation_blocks_release`); the output-history contract
  (`step_preserves_invariant`, `step_outputs_safe`, `trace_safety`,
  `failed_replacement_emits_nothing`, `publication_is_one_complete_pair`, and
  `post_commit_refusal_leaves_ready_without_output`); conditional initial login
  metadata binding (`initial_login_publishes_granted_refresh_presence`), with a
  concrete empty-store refresh-grant publication witness
  (`initial_login_refresh_grant_publishes`) that names the published generation
  and pair; validation witness recording only after acceptance
  (`step_accept_validation`); current-grant provenance with consumed-grant
  tracking (`granted_current_contains`, `replacement_pair_matches`,
  `consumed_push_contains_current`, `replacement_requires_unconsumed_grant`, and
  `retired_pair_requires_new_grant`); and checked deadline arithmetic
  (`checked_deadline_refines_math`,
  `checked_deadline_rejects_oversized_duration`). `make verus` reports
  `55 verified, 0 errors`.
- The generation invariant tracks both issued (`used`) and `retired` labels.
  A replacement or invalidation requires a non-zero label absent from both
  histories, and invalidation records the previous label as retired as well as
  issued. Production rejects the zero fold (`GenerationError::Zero`). A
  collision with a previously issued 128-bit label is outside the model's
  premise; under independent uniform draws its probability per draw is at most
  `(labels issued so far) / 2^128`. The model also assumes atomic old-or-new
  persistence of a complete record after a failed write, well-formed decodable
  metadata, truthful clock adapters, exclusive store ownership, and fresh
  external grant identities: `step_grant` records any pair supplied by the
  issuer, so the model proves a grant is consumed at most once and cannot be
  reused without a later grant event, but it does not prove that the external
  issuer supplies a distinct pair for each new grant.
- The proof does not cover HTTP, TLS, cryptography, filesystem durability,
  journald delivery, or monotonic elapsed-time expiry. The model carries only
  wall-clock deadline evidence; an absent access deadline is explicitly "no
  advertised expiry", not a hidden unknown. Production also checks monotonic
  elapsed time, which can only move a permitted release to recovery. The model
  records a validation witness only on `AcceptValidation` with an `Accepted`
  result, requires a replacement pair to match the most recent observed grant
  and consumes that grant so a retired or rotated pair cannot be re-committed
  under a fresh generation without a new grant, matches the replacement
  record's refresh metadata to the newly granted pair rather than to the old
  record (so an initial login from an empty store can publish a refresh-bearing
  grant), and models a post-commit refusal that leaves a durable `Ready` record
  without a witness or output. The Rust kernel is compared directly with the
  independent relation in
  `repovec_core::github_oauth::lifecycle::model_relation_tests`, and the
  separate model over generated histories in `trace_model` applies both bounds,
  generates histories of length 0 to 128 with failed persistence, validation
  acceptance or rejection, post-commit refusal, grants with and without a
  refresh credential, and restart, and records deterministic coverage of every
  state and action, including an initial login with a refresh-bearing grant.

Run `make install-verus` once, then `make verus`. Both `make install-verus` and
`make install-z3` use `uv`; the solver environment is recreated with
`uv venv --clear --python 3.13` so a repeated install succeeds. The Verus
archive does not bundle a solver, so `make install-z3` creates the pinned
`z3-solver` 4.16.0 environment and `make verus` points `VERUS_Z3_PATH` at it.
The proof command is kept out of `make test`, `make lint`, and `make all`; run
it as its own gate and record the reported verification counts. A missing
solver or a skipped run is not a pass. The `verus` and `install-verus` recipes
validate the pinned `tools/rust-prover-tools/REF` before running, so an
unpinned source fails closed; the check is deferred to those recipes rather
than evaluated at parse time, so an unrelated target never fails because the
ref file is missing or the Makefile is invoked from another directory.
`make verus` and `make install-verus` create a `.verus/` and `.uv-tools/` cache
below the repository root; neither is tracked by Git, and a stale `.verus/`
cache can be removed with `rm -rf .verus` when a proof run reports an
inconsistent toolchain.

`crates/repovecd/examples/token-lifecycle-test.rs` is the local demonstrator
for this lifecycle. It never reaches GitHub. `--scenario workflow` drives the
real lifecycle operation, OAuth and identity HTTP adapters, and encrypted store
in one process against a scripted loopback server through login, expiry,
refresh, restart, interactive reauthentication, and final validation;
rebuilding the adapters and witnesses models each restart. The separate
process-level integration test
`crates/repovecd/tests/github_token_lifecycle_workflow.rs` spawns
`repovecd-token-lifecycle-probe`
(`crates/repovecd/src/bin/token_lifecycle_probe.rs`, built with the
`test-support` feature) once per step, so every step opens the store, takes the
lease, and runs the lifecycle operation in a fresh operating-system process
against the same loopback server and shared store. Run it with
`cargo test -p repovecd --all-features --test github_token_lifecycle_workflow`.
`--scenario journal` uses scripted in-memory adapters to emit event output for
a journal smoke test; `--scenario corrupt-recovery` preserves a corrupt record
and runs one explicit recovery login. `--scenario systemd-workflow` uses the
production system-scope `systemd-creds` encryptor and succeeds only on a host
with usable system-scope key material. The token-store tests exercise the real
`systemd-creds` boundary directly: one accepts only explicit unsupported-host
diagnostics when the host scope lacks key material, and another binds a private
credential-secret directory over `/var/lib/systemd` in a rootless
user-and-mount namespace so the same system-scope encrypt/decrypt round trip
runs on a Linux host without privileged configuration. The example is a
diagnostics demonstration, not a supported administration command, so do not
build operational tooling on it.

The example needs the development build standard (see "Development build
standard") and the pinned toolchain from `rust-toolchain.toml`; the store it
writes is a temporary directory it creates and removes. Run the journal smoke
and capture the unit's output:

```sh
systemd-run --user --unit=repovec-token-lifecycle-proof --wait \
  --working-directory="$PWD" --property=StandardError=journal \
  cargo run -p repovecd --example token-lifecycle-test -- --scenario journal
journalctl --user -u repovec-token-lifecycle-proof -o cat
```

Run the local workflow directly; it needs no daemon or journal:

```sh
cargo run -p repovecd --example token-lifecycle-test -- --scenario workflow
```

Run the corrupt-recovery scenario directly; it does not need the journal:

```sh
cargo run -p repovecd --example token-lifecycle-test -- --scenario corrupt-recovery
```

### 7.2 The lifecycle operation and its ports

`repovecd::github_token_lifecycle` is the one stored-user-credential source. Do
not add a second read path: future consumers such as discovery and the TUI call
`run_credential_lifecycle` and quote the returned generation when they report a
rejection.

- `CredentialSession` is a crate-private port over a held exclusive lease. The
  operation never acquires or releases the lease, so no write can be in flight
  after it is released. Public callers use `run_stored_credential_lifecycle` or
  `recover_stored_credential`, which wrap the held `CredentialLease` in the
  private `LeaseSession`; no public store type implements the token-bearing
  load port. `CredentialLease::record_status` exposes only the non-secret
  `StoredStatus` for inspection, and tests implement `CredentialSession` in
  memory. A public lease therefore cannot bypass lifecycle checks by loading or
  committing a `CredentialSession` directly.
- `CredentialHttp` performs one refresh or one identity request per call, each
  with the caller's step timeout. A terminal refresh rejection is an outcome; a
  transport or protocol uncertainty is `HttpError::Uncertain` and retires the
  pair, because GitHub rotates the refresh credential once an exchange
  succeeds. An identity `401` is classified as a rejection independently of
  draining its body, so a body-read failure cannot discard authenticated
  rejection evidence; a `200` whose body cannot be drained stays uncertain. A
  missing `REPOVEC_GITHUB_CLIENT_ID` is represented by the pure core as
  `LifecycleDecision::ConfigurationRequired` whenever recovery would need a
  client (an expired refreshable record or an interactive device recovery); the
  adapter maps it to `ConfigurationError::ClientNotConfigured`, leaves the
  stored record intact, and emits no retirement event, so it can be retried
  after the operator supplies the client identifier. When live validation has
  already rejected the access token and the client identifier is also missing,
  the pure core selects `LifecycleDecision::InvalidateRejected` from the
  observation's `client_configured` flag; the adapter only performs the
  selected rotation. The operation commits the preserved pair under a fresh
  `Ready` generation with its effective access lifetime set to zero before
  returning the configuration failure: other processes' witnesses for the
  rejected generation no longer authorize release, and even a later validation
  reporting acceptance cannot release the known-rejected access token. The
  refresh credential and its deadline are preserved, so a later invocation with
  the client identifier refreshes directly. If a fresh generation cannot be
  allocated, the operation retires the record with its existing generation
  instead. If the durable commit fails because storage is unavailable, the
  previous `Ready` record remains and the storage error is returned; persisting
  the invalidation is impossible until the store can be written again, which is
  the unavoidable limit of an unavailable store.
- `WallClock`, `GenerationSource`, `MonotonicClock`, `Sleeper`, and
  `Cancellation` are injected. Production adapters live beside the operation;
  tests supply fixed values.
- `WitnessRegistry` records generations this process committed or validated,
  carrying the elapsed age from issuance to the witness mark so a wall-clock
  rollback cannot shed the monotonic age bound. Losing a witness only causes
  one extra validation; it never authorizes a release. Its operations are
  fallible: a poisoned lock or other registry error returns
  `WitnessRegistryError`, which maps to `ConfigurationError::Witness`. A
  rejection report clears the witness before opening the store and acquiring
  the lease, and fails closed when that clear fails, so an unreadable registry
  can never leave a stale witness authorizing release and a store-open failure
  cannot skip the clear.

The order of checks is fixed: load, recorded clock evidence, known deadlines,
one validation for an unwitnessed usable candidate, then one refresh or one
device authorization. No step loops back, so one invocation performs at most
one refresh and one fallback login. The operation budget is 120 seconds for a
non-interactive run; an interactive run reaches device authorization through
`FlowControl::on_authorization(expires_in)` immediately after the device-code
response, which extends the deadline once by at most the advertised lifetime
capped at 15 minutes, before prompting or polling. Every HTTP request and
credential command receives the smaller of its fixed limit and the remaining
budget, while every storage open, lease acquisition, load, commit, or
corrupt-record preservation call receives an absolute deadline that is the
earlier of its fixed limit (`STORAGE_TIMEOUT` is 30 seconds for storage) and
the operation budget (`OperationBudget::step_deadline_limit`). A storage worker
checks that absolute deadline after a blocking step and before each new effect:
a file read that returns after the deadline, or a timed-out caller that has
marked the worker aborted, yields a typed timeout instead of starting a
credential command or filesystem mutation, and a command that does start
receives only the time remaining before the deadline. `CredentialSession`,
`TokenStore::store`, `CredentialEncryptor`, and the bounded storage worker all
carry this absolute deadline; `CredentialLease::record_status(timeout)` and the
test-only bounded helpers derive a deadline from a duration at the call. A step
that cannot start in at least one second returns budget-exceeded without
starting. The budget is rechecked after the durable `Refreshing` commit before
a refresh request starts; if too little budget remains, the operation sends no
request and leaves the durable `Refreshing` intent in place, so a later
invocation requires a fresh login rather than replaying the exchange.
Cancellation is checked before and after load, between steps, after a refresh
intent commit and after the refresh HTTP response, before and after device-flow
retirement and its final commit, after validation's HTTP response, and before
and after legacy migration, as well as between device-flow polls; a polling
wait runs in 250 ms slices, re-samples the remaining budget before each slice,
and aborts without finishing the interval when cancellation or expiry leaves it
unfit. A request already in flight ends at its own deadline. The composition
root creates the budget before opening the store, then bounds opening the store
root and opening the stable lock file on the storage worker within
`STORAGE_TIMEOUT` capped by the remaining budget. The non-blocking advisory
`flock(2)` runs in the caller after that open, so a timed-out lock-file open
never leaves a worker that can later acquire or hold the lock: an abandoned
worker closes its descriptor without locking. A timed store open is reported as
storage; a timed lease acquisition is reported as budget-exceeded, while an
in-flight claim from another worker is reported as busy. No lease is held after
a lease timeout. The lease's longest hold is therefore the budget plus the
bounded reap allowance of a killed credential command, except that a worker
aborted at its deadline retains its duplicated lease descriptor while it is
inside an uninterruptible filesystem mutation closure such as the complete
atomic write (temporary create, write, flush, sync, rename, cleanup, and
directory sync) or a backup rename attempt and its directory sync, and releases
it immediately after that closure returns; every preparatory storage step
before a mutation closure releases the duplicate at the deadline. An aborted
worker therefore never removes its unpublished temporary file after release
because the temporary file is created inside the retained closure, and a
process-wide pool caps how many detached storage workers can be outstanding so
repeated deadlines against a stalled filesystem cannot accumulate unbounded
threads.

Publication is checked before and after any new pair becomes durably `Ready`:
the refresh and device paths run `publication_check` (wall clock and monotonic
elapsed evidence through `decide_publication`) before committing, commit the
complete `Ready` record, then recheck cancellation, budget, and publication
freshness after persistence before marking a witness, emitting success, or
releasing the pair. A pair that expires or cancels during encryption or write
is never released or announced as successful, even though the complete new
record is durable; the record has no witness and the next invocation validates
it or applies a fresh freshness check. Device flow completes into a pending
value through `complete_device_flow_pending`; the public `complete_device_flow`
wrapper keeps the earlier pending-then-store contract for the standalone
example. A retirement event is emitted only after its durable commit succeeds,
and corrupt-record preservation renames with no-replace semantics so an
existing backup is never overwritten. Each backup rename attempt and its
directory sync run through the guard's mutation closure: the worker claims an
in-flight slot before calling `rename`, and the timeout handler records the
abort before checking that slot. A timeout before the next attempt releases the
lease and the closure refuses to rename; a timeout inside a rename retains the
lease until that rename and directory sync return, and repeated timeout checks
during the same closure also retain. No gap exists between the abort check and
a rename syscall, and every storage mutation (the complete atomic publication
sequence and each backup attempt) uses the same protocol.

The numeric budget values — `NON_INTERACTIVE_BUDGET`,
`DEVICE_FLOW_EXTENSION_LIMIT`, `MINIMUM_STEP`, `STORAGE_TIMEOUT`, the 250 ms
polling slice, and the 30-second step limits in `StepLimits::defaults()` and
`ControlBridge::step_limit()` — are operational configuration of the
application adapter, not parts of the pure policy kernel. Adjust them in
`github_token_lifecycle/budget.rs`, the operation support and device-flow
bridge, and the polling loop when operating conditions change; changing them
requires no Verus model change.

The plaintext record limit is 64 KiB; the supported ciphertext limit is its
base64 expansion plus an 8 KiB encryption-header allowance. `write_record`
rejects a larger ciphertext before writing, and `read_record` reads at most
that limit plus one sentinel byte before returning `RecordTooLarge`, so a large
corrupt file cannot cause an unbounded allocation. The command runner's stdout
cap is that ciphertext limit plus one sentinel byte.

The encrypted record is versioned, and a successful live validation migrates a
legacy bare bearer atomically. The writer lease is a stable sibling file taken
with a non-blocking advisory lock; it is created once and never deleted, and
the kernel releases it when its holder exits. Every writer — login, refresh,
recovery, and rejection reports — takes that same lease. Each storage operation
runs on a bounded worker with a duplicated lease descriptor and a lease-wide
in-flight claim: the claim refuses an overlapping call on the same lease with
`TokenStoreError::InFlight`, and a timeout while the worker is still preparing
(reading, decoding, encoding, or encrypting) aborts it and closes the duplicate
so the advisory lock is released. A complete atomic write (temporary create,
write, flush, sync, rename, cleanup, and directory sync) and each backup rename
attempt with its directory sync run inside one claimed mutation closure; a
timeout during that closure retains the duplicate so no mutation is in flight
after release. A timed-out caller whose original lease descriptor remains open
stays busy for other acquisitions until it drops that lease, and the same lease
cannot start another operation while the worker claim is held.

Lifecycle events are emitted after the corresponding durable commit:
`token_loaded`, `token_expired`, `token_rejected`, `refresh_started`,
`refresh_succeeded`, `refresh_failed`, `reauthentication_required`,
`token_stored`, `token_rejection_stale`, and `token_rejection_unrecorded`.
Events carry a stable `event` field, a bounded `reason` or `outcome`, and the
credential generation. Never add a token, device code, authorization header, or
upstream error body to an event.

The listing example reads `REPOVEC_GITHUB_CLIENT_ID` once at its composition
root, behind an item-scoped `#[expect(clippy::disallowed_methods)]`, to enable
a refresh exchange. No library code reads the environment.

## 8. Environment access policy

The workspace reads and writes no process environment variables outside a
composition root. This is a testing and throughput rule before it is a style
rule: a test that sets or removes a variable mutates state shared by every
thread in the process, which forces the suite to serialize around it and wastes
cores that the continuous-integration runner is paying for.

### 8.1 The prohibition

The root `clippy.toml` disallows seven methods, and the workspace lint table in
the root `Cargo.toml` denies `clippy::disallowed_methods`:

| Method                      | Reason reported by Clippy                                                           |
| --------------------------- | ----------------------------------------------------------------------------------- |
| `std::env::var`             | inject an environment reader                                                        |
| `std::env::var_os`          | inject an environment reader                                                        |
| `std::env::vars`            | inject an environment reader                                                        |
| `std::env::vars_os`         | inject an environment reader                                                        |
| `std::env::set_var`         | use a stub environment in tests                                                     |
| `std::env::remove_var`      | use a stub environment in tests                                                     |
| `std::env::set_current_dir` | process-wide working directory; pass the directory in or use `Command::current_dir` |

Every member crate carries `[lints] workspace = true`, so the deny reaches
every package. `make lint` runs Clippy with
`--workspace --all-targets --all-features` and `-D warnings`, so test and
benchmark code is covered as well as production code.

The same `clippy.toml` sets `allow-expect-in-tests` for assertion diagnostics,
but that exception is not recognized on an rstest `#[fixture]` function or a
shared test helper. Fixtures and helpers must return `Result` and propagate
setup failures. Where a fallible `Result`-returning test or helper must still
assert on an observable outcome, attach a justified item-scoped
`#[expect(clippy::panic_in_result_fn, reason = "...")]` to that item only; do
not use a module-scoped `#![expect(...)]` or a blanket allowance.

Process arguments are outside this policy. `std::env::args` and
`std::env::args_os` remain available at executable entry points.

Two tests in `repovec-ci` keep this from decaying, and neither compiles
anything. A third, which ran Clippy over a fixture package to prove the lint
fires, was deleted under the user's ruling of 28 November 2026 (no compile time
spent testing test infrastructure). `environment_access_policy_contract` reads
the checked-in configuration and fails if an entry, the deny, a crate's lint
inheritance, or the lint gate's scope is removed.
`environment_policy_source_scan` parses every workspace source and rejects any
that allows a protected lint, because a crate-level
`#![allow(clippy::disallowed_methods)]` disarms the policy for a whole crate
while every other gate stays green: the workspace denies
`clippy::allow_attributes`, but that lint does not fire on inner attributes.
Naming the lint is not enough to protect it, in two directions. Upwards, Clippy
places `disallowed_methods` in the `style` group, so `clippy::style`,
`clippy::all` and `warnings` are guarded too. Sideways, `clippy::restriction`
is guarded with the two `allow_attributes` lints it contains, because
suppressing those silences the guard that makes the "`expect`, never `allow`"
rule enforceable: under `#![allow(clippy::restriction)]` an outer allow of the
policy lint produces no diagnostic at all. A suppression nested in a `cfg_attr`
is followed whatever its condition, and macro token streams are walked as well
as parsed attributes, because Clippy honours an `allow` emitted from a
`macro_rules!` arm that the syntax tree never exposes. Use an item-scoped
`#[expect(...)]` at a composition root instead, which warns once the site no
longer needs it. Item-scoped is the operative word: a crate-scoped
`#![expect(...)]` is fulfilled by any single call beneath it, so it neither
reports that call nor warns that it went unfulfilled, and the scan treats it as
a suppression. Raw spellings such as `r#allow` and `clippy::r#style` are
normalized before comparison, because Clippy honours them too.

An attribute whose body is a macro metavariable is refused rather than
resolved. A `macro_rules!` arm writing `#[$attr]`, invoked as
`forward!(allow(clippy::disallowed_methods))`, silences the policy lint with no
diagnostic of any kind, and neither half is visible to a scan: `#[$attr]` does
not parse as an attribute body, and the invocation carries no `#`. Only the
shapes that could bear on the policy are refused, those whose body begins with
`$`, or with `allow`, `expect` or `cfg_attr`; `#[doc = $doc]` and
`#[derive($trait)]` are left alone. Write the lint into the attribute rather
than passing it in.

`include!` is a finding unless its target is a literal `.rs` path. It resolves
a path rather than a module, and rustc parses the target as Rust whatever its
extension, so `include!("policy.rs.txt")` brings in code the scan never reads.
A computed target, such as the `concat!(env!("OUT_DIR"), "/generated.rs")`
build-script idiom, cannot be resolved by the scan and is reported too:
generated code has to be brought under the policy deliberately rather than by
an extension nobody checks. The target is judged by its decoded value, under
the same extension comparison the scan selects files by, so `r"support.rs"` and
`"support\x2Ers"` are accepted as readily as `"support.rs"`; any spelling of
the same literal path is the same path.

The extension alone is not enough. `include!` resolves relative to the
including file and the scan walks only the source roots, so
`include!("../../outside/policy.rs")` names a `.rs` file nothing reads. A
target is accepted only when it stays inside the tree it is included from: each
component is either normal or `.`, which refuses a parent component, a root and
any prefix, and a backslash is refused outright. A relative target without `..`
cannot leave the root its including file sits under, and every `.rs` file
beneath that root is read, so membership follows without resolving it. Put
generated code under a source root and include it by a relative path, or bring
it under the policy deliberately.

That second premise needs a guard. The walk does not follow a symlink, so a
link skipped in silence would leave a target reached through it unscanned while
every gate stayed green. The walk therefore refuses a symlink under a source
root outright, naming it, rather than stepping over it. If a source tree ever
needs one, the scan has to learn to resolve targets before the link can be
allowed.

Only a `macro_rules!` transcriber is walked, never an invocation's arguments
and never a matcher, since nothing in either is necessarily written out.

Each of those routes was a place the enforcement mechanism could not see: inner
attributes are invisible to `allow_attributes`, groups to a name check,
`cfg_attr` to a line scan, macro bodies to a syntax tree. Sample-based tests
pin the routes that were found; property tests state the claim itself, that
what the scan reports is decided by the lint named and by the scope the
attribute takes and by nothing else, over generated lint names, forms, macro
nesting depths and reason strings.

The contract spans six files, to keep each inside the 400-line limit.
`environment_policy_scan/sources.rs` decides which files are read,
`environment_policy_scan/scan.rs` decides what they mean,
`environment_policy_scan/tokens.rs` recovers attributes from macro token
streams, `environment_policy_scan/workspace.rs` holds the contracts over the
repository's own sources and the scan's error paths,
`environment_policy_scan/properties.rs` holds the properties, and
`environment_policy_source_scan.rs` holds the judgements over samples. The
samples live in `crates/repovec-ci/tests/fixtures/env_policy_samples` as
`.rs.txt` files, since a `.rs` file there would be read by the workspace scan
itself and reported as an offence.

### 8.2 Choosing a seam

Pick the smallest shape that serves the boundary. A seam that is wider than its
call sites justify is as much a review finding as a direct read.

- **Pass the resolved value.** One variable read by one caller becomes a
  function parameter. The caller at the composition root resolves it; the logic
  under test never learns where the value came from. Prefer this.
- **Inject a narrow reader closure.** A small boundary that reads one
  variable from more than one place takes an
  `FnOnce(&str) -> Result<String, VarError>` (or the `OsString`-typed
  equivalent) owned by the module that needs it. The closure stays private to
  that module; it is not a general environment service.
- **Introduce an environment trait.** Only when several variables or a
  precedence ladder are read at one boundary, and enough tests need to vary
  them, does a trait earn its keep. Capture the reading as data once, at the
  boundary, rather than letting each downstream decision read the process
  independently.

### 8.3 Composition roots and subprocess environments

A direct read is permitted only at a genuine executable composition root:
`main`, or a function it calls solely to assemble the application. Annotate the
item, not the module or the crate:

```rust
#[expect(
    clippy::disallowed_methods,
    reason = "composition root: the only read of REPOVEC_CONFIG"
)]
fn configured_path() -> Option<String> {
    std::env::var("REPOVEC_CONFIG").ok()
}
```

Use `expect` rather than `allow`. The annotation warns once the site grows a
seam, so the exception list removes itself instead of rotting.

Tests never mutate the parent process environment, and no shared guard or mutex
makes that acceptable. A test that needs a child process to see a variable
builds the child's environment explicitly with `Command::env_clear`,
`Command::env`, and `Command::env_remove`. A test that needs in-process
behaviour to depend on a value passes that value through the seam.

This mirrors the policy in [`leynos/netsuke`][netsuke-adr-008], which this
repository adopted so that contributors moving between the two find the same
rule and the same diagnostics.

[netsuke-adr-008]: https://github.com/leynos/netsuke/blob/main/docs/adr-008-environment-seam-taxonomy.md

## 9. GitHub repository listing

Repository listing follows the same boundary rule as authentication:
`repovec_core::repository_listing` owns the port and the domain vocabulary,
while `repovecd` owns the HTTP adapter and the composition root. The accepted
traversal decision is recorded in
[ADR 0002](adrs/adr-0002-shared-github-rest-traversal.md).

### 9.1 Port and representation

`RepositoryListing::list_repositories` returns every observation from one
completed traversal, in request order and preserving multiplicity, or a
`RepositoryListingError`. An empty vector is success. Each error variant
carries a stable `category()` string for diagnostics and metrics; match on
that, never on message text.

`RepositorySummary` holds validated newtypes (`RepositoryId`, `RepositoryOwner`,
`RepositoryName`) plus the reported privacy and the optional default branch.
Wire identifiers are validated during conversion, and a record outside the
accepted shape fails the whole listing rather than being dropped in silence.
The adapter applies no filtering by owner type, fork state, archive state, or
privacy: that policy belongs to branch selection and reconciliation.

### 9.2 `github_rest` scope and reuse policy

`github_rest` is crate-private and owns exactly one job: a bounded, confined,
paginated GET traversal for GitHub REST listings. It is the only place that
knows GitHub pagination, and every listing endpoint goes through it.

It owns:

- profile-driven selection of the path, the fixed query, and where a page keeps
  its items;
- Link parsing with `nom-rfc8288`, selection of the single `next` target,
  confinement to the initial origin and path, and cycle detection;
- page, record, per-body byte, cumulative byte, Link-value, and
  continuation-identity budgets;
- classification of HTTP outcomes into the domain error enum.

It does not own retries, backoff, scheduling, whole-scan budgets,
authentication flows, or persistence; those belong to the caller or to a later
workstream. Do not add a trait object or a second traversal implementation for
a new endpoint. Every known consumer speaks the same protocol, so a second
implementation would duplicate the safety checks rather than share them.

Redirects stay disabled, including on an injected HTTP client: a redirect would
move a request without the confinement checks ever seeing it.

### 9.3 Adding an endpoint profile

To add a listing:

1. Add a private wire record beside the existing one, decoding only the fields
   the feature uses. Unknown fields stay tolerated because GitHub adds them
   routinely; a missing or mistyped required field fails the listing.
2. Add an `EndpointProfile` constant naming the path, the query fixed for the
   traversal (including `per_page=100`), and whether the body is a bare array
   or an envelope holding the items under a named key.
3. Convert wire records into domain records before returning them, and keep
   filtering policy out of the adapter.
4. Reuse the scripted `recording_http` server. Add wire builders and fake
   credentials to `repovec_test_helpers::repository_listing_wire` only when
   they are genuinely shared. Cover page order, continuation confinement, cycle
   detection, each budget, and status classification.
5. When an integration test must exercise a crate-private seam, extend the
   `test-support` feature's re-exports. Never widen the production API for a
   test.

### 9.4 Credential seams

`repository_listing_command::UserCredentialSource` obtains the user credential.
Production composes the lifecycle operation (`run_credential_lifecycle`) over
`EncryptedGitHubTokenStore`, `GitHubCredentialHttp`, and the device-flow
client; tests use a reversible encryptor with scripted endpoints, fake adapters
injected through `UserTokenAdapters`, or a source that fails if it is called at
all, which proves installation mode never reads the user store. The production
implementation, `EncryptedUserTokens`, lives in
`repository_listing_command::production` rather than a diagnostics example, so
the wiring has a stable home and a future `repovectl` command can reuse it.
`EncryptedUserTokens::with_adapters` receives the complete `UserTokenAdapters`
bundle — encryptor, HTTP boundary, device API, monotonic clock, wall clock,
generation source, sleeper, and cancellation source — once at construction. The
acquisition path builds no clients and reads no clock or environment itself;
`UserTokenAdapters::production` is only the production convenience that
constructs that bundle. The source acquires the exclusive lease, runs one
lifecycle invocation, and returns the token with its generation. The store
exposes no token-returning reader: every release goes through the operation's
recorded clock consistency, durable status, in-process witness, and
known-deadline checks. A legacy, retired, or expired record maps to the
credential failure with a bounded `LifecycleCategory` and a stable reason; it
is never reinterpreted as usable. The listing run records that category as its
failure slug, so the journal distinguishes `busy`, `retryable`, and
`reauthentication_required` without reading source. Credential acquisition and
traversal are separate: `run_listing` invokes the injected source through
`credential::obtain_run_credential`, then passes only the acquired credential
and endpoint to `run::traverse_listing`, a pure query with no credential
source, lease, or store-write capability. An authenticated `401` from that
traversal is reported afterwards against the generation the acquisition
returned, and the operation retires only that generation; `report_rejection`
returns a `Result<(), LifecycleCategory>` so a failed retirement is logged with
its category rather than dropped. Installation tokens arrive through the
injected `Read` stream, bounded to `MAX_INSTALLATION_TOKEN_BYTES` and validated
into `InstallationAccessToken` before the adapter is built.

Credential and listing errors carry fixed, secret-free `Display` strings. Keep
them that way: diagnostics reach an operator terminal, and a captured
diagnostic must never contain a token. `run_listing` returns a `RunStatus`
rather than an error, so one place maps every outcome to a documented exit
code. A new failure class needs a new status and code, not a free-form message.
`cli::run` returns the process exit status itself: it adds the usage text and
the rejected command line, which precede a run, and reuses the `RunStatus`
codes for everything the run reports.

### 9.5 Test commands and fixture reuse

Use focused commands during red/green cycles, then run the full sequential
gates through the documented Make targets:

```bash
cargo test -p repovec-core repository_listing
cargo test -p repovecd --test github_repository_client
cargo test -p repovecd --test github_repository_client_continuations
cargo test -p repovecd --test github_repository_client_failures
cargo test -p repovecd --test github_repository_client_limits
cargo test -p repovecd --test repository_listing_traversal
cargo test -p repovecd --test repository_listing_properties
cargo test -p repovecd --test repository_listing_bdd
cargo test -p repovecd --test repository_listing_e2e
cargo test -p repovecd --lib repository_listing_command
```

The offline evidence never reaches GitHub. `RecordingServer` binds a loopback
listener and scripts statuses, headers, and bodies. `GitHubApiEndpoint::new`
accepts a loopback origin over plain HTTP and any HTTPS origin, refusing plain
HTTP to a host that is not loopback; `GitHubApiEndpoint::github()` is the
production origin. `repository_listing_wire` holds the shared JSON builders and
fake credentials. The end-to-end fixture drives the same `run_listing`
composition the runnable example calls, so the test proves the operator-visible
path rather than a private helper.

The operator command line lives in `repository_listing_command::cli`, not in
the example. `CliRun` carries the argument vector and the process boundary, and
`cli::run` parses the arguments, prints the usage text, and maps every outcome
to its documented exit status; the example supplies only the process streams
and the production credential loader. The unit tests drive `cli::run`
in-process, so they need neither a built binary nor a child process, and a
clean target directory behaves exactly like a warm one.

Do not move command-line behaviour back into the example, and do not add a test
that starts the example binary. `cargo test --all-targets` compiles an example
only as a libtest harness — a binary that ignores the example's arguments — and
on a clean target directory it produces no runnable example at all, while a
nested `cargo build --example` inside a test pays for a full compile on every
cold run and contends for the package-cache lock and compile admission.

### 9.6 Proof-selection rationale

This boundary is a transport and representation adapter, not a pure policy
kernel. Its promises (bounded traversal, continuation confinement,
all-or-nothing results) are stated over real HTTP parsing, and protocol,
generated-traversal, and end-to-end tests exercise them there. A detached
formal model would restate the implementation instead of proving the deployed
composition. Revisit a Verus or Kani milestone only if a pure policy kernel
with nontrivial arithmetic or invariants is introduced here, such as a
reconciliation planner.

## 10. MCP daemon adapters

`repovec-mcpd` separates the MCP protocol adapter from its application ports;
[the architecture note](repovec-mcpd-architecture.md) records the module
ownership and reuse rules. The following conventions apply when changing it.

### 10.1 Ports and transport types

`application` owns `Admission`, `ToolBackend`, `Caller`, `CallContext`, and
`RequestHead`. HTTP, Tower, and Axum types stay in `server` and `transport`.
RMCP's protocol model types are the shared MCP vocabulary and may cross the
port boundary; do not add a second tool model only to translate it back.

`ToolBackend` returns `impl Future + Send` from both methods because RMCP
requires a `Send` handler future. Keep the `Send` bound when changing the port;
an `async fn` trait method alone is not enough.

The production dependency is `rmcp` with a caret requirement of `3.11.0`,
resolved to `3.12.0`, and only its `server` and
`transport-streamable-http-server` features. `axum` provides the router and
listener. RMCP's `client` and `transport-streamable-http-client-reqwest`
features are dev-dependencies for the interoperability smoke and must not be
added to the shipped dependency set.

### 10.2 Admission before the body

Admission runs as Axum middleware in front of the RMCP service, so a denial is
answered without reading the request body. The shipped `ClosedAdmission`
returns 503 for every `/mcp` method; an injected policy returns 401, 403, or
503 through its `Denial`. The middleware inserts the admitted `Caller` into the
request extensions, and RMCP forwards the HTTP request parts to the handler.

A handler request without a `Caller` must be refused as an internal error, not
served anonymously. Do not add a configuration switch that changes the shipped
policy: authentication and Origin policy arrive through their own roadmap items.

### 10.3 Test injection convention

Integration tests use the test-only `repovec-mcpd-test-support` crate. It
enables `repovec-mcpd`'s `test-support` feature and injects an admitting policy
and a `FakeBackend` into the real `serve` function on an ephemeral loopback
port. Its fallible helpers return `HarnessError`, so a test propagates a setup
or wire failure with `?` instead of the harness panicking. Requests use
`reqwest`, not RMCP's client, so a shared client-and-server defect cannot
cancel itself out. A chunked-body case writes HTTP/1.1 framing over a raw TCP
connection because `reqwest` cannot send a chunked body without another
dependency. `streamable_http_interop.rs` is the complementary smoke: RMCP's own
client completes one call in each of its `Discover` and `Initialize` lifecycles.

Prefer a `TestServer`-style harness that reports its bound address through a
readiness callback and shuts down through a oneshot channel. Assert observable
status, media type, headers, and body; use `insta` snapshots for stable wire
bodies and `rstest-bdd` for policy scenarios. Do not read the process
environment or mutate the working directory in these tests.

### 10.4 Telemetry collection

The binary installs `tracing_subscriber::fmt::init()`, which honours `RUST_LOG`
through the workspace's `env-filter` feature. Run the daemon with
`RUST_LOG=repovec_mcpd=debug` to collect the endpoint's operational events; the
default `info` level omits them. The bounded events are:

- `mcp_progress_dropped` with `has_token = false`, emitted when a backend
  reports progress for a request that supplied no progress token;
- `mcp_cancellation_propagated` with `cancelled = true` and
  `delivered = true`, emitted when client cancellation reaches the request's
  backend context; and
- `mcp_cancellation_bridge_closed` with `cancelled = true` and
  `delivered = false`, emitted when the request ended before cancellation
  fired; and
- `mcp_admission_denied` with the denial status and category.

The admission span and event map the client's method to a fixed class (`GET`,
`POST`, `DELETE`, or `OTHER`) and the path to `/mcp` or `other`; the raw method
token never enters telemetry. A failed progress delivery logs
`error_category = "progress_delivery"` without RMCP's transport error text.

`endpoint_events_report_progress_and_cancellation` exercises the progress and
propagated events through `repovec_test_helpers::capture_logs`, which installs
a TRACE-level formatting subscriber for the test's thread; `server::tests`
covers both cancellation outcomes, including the closed bridge, directly. The
test-only `repovec-mcpd-telemetry-probe` binary (built only with
`test-support`) installs the production subscriber, and
`streamable_http_telemetry_process` runs it with `RUST_LOG=repovec_mcpd=debug`
to prove an operator's collection path. Assert the event names and their
bounded fields there; do not add tool names, request identifiers, parameterized
paths, or raw error text to these events or to their span fields.

## YAML lint

`make lint` runs `make yamllint` and `make actionlint` as prerequisites.
`make yamllint` runs `yamllint --strict` over every tracked `.yml` and `.yaml`
file, reading `.yamllint.yml`, which extends the estate base
`.yamllint-estate.yml` (a verbatim copy of the estate canon; do not edit it).
The base ignores Helm chart templates (`**/charts/**/templates/`), so a tracked
file there is passed to yamllint but not checked, and a local `ignore` in
`.yamllint.yml` replaces that entry rather than adding to it. Run it from the
repository root, because yamllint resolves `extends` against the current
directory. `make actionlint` checks the GitHub Actions workflows, accepting the
runner labels in `.github/actionlint.yaml`, and runs ShellCheck over their Bash
and `sh` `run:` scripts when it is on `PATH` (it skips PowerShell steps).

Install the tools locally at the versions CI uses:
`uv tool install yamllint==1.38.0`, and the `actionlint` 1.7.12 and
`shellcheck` 0.11.0 release binaries (a package manager's builds can differ and
change what the lint reports). CI installs the same pinned versions with the
`install-yaml-lint` action of `leynos/shared-actions` before it runs
`make lint`. The `YAMLLINT` and `ACTIONLINT` variables name the commands when
they are not on `PATH`.
