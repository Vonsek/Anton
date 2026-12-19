"""Run a trusted project's standard-library tests inside a disposable copy."""

import sys
import unittest
from pathlib import Path


class ReviewResult(unittest.TextTestResult):
    passed: int = 0

    def addSuccess(self, test: unittest.TestCase) -> None:
        super().addSuccess(test)
        self.passed += 1


def main() -> int:
    root = Path.cwd()
    sys.path.extend([str(root), str(root / "src")])
    suite = unittest.TestLoader().discover("tests")
    result = unittest.TextTestRunner(resultclass=ReviewResult, verbosity=2).run(suite)
    if not isinstance(result, ReviewResult) or not result.wasSuccessful() or result.passed < 1:
        return 1
    print(f"Anton unittest: {result.passed} passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
