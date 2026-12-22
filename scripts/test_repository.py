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

    def test_workflows_never_sign_or_publish(self) -> None:
        """An iPhone package leaves a workflow unsigned and for one day. Signing belongs to its owner."""
        scripts = list((ROOT / ".github/workflows").glob("*.yml"))
        self.assertTrue(scripts)
        for path in scripts:
            content = path.read_text(encoding="utf-8")
            self.assertNotRegex(content, r"(?i)\bsecrets\b|allowProvisioningUpdates|DEVELOPMENT_TEAM=|\.(?:p12|p8|mobileprovision)\b"
                                         r"|security (?:import|create-keychain)|\bcodesign\b|\baltool\b|notarytool|TestFlight")
            self.assertNotRegex(content, r"(?i)gh release|create-release|gh-release|: write\b")
            self.assertIn("workflow_dispatch", content)
            self.assertIn("contents: read", content)
            if "platform=iOS" in content:
                build = content.split("platform=iOS", 1)[1].split("- uses:", 1)[0]
                self.assertIn('CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO CODE_SIGN_IDENTITY=""', build)
                self.assertIn("scripts/check-ipa.py", build)
            for upload in content.split("- uses:")[1:]:
                if ".ipa" in upload.split("- name:", 1)[0].split("- run:", 1)[0]:
                    self.assertIn("retention-days: 1\n", upload)
