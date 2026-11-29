"""Contract tests for the nextest timeout budget the coverage lane needs.

The ``compile_time`` binaries drive ``trybuild``, which compiles each UI
fixture as its own crate in a generated project. Under ``cargo llvm-cov``
every compilation unit in that fixture build is instrumented, so the profile
budget expires while the fixtures are still compiling. Measured on PR #216,
run 41348216522: 627 tests passed and the core driver was killed at 180 s,
failing the ``coverage`` job without a diagnostic from the test itself.

The profile itself restates the budgets the coverage action would have
written had the file been absent, because the action leaves an existing file
untouched. The remedy for each fixture build is then a narrow override in
``.config/nextest.toml``: a longer budget for that one test, which asserts
compile failures and contributes no coverage. Skipping it would stop guarding
the opaque types, and a workspace-wide budget increase would hide a genuine
hang in every other test.

Both properties are contractual for every driver named in
``COMPILE_TIME_TESTS``: the override must select the test by its exact name,
and its total budget must exceed the default it supersedes. Adding a package
with a compile-time contract means adding its driver's test name here, so the
new override receives the same regression protection.

Mutation proof, recorded 2026-11-01 for the core driver; each applied alone
and reverted:

- deleting ``.config/nextest.toml`` fails
  ``test_the_compile_time_fixture_build_has_a_longer_budget``;
- restoring ``terminate-after = 1`` fails the same test, which is the
  measured failing configuration;
- replacing the filter with ``all()`` fails
  ``test_the_override_selects_the_compile_time_test_exactly``;
- renaming the test in the filter fails that same test.

Run via ``make test-workflow-contracts``.
"""

from __future__ import annotations

import tomllib
import typing as typ
from pathlib import Path

import pytest

CONFIG_PATH = Path(__file__).resolve().parents[2] / ".config" / "nextest.toml"

#: The compile-time drivers the per-test overrides exist for.
COMPILE_TIME_TESTS = (
    "opaque_secrets_and_observer_bounds_fail_to_compile",
    "installation_token_field_and_accessor_stay_private",
    "callers_cannot_be_forged_outside_admission",
    "for_test_is_unavailable_without_test_support",
)

#: Nextest's default: 60 s per period, terminated after three periods.
DEFAULT_BUDGET_SECONDS = 180.0

#: The `coverage` job's `timeout-minutes`, which the profile ceiling sits below.
COVERAGE_JOB_CEILING_MINUTES = 45.0

#: Duration suffixes nextest accepts, in seconds.
DURATION_UNITS = {"ms": 0.001, "s": 1.0, "m": 60.0, "h": 3600.0}


def _config() -> dict[str, object]:
    """Return the whole checked-in nextest configuration."""
    return tomllib.loads(CONFIG_PATH.read_text(encoding="utf-8"))


def _profile() -> dict[str, object]:
    """Return the default profile's table from the checked-in config."""
    return typ.cast("dict[str, object]", _config()["profile"]["default"])


def _overrides() -> list[dict[str, object]]:
    """Return the default profile's overrides in declaration order."""
    return typ.cast("list[dict[str, object]]", _profile().get("overrides", []))


def _seconds(duration: str) -> float:
    """Return a nextest duration string such as ``"120s"`` in seconds."""
    for suffix, factor in DURATION_UNITS.items():
        if duration.endswith(suffix):
            return float(duration.removesuffix(suffix)) * factor
    raise AssertionError(f"unrecognized duration {duration!r}")


def _budget(override: dict[str, object]) -> float:
    """Return the seconds an override allows before terminating a test."""
    timeout = override["slow-timeout"]
    assert isinstance(timeout, dict), f"slow-timeout should be a table: {timeout!r}"
    return _seconds(str(timeout["period"])) * int(timeout.get("terminate-after", 1))


def _compile_time_overrides(test_name: str) -> list[dict[str, object]]:
    """Return the overrides whose filter names the given trybuild test."""
    return [
        override
        for override in _overrides()
        if test_name in str(override.get("filter", ""))
    ]


def _warm_up_allowances_seconds() -> float:
    """Return the total seconds every setup script may spend before its test."""
    scripts = _profile().get("scripts", [])
    assert isinstance(scripts, list), f"scripts should be a list: {scripts!r}"
    setup_tables = _config().get("scripts", {})
    assert isinstance(setup_tables, dict), (
        f"scripts should be a table: {setup_tables!r}"
    )
    setups = setup_tables.get("setup", {})
    assert isinstance(setups, dict), f"setup should be a table: {setups!r}"

    total = 0.0
    for entry in scripts:
        if not isinstance(entry, dict):
            continue
        name = entry.get("setup")
        if name not in setups:
            continue
        table = setups[name]
        assert isinstance(table, dict), f"{name} should be a table: {table!r}"
        total += _budget(table)
    return total


def test_the_profile_keeps_the_coverage_action_budgets() -> None:
    """Scenario: this file exists, so the coverage action writes none of its own.

    Invariant: the profile restates the action's slow-timeout and sets a global
    timeout, so a stalled test is still terminated and the whole run still has
    a ceiling instead of falling back to nextest's unset defaults. The ceiling
    sits above every warm-up allowance, which run inside it, and below the
    `coverage` job's own ceiling, so an overrun is reported by nextest rather
    than cancelled without a log.
    """
    profile = _profile()

    assert profile.get("slow-timeout") == {
        "period": "180s",
        "terminate-after": 1,
        "grace-period": "5s",
    }, f"the coverage action's slow-timeout is not restated: {profile!r}"

    ceiling = _seconds(str(profile.get("global-timeout", "")))
    allowances = _warm_up_allowances_seconds()
    assert ceiling > allowances, (
        f"the global-timeout of {ceiling} s does not exceed the warm-up "
        f"allowances of {allowances} s, so a warm-up can outlive the run"
    )
    assert ceiling < COVERAGE_JOB_CEILING_MINUTES * 60.0, (
        f"the global-timeout of {ceiling} s is not below the coverage job's "
        f"{COVERAGE_JOB_CEILING_MINUTES}-minute ceiling"
    )


@pytest.mark.parametrize("test_name", COMPILE_TIME_TESTS)
def test_the_compile_time_fixture_build_has_a_longer_budget(test_name: str) -> None:
    """Scenario: the instrumented fixture build outruns the default budget.

    Invariant: an override selects the trybuild test and allows longer than
    the 180 s default, so instrumentation cannot turn a passing contract
    into a reported timeout.
    """
    overrides = _compile_time_overrides(test_name)

    assert overrides, f"no override in {CONFIG_PATH} names {test_name}"
    budgets = [_budget(override) for override in overrides]
    assert max(budgets) > DEFAULT_BUDGET_SECONDS, (
        f"the longest budget for {test_name} is {max(budgets)} s, "
        f"which does not exceed the {DEFAULT_BUDGET_SECONDS} s default"
    )


@pytest.mark.parametrize("test_name", COMPILE_TIME_TESTS)
def test_the_override_selects_the_compile_time_test_exactly(test_name: str) -> None:
    """Scenario: the override is broadened or drifts to another test.

    Invariant: the filter selects the test by an exact-match ``test(=…)``
    expression, so the longer budget cannot silently cover unrelated tests
    or stop covering this one.
    """
    exact = f"test(={test_name})"
    filters = [
        str(override.get("filter", ""))
        for override in _compile_time_overrides(test_name)
    ]

    assert exact in filters, (
        f"an override must select {exact}; found {filters} in {CONFIG_PATH}"
    )
