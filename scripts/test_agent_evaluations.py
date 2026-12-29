"""The offline comparison must not turn missing coverage into an improvement."""
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from scripts.agent_evaluations import LEGACY, REQUIRED, compare, main, suite


def transcript(results: dict[str, bool]) -> str:
    lines = [
        r"     Running tests\agent_instruction_evals.rs (Z:\fixture\example.exe)",
        f"running {len(results)} tests",
    ]
    lines.extend(f"test {name} ... {'ok' if ok else 'FAILED'}" for name, ok in results.items())
    passed = sum(results.values())
    failed = len(results) - passed
    lines.append(f"test result: {'FAILED' if failed else 'ok'}. {passed} passed; {failed} failed; "
                 "0 ignored; 0 measured; 0 filtered out; finished in 0.10s")
    return "\r\n".join(lines)


class EvaluationReports(unittest.TestCase):
    def setUp(self) -> None:
        self.all_ok = dict.fromkeys(REQUIRED, True)

    def test_cli_distinguishes_coverage_gaps_and_broken_logs(self) -> None:
        with TemporaryDirectory() as root:
            baseline = Path(root) / "before.log"
            candidate = Path(root) / "after.log"
            baseline.write_text(transcript(self.all_ok), encoding="utf-8-sig")
            for text, code in [
                (transcript(self.all_ok), 0),
                (transcript({LEGACY: True}), 1),
                (transcript(self.all_ok | {LEGACY: False}), 1),
                ("interrupted", 2),
            ]:
                candidate.write_text(text, encoding="utf-8")
                with self.subTest(text=text), redirect_stdout(StringIO()) as out, redirect_stderr(StringIO()) as err:
                    self.assertEqual(main([str(baseline), str(candidate)]), code)
                    if code == 2:
                        self.assertEqual(out.getvalue(), "")
                        self.assertIn("Invalid evaluation input", err.getvalue())
                    else:
                        report = json.loads(out.getvalue())
                        self.assertEqual(bool(report["missing"] or report["failed"]), code == 1)
                        self.assertEqual(err.getvalue(), "")

    def test_hosted_step_log_reports_the_failing_case_and_recovery(self) -> None:
        case = "anton::selected_reviewer_needs_current_tested_source_and_a_fresh_verdict"
        stamp = "2026-12-19T22:36:01.5050196Z "
        failed = transcript(self.all_ok | {case: False})
        for prefix in (stamp, "build\tRun cargo test\t" + stamp):
            with self.subTest(prefix=prefix):
                hosted = "\n".join(prefix + line for line in failed.splitlines())
                self.assertEqual(compare(self.all_ok, suite(hosted)).regressed, [case])
                self.assertEqual(compare(suite(hosted), self.all_ok).recovered, [case])
                with self.assertRaises(ValueError):
                    suite(hosted + "\n" + transcript(self.all_ok))

    def test_workspace_extracts_only_the_instruction_target(self) -> None:
        sibling = transcript({"unrelated": False}).replace("agent_instruction_evals", "supervisor_flow")
        text = "\n".join([sibling, transcript(self.all_ok), sibling])
        self.assertEqual(suite(text), self.all_ok)
        self.assertEqual(suite(text.replace("tests\\", "tests/")), self.all_ok)

    def test_legacy_nocapture_counts_once_not_once_per_case(self) -> None:
        original = transcript({LEGACY: True})
        verbose = original.replace(" ... ok", " ... PASS routing-01-short-status — expected T0\n"
                                  "PASS board-10-validation-numbering — expected number two\n"
                                  "Eval summary: 10/10 passed\nok")
        self.assertEqual(suite(verbose), {LEGACY: True})
        result = compare(suite(verbose), self.all_ok)
        self.assertTrue(result.acceptable)
        self.assertEqual(result.shared, 1)
        self.assertEqual(len(result.added), len(REQUIRED) - 1)
        self.assertEqual(result.recovered, [])

    def test_a_recovery_does_not_hide_a_new_regression(self) -> None:
        before = self.all_ok | {"anton::extra": False}
        after = self.all_ok | {LEGACY: False, "anton::extra": True}
        result = compare(suite(transcript(before)), suite(transcript(after)))
        self.assertEqual(result.regressed, [LEGACY])
        self.assertEqual(result.recovered, ["anton::extra"])
        self.assertEqual(result.failed, [LEGACY])
        self.assertFalse(result.acceptable)

    def test_a_removed_historical_group_is_reported_by_name(self) -> None:
        candidate = {name: True for name in REQUIRED if name != LEGACY}
        result = compare(self.all_ok, suite(transcript(candidate)))
        self.assertFalse(result.acceptable)
        self.assertEqual(result.missing, [LEGACY])

    def test_omissions_and_new_failures_block_comparison(self) -> None:
        legacy_only = {LEGACY: True}
        result = compare(legacy_only, legacy_only)
        self.assertFalse(result.acceptable)
        self.assertEqual(set(result.missing), REQUIRED - {LEGACY})
        result = compare(self.all_ok | {"anton::old": True}, self.all_ok | {"anton::new": False})
        self.assertEqual(result.missing, ["anton::old"])
        self.assertEqual(result.failed, ["anton::new"])
        self.assertFalse(result.acceptable)

    def test_ambiguous_partial_and_inconsistent_logs_are_rejected(self) -> None:
        original = transcript({LEGACY: True, "anton::other": True})
        for malformed in [
            "", original + "\n" + original, original.split("test result:")[0],
            original.replace("0 ignored", "1 ignored"),
            original.replace("0 filtered out", "1 filtered out"),
            original.replace("2 passed", "1 passed"),
            original.replace("running 2", "running 3"),
            original.replace("anton::other", LEGACY),
            original.replace(" ... ok", " ... ignored"),
            original.replace("test result: ok", "test result: FAILED"),
            original.replace("agent_instruction_evals.rs", "other.rs"),
        ]:
            with self.subTest(malformed=malformed), self.assertRaises(ValueError):
                suite(malformed)
