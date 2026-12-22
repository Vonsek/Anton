"""Repository language and platform contract for the public distribution."""
from pathlib import Path
import re
import subprocess
import unittest


ROOT = Path(__file__).resolve().parents[1]


class RepositoryTests(unittest.TestCase):
    def test_public_guides_are_english(self) -> None:
        files = subprocess.check_output(["git", "ls-files", "*.md"], cwd=ROOT, text=True).splitlines()
        self.assertIn("README.md", files)
        self.assertIn("docs/feature-map.md", files)
        for file in files:
            text = (ROOT / file).read_text(encoding="utf-8")
            # Product names and translations in examples can use any language.
            headings = re.findall(r"^#+ .+$", text, flags=re.MULTILINE)
            self.assertTrue(headings, file)
            self.assertNotRegex("\n".join(headings), r"(?i)\b(?:och|på|för|kom igång|bygg|installera|med|språk|licenser)\b", file)
        readme = (ROOT / "README.md").read_text(encoding="utf-8")
        for term in ("Windows", "macOS", "iPhone", "web", "own accounts", "pairing"):
            self.assertIn(term, readme)

    def test_workflows_never_sign_or_package_the_phone_app(self) -> None:
        """The phone app is compiled for the Simulator only. A device build needs its owner's account."""
        scripts = list((ROOT / ".github/workflows").glob("*.yml"))
        self.assertTrue(scripts)
        for path in scripts:
            content = path.read_text(encoding="utf-8")
            self.assertNotRegex(content, r"(?i)(?:iphoneos|platform=iOS|\.ipa\b|\bsecrets\.|allowProvisioningUpdates)")
            self.assertIn("workflow_dispatch", content)
            self.assertIn("contents: read", content)
