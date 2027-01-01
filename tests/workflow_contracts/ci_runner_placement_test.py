"""Contract tests for runner job coverage and ceilings.

Every job is listed by coordinate with its reviewed ceiling, every Ubicloud
job states a ceiling, reusable-workflow callers declare no runner, and a
``runs-on`` expression must parse to one line. A folded scalar whose
continuation is indented deeper keeps its line break, which GitHub evaluates
without reporting anything. Concordat's ``ubicloud-runner-toggle`` rule reads
the runner expressions themselves.

Run via ``make test-workflow-contracts``.
"""

from __future__ import annotations

import pytest
from ci_runner_placement_support import (
    DELEGATED_JOBS,
    FOREIGN_RUNNER_FRAGMENTS,
    MAIN_ONLY_PLACEMENT,
    UBICLOUD_LABEL_PREFIX,
    UBICLOUD_PLACEMENT,
    WORKFLOW_DIR,
    _case_id,
    _job_labels,
    _jobs,
    _labels_in_use,
    _runner_value,
)

pytestmark = pytest.mark.skipif(
    not WORKFLOW_DIR.is_dir(),
    reason="workflow files not present in this working copy (e.g. inside "
    "mutmut's mutants/ sandbox, which does not copy .github/)",
)


def test_every_job_is_pinned_by_coordinate() -> None:
    """Scenario: a lane is added and nobody decides where it runs.

    Invariant: the pinned coordinates and the tree's jobs are the same set.
    Iterating only the pinned coordinates would never examine a job nobody
    listed, so a new lane could carry any label at all and satisfy every
    other assertion here.
    """
    observed = set(_jobs())
    expected = set(UBICLOUD_PLACEMENT) | set(MAIN_ONLY_PLACEMENT) | DELEGATED_JOBS
    assert observed == expected, (
        "runner placement is pinned per job; unpinned jobs "
        f"{sorted(observed - expected)} and stale pins "
        f"{sorted(expected - observed)} must be reconciled"
    )


@pytest.mark.parametrize("coordinate", sorted(UBICLOUD_PLACEMENT), ids=_case_id)
def test_the_runner_expression_parses_to_one_line(
    coordinate: tuple[str, str],
) -> None:
    """Scenario: the folded scalar's continuation is indented one level deeper.

    Invariant: the parsed value is a single line. A more-indented
    continuation keeps its line break, putting a newline inside the
    expression. GitHub evaluates the broken value and the job runs, so a
    green run is not evidence; only the parsed value shows it.
    """
    value = _runner_value(_jobs()[coordinate])
    assert isinstance(value, str), (
        f"{coordinate[0]}:{coordinate[1]} should declare runs-on as one "
        f"scalar, got {value!r}"
    )
    assert "\n" not in value, (
        f"{coordinate[0]}:{coordinate[1]} has a line break inside its runs-on "
        f"expression ({value!r}); the folded scalar's continuation line must "
        "sit at the same indent as the line above it"
    )


@pytest.mark.parametrize(
    ("coordinate", "minutes"),
    sorted(
        (
            (key, value[1])
            for key, value in {**UBICLOUD_PLACEMENT, **MAIN_ONLY_PLACEMENT}.items()
        )
    ),
    ids=_case_id,
)
def test_the_job_declares_its_reviewed_ceiling(
    coordinate: tuple[str, str], minutes: int
) -> None:
    """Scenario: a ceiling drifts to a number nobody reviewed.

    Invariant: each job carries the exact ceiling the guide records. A
    per-minute runner bills until something stops it, so the six-hour
    default is one failure mode; a ceiling near the measured work is the
    other, because it cancels the run at the moment the overrun becomes
    interesting and discards the log that would explain it.
    """
    declared = _jobs()[coordinate].get("timeout-minutes")
    assert declared == minutes, (
        f"{coordinate[0]}:{coordinate[1]} must set timeout-minutes: "
        f"{minutes}, got {declared!r}"
    )


def test_every_ubicloud_job_has_a_ceiling() -> None:
    """Scenario: a new Ubicloud lane inherits GitHub's six-hour default.

    Invariant: every job that can select an Ubicloud label declares a
    ceiling. The pinned table above is keyed by coordinate; this reads the
    tree instead, so a lane cannot escape by being absent from a list.
    """
    unbounded = [
        coordinate
        for coordinate, definition in _jobs().items()
        if any(
            label.startswith(UBICLOUD_LABEL_PREFIX) for label in _job_labels(definition)
        )
        and definition.get("timeout-minutes") is None
    ]
    assert not unbounded, (
        f"jobs on an Ubicloud runner without a ceiling: {sorted(unbounded)}"
    )


@pytest.mark.parametrize("coordinate", sorted(DELEGATED_JOBS), ids=_case_id)
def test_a_reusable_caller_declares_no_runner(
    coordinate: tuple[str, str],
) -> None:
    """Scenario: a scheduled or administrative lane acquires an Ubicloud label.

    Invariant: these coordinates call a reusable workflow and declare no
    runner, so the callee places them. Scheduled, mutation and Dependabot
    lanes stay GitHub-hosted, where public-repository minutes are free; a
    ``runs-on`` appearing here is the repository taking a placement decision
    it has not reviewed.
    """
    definition = _jobs()[coordinate]
    assert "uses" in definition, (
        f"{coordinate[0]}:{coordinate[1]} is recorded as a reusable-workflow "
        "caller but declares no uses key"
    )
    assert _runner_value(definition) is None, (
        f"{coordinate[0]}:{coordinate[1]} calls a reusable workflow, so its "
        f"runner is the callee's; found runs-on "
        f"{_runner_value(definition)!r}"
    )


def test_no_lane_uses_a_foreign_runner_family() -> None:
    """Scenario: a Windows, macOS or ad-hoc self-hosted lane appears.

    Invariant: this repository has no such lane. The reading is by
    substring, which is the safe direction for a prohibition: a renamed or
    neutered label still leaves its family's text behind.
    """
    offenders = sorted(
        label
        for label in _labels_in_use()
        if any(fragment in label.lower() for fragment in FOREIGN_RUNNER_FRAGMENTS)
    )
    assert not offenders, (
        "this repository has no Windows, macOS or ad-hoc self-hosted lane; "
        f"found {offenders}"
    )
