"""Compare the named offline Anton scenarios in two serial Rust test logs."""
from dataclasses import asdict, dataclass
import json
from pathlib import Path
import re
import sys


LEGACY = "agent_instruction_eval_set"
REQUIRED = frozenset({
    LEGACY,
    "anton::direct_chat_keeps_one_ordinary_request_after_local_status",
    "anton::single_voice_suppresses_the_legacy_side_channel_on_an_active_project",
    "anton::private_report_is_bound_to_one_request_and_one_project_lead",
    "anton::owner_stop_and_pending_work_survive_reopen_and_replayed_delegation",
    "anton::managed_routes_keep_selected_reviewers_and_flash_across_budget_and_retry",
    "anton::selected_reviewer_needs_current_tested_source_and_a_fresh_verdict",
    "anton::shadow_policy_is_repeatable_and_rollback_preserves_live_routing",
})
STEP_PREFIX = re.compile(r"^(?:[^\t]+\t[^\t]+\t)?\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z ")
HEADER = re.compile(r"Running tests[/\\]agent_instruction_evals\.rs \(.+\)")
ROW = re.compile(r"test ([a-zA-Z0-9_:]+) \.\.\. (ok|FAILED)")
RESULT = re.compile(
    r"test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; "
    r"0 ignored; 0 measured; 0 filtered out; finished in .+"
)


def suite(text: str) -> dict[str, bool]:
    """Take one complete evaluation section, even from a full workspace log."""
    lines = [STEP_PREFIX.sub("", line).strip() for line in text.splitlines()]
    headers = [i for i, line in enumerate(lines) if HEADER.fullmatch(line)]
    if len(headers) != 1:
        raise ValueError("Expected exactly one agent_instruction_evals target")
    count = None
    results: dict[str, bool] = {}
    verbose_legacy = False
    for line in lines[headers[0] + 1:]:
        if line.startswith("Running "):
            break
        if start := re.fullmatch(r"running (\d+) tests?", line):
            if count is not None:
                raise ValueError("Multiple runs in one target")
            count = int(start.group(1))
        if line.startswith((f"test {LEGACY} ... PASS ", f"test {LEGACY} ... FAIL ")):
            verbose_legacy = True
        if verbose_legacy and line in {"ok", "FAILED"}:
            line = f"test {LEGACY} ... {line}"
            verbose_legacy = False
        if row := ROW.fullmatch(line):
            name, verdict = row.groups()
            if name in results:
                raise ValueError("Duplicate test row")
            results[name] = verdict == "ok"
        if summary := RESULT.fullmatch(line):
            status, passed, failed = summary.groups()
            if (verbose_legacy or count != len(results)
                    or sum(results.values()) != int(passed)
                    or len(results) - int(passed) != int(failed)
                    or (status == "ok") != all(results.values())):
                raise ValueError("Inconsistent evaluation summary")
            return results
    raise ValueError("The evaluation run was incomplete, filtered or skipped")


@dataclass(frozen=True)
class Comparison:
    shared: int
    added: list[str]
    recovered: list[str]
    regressed: list[str]
    failed: list[str]
    missing: list[str]

    @property
    def acceptable(self) -> bool:
        return not self.failed and not self.missing


def compare(before: dict[str, bool], after: dict[str, bool]) -> Comparison:
    common = before.keys() & after.keys()
    return Comparison(
        shared=len(common),
        added=sorted(after.keys() - before.keys()),
        recovered=sorted(key for key in common if not before[key] and after[key]),
        regressed=sorted(key for key in common if before[key] and not after[key]),
        failed=sorted(key for key in after if not after[key]),
        missing=sorted((REQUIRED | before.keys()) - after.keys()),
    )


def main(args: list[str]) -> int:
    if len(args) != 2:
        print("Usage: python scripts/agent_evaluations.py baseline.log candidate.log", file=sys.stderr)
        return 2
    try:
        baseline, candidate = [suite(Path(path).read_text(encoding="utf-8-sig")) for path in args]
    except (OSError, ValueError) as error:
        print(f"Invalid evaluation input: {error}", file=sys.stderr)
        return 2
    report = compare(baseline, candidate)
    print(json.dumps(asdict(report), indent=2))
    return 0 if report.acceptable else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
