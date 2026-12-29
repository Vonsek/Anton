"""Run a trusted project's standard-library tests inside a disposable copy."""

import sys
import unittest
from pathlib import Path
from typing import Iterator


class ReviewResult(unittest.TextTestResult):
    passed: int = 0

    def addSuccess(self, test: unittest.TestCase) -> None:
        super().addSuccess(test)
        self.passed += 1


def cases(suite: unittest.TestSuite) -> Iterator[unittest.TestCase]:
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            yield from cases(item)
        else:
            yield item


def discover(root: Path) -> unittest.TestSuite:
    tests = root / "tests"
    loader = unittest.TestLoader()
    sys.path.insert(0, str(tests))
    top = root if (tests / "__init__.py").is_file() else tests
    suite = loader.discover(str(tests), top_level_dir=str(top))
    collected = {case.id() for case in cases(suite)}
    # Standard discovery skips folders without __init__.py. Keep its package
    # hooks and add missing cases using full names so sibling files can share
    # a basename and use relative imports.
    for path in sorted(tests.rglob("test*.py")):
        relative = path.relative_to(tests)
        parents = tuple(relative.parents)[:-1]
        if not path.is_file() or all((tests / p / "__init__.py").is_file() for p in parents):
            continue
        local = ".".join(relative.with_suffix("").parts)
        loaded = getattr(sys.modules.get(local), "__file__", None)
        name = local if loaded and Path(loaded).resolve() == path.resolve() else f"tests.{local}"
        try:
            extra = loader.loadTestsFromName(name)
        except unittest.SkipTest as reason:
            print(f"{name} skipped: {reason}", file=sys.stderr)
            continue
        origin = getattr(sys.modules.get(name), "__file__", None)
        if not origin or Path(origin).resolve() != path.resolve():
            raise ImportError(f"Could not load {path.relative_to(root)} from the review copy")
        # A regular suite can re-export just one class from this module.
        for case in cases(extra):
            if case.id() not in collected:
                suite.addTest(case)
                collected.add(case.id())
    return suite


def main() -> int:
    root = Path.cwd()
    sys.path.extend([str(root), str(root / "src")])
    suite = discover(root)
    result = unittest.TextTestRunner(resultclass=ReviewResult, verbosity=2).run(suite)
    if not isinstance(result, ReviewResult) or not result.wasSuccessful() or result.passed < 1:
        return 1
    print(f"Anton unittest: {result.passed} passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
