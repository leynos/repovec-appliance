"""Contract tests for the mutation-testing caller workflow.

The executable logic lives in the ``leynos/shared-actions`` reusable
workflow, which carries its own unit and integration tests;
repovec-appliance's caller is declarative configuration. These tests
parse the caller with PyYAML and pin the contract it must uphold, so
drift (repointing the pin at a branch, widening permissions, or losing
the workspace-wide test configuration) fails CI on the pull request
rather than surfacing in a scheduled or manual run.

The caller must reference the correct reusable workflow at a commit
SHA; Dependabot owns the SHA value, so these tests assert the shape of
the pin (the reusable workflow path, and a 40-hex commit SHA rather
than a mutable branch or tag) without asserting which SHA is pinned.

Run via ``make test-workflow-contracts``.
"""

from __future__ import annotations

import re
from pathlib import Path

import pytest
import yaml

REPO_ROOT = Path(__file__).resolve().parents[2]
WORKFLOW_PATH = REPO_ROOT / ".github" / "workflows" / "mutation-testing.yml"

pytestmark = pytest.mark.skipif(
    not WORKFLOW_PATH.exists(),
    reason="workflow file not present in this working copy (e.g. "
    "inside mutmut's mutants/ sandbox, which does not copy .github/)",
)

#: The caller must reference this reusable workflow, pinned to a 40-hex
#: commit SHA. Dependabot owns the SHA value; do not assert which SHA.
USES_RE = re.compile(
    r"^leynos/shared-actions/\.github/workflows/mutation-cargo\.yml@[0-9a-f]{40}$"
)

#: The exact caller configuration: the cargo workspace lives under
#: crates/ (integration-tests/ is a Python harness, not a mutation
#: target), every nursery crate is a target of its own because the
#: production workspace excludes them, repovec-test-helpers is
#: dev-dependency scaffolding, and CI runs the whole workspace's tests
#: with --all-features.
EXPECTED_WITH = {
    "paths": "crates/",
    "extra-crate-dirs": ",".join(
        manifest.parent.relative_to(REPO_ROOT).as_posix()
        for manifest in sorted((REPO_ROOT / "crates/nursery").glob("*/Cargo.toml"))
    ),
    "exclude-globs": "crates/repovec-test-helpers/**",
    "extra-args": "--all-features --test-workspace=true",
    "install-mold": "true",
    "setup-commands": (
        'echo "RUSTFLAGS=-D warnings -Zthreads=8 -Clink-arg=-fuse-ld=mold" '
        '>> "$GITHUB_ENV"'
    ),
}

#: The flags the development build standard needs, restated in RUSTFLAGS
#: because setup-rust exports RUSTFLAGS, which replaces every rustflags
#: table in .cargo/config.toml.
STANDARD_FLAGS = ("-D warnings", "-Zthreads=8", "-Clink-arg=-fuse-ld=mold")


def _load() -> dict[str, object]:
    """Parse the workflow file."""
    return yaml.safe_load(WORKFLOW_PATH.read_text(encoding="utf-8"))


def _triggers(workflow: dict[str, object]) -> dict[str, object]:
    """Return the ``on:`` mapping (PyYAML parses the bare key as True)."""
    triggers = workflow.get("on", workflow.get(True))
    assert isinstance(triggers, dict), "the workflow must declare an on: mapping"
    return triggers


def _mutation_job(workflow: dict[str, object]) -> dict[str, object]:
    """Return the calling job."""
    jobs = workflow.get("jobs")
    assert isinstance(jobs, dict), "the workflow must declare a jobs mapping"
    assert jobs, "the workflow must declare at least one job"
    assert "mutation" in jobs, (
        f"expected a job named 'mutation', found {sorted(jobs)}"
    )
    return jobs["mutation"]


def test_uses_reference_is_pinned_to_a_commit_sha() -> None:
    """The job must call the shared workflow pinned to a commit SHA.

    The exact SHA is Dependabot's to bump; this only asserts the shape:
    the correct reusable-workflow path, pinned to a 40-hex commit SHA
    rather than a mutable branch or tag such as ``main`` or ``rolling``.
    """
    uses = _mutation_job(_load()).get("uses")
    assert uses is not None, "jobs.mutation.uses is missing"
    assert USES_RE.match(uses), (
        f"jobs.mutation.uses must reference mutation-cargo.yml pinned to a "
        f"40-hex commit SHA, got {uses!r}"
    )


def test_job_permissions_are_exactly_least_privilege() -> None:
    """The job grants contents: read and id-token: write, nothing broader."""
    permissions = _mutation_job(_load()).get("permissions")
    assert permissions == {"contents": "read", "id-token": "write"}, (
        "jobs.mutation.permissions must be exactly "
        f"{{'contents': 'read', 'id-token': 'write'}}, got {permissions!r}"
    )


def test_workflow_default_permissions_are_empty() -> None:
    """The workflow-level default token scope is empty."""
    workflow = _load()
    assert workflow.get("permissions") == {}, (
        f"top-level permissions must be an empty mapping, got "
        f"{workflow.get('permissions')!r}"
    )


def test_concurrency_serializes_per_ref_without_cancelling() -> None:
    """Runs queue per ref instead of cancelling one another."""
    concurrency = _load().get("concurrency")
    assert isinstance(concurrency, dict), "the workflow must declare concurrency"
    assert concurrency.get("group") == "mutation-testing-${{ github.ref }}", (
        f"concurrency.group must key on the triggering ref, got "
        f"{concurrency.get('group')!r}"
    )
    assert concurrency.get("cancel-in-progress") is False, (
        f"concurrency.cancel-in-progress must be false, got "
        f"{concurrency.get('cancel-in-progress')!r}"
    )


def test_triggers_keep_schedule_and_plain_dispatch() -> None:
    """The daily schedule stays; dispatch has no legacy branch input."""
    triggers = _triggers(_load())
    schedule = triggers.get("schedule")
    assert schedule == [{"cron": "5 11 * * *"}], (
        f"on.schedule must be the daily 11:05 UTC cron, got {schedule!r}"
    )
    assert "workflow_dispatch" in triggers, "on.workflow_dispatch is missing"
    dispatch = triggers.get("workflow_dispatch") or {}
    inputs = dispatch.get("inputs") or {}
    assert "branch" not in inputs, (
        "on.workflow_dispatch must not declare a branch input; the Actions "
        "run-workflow control selects the ref"
    )


def test_with_block_carries_the_caller_configuration() -> None:
    """The caller passes exactly the paths, excludes, and feature args."""
    with_block = _mutation_job(_load()).get("with")
    assert isinstance(with_block, dict), "jobs.mutation.with is missing"
    assert with_block == EXPECTED_WITH, (
        "jobs.mutation.with must be exactly the documented configuration "
        f"{EXPECTED_WITH!r}, got {with_block!r}"
    )


def test_with_block_preserves_the_development_build_standard() -> None:
    """The caller installs mold and restates the standard in RUSTFLAGS.

    ``setup-rust`` exports ``RUSTFLAGS``, and Cargo takes ``RUSTFLAGS`` over
    every ``rustflags`` entry in ``.cargo/config.toml``. Without restating
    the standard, cargo-mutants would compile mutants without the pinned
    linker, the parallel frontend, or ``-D warnings``, so a run could pass
    mutants the commit gates would reject.
    """
    with_block = _mutation_job(_load()).get("with")
    assert isinstance(with_block, dict), "jobs.mutation.with is missing"

    assert with_block.get("install-mold") == "true", (
        "jobs.mutation.with['install-mold'] must be 'true' so -fuse-ld=mold "
        f"resolves, got {with_block.get('install-mold')!r}"
    )

    setup_commands = with_block.get("setup-commands")
    assert isinstance(setup_commands, str), (
        "jobs.mutation.with['setup-commands'] must be a command string, got "
        f"{setup_commands!r}"
    )
    for flag in STANDARD_FLAGS:
        assert flag in setup_commands, (
            f"setup-commands must preserve {flag!r}, got {setup_commands!r}"
        )
    assert '"$GITHUB_ENV"' in setup_commands, (
        "setup-commands must export RUSTFLAGS through $GITHUB_ENV so the "
        f"later cargo-mutants step inherits it, got {setup_commands!r}"
    )
