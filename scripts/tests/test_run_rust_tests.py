"""Unit coverage for the Rust test-gate runner.

The runner exists because sequencing gates in shell lost failures. These
tests hold it to the property the shell version lacked: a rejection from
any gate ends the run, later gates do not run, and the process exits
non-zero.

``cmd-mox`` supplies the ``cargo`` executable, so no Rust toolchain is
touched and a failing gate can be staged deterministically. Assertions
are made on the recorded invocation sequence rather than only on the
exit code, because "stopped at the first rejection" and "ran everything
and reported the last one" produce the same code in some orderings and
differ only in what ran.
"""

from __future__ import annotations

import os
import subprocess
import sys
from collections.abc import Iterator
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path

import pytest
from plumbum import local

import run_rust_tests
from run_rust_tests import Gate, GateOptions, count_passed, main, plan_gates

#: The only question the runner asks before planning any gate.
NEXTEST_PROBE = ["nextest", "--version"]

#: The runner under test, exercised through a real process by the
#: end-to-end tests below.
RUNNER = Path(__file__).resolve().parents[1] / "run_rust_tests.py"

#: A Cargo stand-in for those tests. It answers the two questions the
#: runner asks and reports whatever harness summary the test dictates, so
#: the process boundary is real while the compile is not.
CARGO_STUB = """#!/bin/sh
case "$1" in
    nextest) exit 0 ;;
    test)
        printf '%s\\n' "$STUB_DOCTEST_OUTPUT"
        exit "${STUB_DOCTEST_EXIT:-0}"
        ;;
esac
exit 0
"""


@dataclass
class CargoScript:
    """Scripted Cargo behaviour, dispatched on the leading arguments.

    ``cmd-mox`` keeps one double per command name, so the several
    distinct Cargo invocations a run makes are answered by one handler
    rather than by several mocks.

    Attributes
    ----------
    nextest_available
        Whether the nextest probe succeeds.
    unit_exit
        Exit code for the unit-test gate.
    doctest_exit
        Exit code for the doctest gate.
    doctest_output
        Standard output the doctest gate reports. It defaults to a
        summary with three passing doctests, because a successful doctest
        gate must also report a non-zero count.
    """

    nextest_available: bool = True
    unit_exit: int = 0
    doctest_exit: int = 0
    doctest_output: str = "test result: ok. 3 passed; 0 failed; 0 ignored"

    def __call__(self, invocation) -> tuple[str, str, int]:
        """Answer one Cargo invocation."""
        match invocation.args:
            case ["nextest", "--version"]:
                return ("", "", 0 if self.nextest_available else 1)
            case ["nextest", "run", *_]:
                return ("", "", self.unit_exit)
            case ["test", "--doc", *_]:
                return (self.doctest_output, "", self.doctest_exit)
            case ["test", *_]:
                return ("", "", self.unit_exit)
            case unexpected:
                message = f"unexpected cargo invocation: {unexpected}"
                raise AssertionError(message)


def stage_cargo(cmd_mox, script: CargoScript):
    """Install the scripted Cargo double and return its spy."""
    return cmd_mox.spy("cargo").runs(script)


def invocations(spy) -> list[list[str]]:
    """Return the argument list of every recorded Cargo invocation."""
    return [list(invocation.args) for invocation in spy.invocations]


@contextmanager
def replaying(cmd_mox) -> Iterator[None]:
    """Enter replay with plumbum able to see the shims.

    Plumbum snapshots the environment when it is imported, so a child it
    starts would neither find the shim that ``replay()`` puts on ``PATH``
    nor carry the address the shim reports back through. Overlaying the
    live environment fixes both, and must happen after ``replay()``
    rather than at fixture setup.
    """
    cmd_mox.replay()
    with local.env(**os.environ):
        yield
    cmd_mox.verify()


def test_a_failing_unit_test_run_stops_the_runner(cmd_mox) -> None:
    """Scenario: nextest rejects the workspace.

    Invariant: the doctest gate never runs and the process exits with
    nextest's own code. This is the defect that let the shell recipe
    report a green suite while tests failed.
    """
    cargo = stage_cargo(cmd_mox, CargoScript(unit_exit=100))

    with replaying(cmd_mox), pytest.raises(SystemExit) as exit_info:
        main()

    assert exit_info.value.code == 100
    assert invocations(cargo) == [
        NEXTEST_PROBE,
        ["nextest", "run", "--no-tests", "pass"],
    ]


def test_a_failing_doctest_run_fails_the_runner(cmd_mox) -> None:
    """Scenario: unit tests pass and the doctest gate rejects.

    Invariant: the passing gate that ran first does not mask the later
    rejection.
    """
    cargo = stage_cargo(cmd_mox, CargoScript(doctest_exit=101))

    with replaying(cmd_mox), pytest.raises(SystemExit) as exit_info:
        main()

    assert exit_info.value.code == 101
    assert invocations(cargo)[-1] == ["test", "--doc"]


def test_a_doctest_run_that_collects_nothing_fails_the_runner(cmd_mox) -> None:
    """Scenario: every gate exits successfully, but no doctest ran.

    Invariant: the runner rejects the empty collection with its own
    status. Cargo reports success when it collects no doctests, so exit
    codes alone cannot distinguish a documented workspace from one whose
    examples were lost.
    """
    stage_cargo(
        cmd_mox,
        CargoScript(doctest_output="test result: ok. 0 passed; 0 failed"),
    )

    with replaying(cmd_mox), pytest.raises(SystemExit) as exit_info:
        main()

    assert exit_info.value.code == 1


def test_the_doctest_count_sums_every_summary_line() -> None:
    """Scenario: Cargo reports one summary per doctest binary.

    Invariant: the total counts every summary, so an empty binary cannot
    hide doctests that ran in another one.
    """
    output = (
        "test result: ok. 0 passed; 0 failed\n"
        "test result: ok. 2 passed; 0 failed\n"
        "test result: ok. 3 passed; 0 failed"
    )

    assert count_passed(output) == 5


def test_an_empty_doctest_binary_does_not_fail_the_runner(cmd_mox) -> None:
    """Scenario: the first doctest binary is empty, and a later one has tests.

    Invariant: the gate counts the workspace total, so an empty binary
    does not reject a run that ran doctests elsewhere.
    """
    stage_cargo(
        cmd_mox,
        CargoScript(
            doctest_output=(
                "test result: ok. 0 passed; 0 failed\n"
                "test result: ok. 3 passed; 0 failed"
            ),
        ),
    )

    with replaying(cmd_mox):
        main()


def test_all_gates_passing_exits_cleanly(cmd_mox) -> None:
    """Scenario: every gate accepts the workspace.

    Invariant: the runner returns without raising, and both gates ran, so
    a green result is not reached by skipping one.
    """
    cargo = stage_cargo(cmd_mox, CargoScript())

    with replaying(cmd_mox):
        main()

    assert invocations(cargo) == [
        NEXTEST_PROBE,
        ["nextest", "run", "--no-tests", "pass"],
        ["test", "--doc"],
    ]


def test_flags_reach_the_gate_they_belong_to(cmd_mox) -> None:
    """Scenario: the caller supplies distinct unit-test and doctest flags.

    Invariant: each flag group reaches its own gate and the job count
    reaches both, so a Makefile change cannot silently narrow one gate.
    """
    cargo = stage_cargo(cmd_mox, CargoScript())

    with replaying(cmd_mox):
        main(
            options=GateOptions(
                test_flags="--all-targets --all-features",
                doctest_flags="--workspace --all-features",
                build_jobs="-j2",
            )
        )

    assert invocations(cargo)[1:] == [
        [
            "nextest",
            "run",
            "--no-tests",
            "pass",
            "--all-targets",
            "--all-features",
            "-j2",
        ],
        ["test", "--doc", "--workspace", "--all-features", "-j2"],
    ]


def test_rust_flags_are_exported_to_the_gates(cmd_mox) -> None:
    """Scenario: the caller denies warnings through RUSTFLAGS.

    Invariant: the gate runs see the value, since warnings-as-errors is
    the point of this gate.
    """
    cargo = stage_cargo(cmd_mox, CargoScript())

    with replaying(cmd_mox):
        main(options=GateOptions(rust_flags="-D warnings"))

    gate_runs = [
        invocation
        for invocation in cargo.invocations
        if list(invocation.args)[:2] in (["nextest", "run"], ["test", "--doc"])
    ]
    assert gate_runs
    for invocation in gate_runs:
        assert invocation.env.get("RUSTFLAGS") == "-D warnings"


def test_without_nextest_the_doctest_gate_still_runs(cmd_mox) -> None:
    """Scenario: cargo-nextest is not installed.

    Invariant: the unit tests fall back to ``cargo test``, and the
    doctest gate still runs under its own flags. It used to be skipped on
    this path on the assumption that ``cargo test`` covers doctests,
    which ``--all-targets`` makes false; that assumption is why this
    repository's CI ran no doctests at all.
    """
    cargo = stage_cargo(cmd_mox, CargoScript(nextest_available=False))

    with replaying(cmd_mox):
        gates = plan_gates(
            local["cargo"],
            test_flags=["--all-targets"],
            doctest_flags=["--workspace"],
            build_jobs=[],
        )

    assert gates == [
        Gate("unit tests", ["test", "--all-targets"]),
        Gate("doctests", ["test", "--doc", "--workspace"], requires_tests=True),
    ]
    assert invocations(cargo) == [NEXTEST_PROBE]


def test_the_doctest_gate_is_planned_without_consulting_metadata(cmd_mox) -> None:
    """Scenario: the workspace manifest cannot be read or parsed.

    Invariant: the doctest gate is still planned, and no metadata query
    is made at all. The runner used to ask ``cargo metadata`` whether any
    target declared doctests and treat an unreadable answer as "no",
    which let a broken manifest silently remove a gate.
    """
    cargo = stage_cargo(cmd_mox, CargoScript())

    with replaying(cmd_mox):
        gates = plan_gates(
            local["cargo"], test_flags=[], doctest_flags=[], build_jobs=[]
        )

    assert [gate.name for gate in gates] == ["unit tests", "doctests"]
    assert invocations(cargo) == [NEXTEST_PROBE], (
        "planning should ask only whether nextest is installed"
    )


@pytest.mark.parametrize("flags", ["", None], ids=["empty-string", "unset"])
def test_empty_flag_strings_contribute_no_arguments(flags: str | None) -> None:
    """Scenario: Make expands an unset variable to the empty string.

    Invariant: the gate receives no argument at all, rather than an empty
    one that Cargo would reject.
    """
    assert run_rust_tests.split_flags(flags) == []


def run_runner(
    tmp_path: Path, *, doctest_output: str, doctest_exit: int = 0
) -> subprocess.CompletedProcess[str]:
    """Run the real runner in a child process with a Cargo stub first on PATH.

    The stub answers the nextest probe and the unit-test gate with success and
    reports ``doctest_output`` for the doctest gate, so the test observes the
    same exit status and messages a developer would see without compiling
    anything. The child inherits this interpreter, whose environment already
    provides the runner's dependencies.
    """
    stub = tmp_path / "cargo"
    stub.write_text(CARGO_STUB, encoding="utf-8")
    stub.chmod(0o755)
    env = os.environ.copy()
    env["PATH"] = os.pathsep.join([str(tmp_path), env.get("PATH", "")])
    env["STUB_DOCTEST_OUTPUT"] = doctest_output
    env["STUB_DOCTEST_EXIT"] = str(doctest_exit)
    return subprocess.run(
        [sys.executable, str(RUNNER)],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


def test_the_runner_process_rejects_an_empty_doctest_collection(
    tmp_path: Path,
) -> None:
    """Scenario: the script runs as a process and Cargo collects no doctests.

    Invariant: the process exits 1 and names the gate on standard error. The
    in-process tests assert the same behaviour against a double; this one
    proves the entry point, argument parsing and output capture together.
    """
    result = run_runner(tmp_path, doctest_output="test result: ok. 0 passed; 0 failed")

    assert result.returncode == 1
    assert "the doctests gate ran no tests" in result.stderr


def test_the_runner_process_accepts_summaries_across_binaries(
    tmp_path: Path,
) -> None:
    """Scenario: the first doctest binary is empty and a later one is not.

    Invariant: the process exits 0 and replays the captured summaries, so an
    empty binary does not cause a rejection while the count comes from the
    workspace total.
    """
    output = "test result: ok. 0 passed; 0 failed\ntest result: ok. 3 passed; 0 failed"

    result = run_runner(tmp_path, doctest_output=output)

    assert result.returncode == 0
    assert "test result: ok. 3 passed" in result.stdout
