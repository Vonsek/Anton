"""Exercise the fixed unittest invocation outside the desktop test harness."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


RUNNER = Path(__file__).resolve().parents[1] / "crates/jarvis-core/src/lab/python_suite.py"


class ReviewSuite(unittest.TestCase):
    def run_test(self, code: str) -> subprocess.CompletedProcess[str]:
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            tests = root / "tests"
            tests.mkdir()
            (root / "src").mkdir()
            (root / "src/fixture_sum.py").write_text("TOTAL = 8\n", encoding="utf-8")
            (tests / "test_fixture.py").write_text(code, encoding="utf-8")
            result = subprocess.run(
                [sys.executable, "-I", "-B", "-S", "-X", "utf8", "-c", RUNNER.read_text(encoding="utf-8")],
                cwd=root, capture_output=True, text=True, encoding="utf-8", timeout=10, check=False,
            )
            self.assertEqual(list(root.rglob("__pycache__")), [])
            return result

    def test_requires_an_executed_success_in_the_copy(self) -> None:
        result = self.run_test(
            "import unittest, fixture_sum\n"
            "class Sum(unittest.TestCase):\n"
            "    def test_sum(self): self.assertEqual(fixture_sum.TOTAL, 8)\n"
            "    def test_disabled(self): self.skipTest('pending')\n"
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), "Anton unittest: 1 passed")

    def test_empty_skipped_failed_or_interrupted_tests_cannot_pass(self) -> None:
        for code in [
            "",
            "import unittest\nclass Test(unittest.TestCase):\n    def test_a(self): self.skipTest('fixture')",
            "import unittest\nclass Test(unittest.TestCase):\n    def test_a(self): pass\n    def test_b(self): self.fail()",
            "raise RuntimeError('import failed')",
            "import unittest\nclass Test(unittest.TestCase):\n    @unittest.expectedFailure\n    def test_a(self): self.fail()",
        ]:
            with self.subTest(code=code):
                result = self.run_test(code)
                self.assertNotEqual(result.returncode, 0, result.stderr)
                self.assertNotIn("Anton unittest:", result.stdout)


if __name__ == "__main__":
    unittest.main()
