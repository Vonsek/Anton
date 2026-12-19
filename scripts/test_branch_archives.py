"""Desktop branch checks must never attach installable files."""
from pathlib import Path
import unittest


class BranchArchiveTests(unittest.TestCase):
    def test_only_tagged_workflows_can_upload_program_files(self) -> None:
        root = Path(__file__).resolve().parents[1] / ".github" / "workflows"
        for name in ("windows.yml", "macos.yml"):
            with self.subTest(workflow=name):
                steps = (root / name).read_text(encoding="utf-8").split("\n      - ")
                for step in steps:
                    if "actions/upload-artifact@" not in step:
                        continue
                    if "path: ${{ runner.temp }}/mac-preview/*.png" in step:
                        continue
                    self.assertIn("\n        if: github.ref_type == 'tag'\n", step)
