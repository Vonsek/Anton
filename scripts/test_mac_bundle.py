"""Only the intended app and assets may cross the release boundary."""
from pathlib import Path
import plistlib
import struct
import tempfile
import unittest
from zipfile import ZipFile

import mac_bundle


class MacArchiveTests(unittest.TestCase):
    def setUp(self) -> None:
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.archive = Path(temp.name) / "Anton.zip"
        self.files = {
            "Info.plist": plistlib.dumps({
                "CFBundleIdentifier": "org.antonlocal.mac",
                "CFBundleExecutable": "Anton",
                "CFBundleVersion": "12",
                "LSMinimumSystemVersion": "14.0",
            }),
            "MacOS/Anton": struct.pack(">II", 0xCAFEBABE, 2)
                + struct.pack(">IIIII", 0x100000C, 0, 48, 1, 0)
                + struct.pack(">IIIII", 0x1000007, 3, 49, 1, 0) + b"ab",
            "_CodeSignature/CodeResources": b"signature",
            "Resources/Anton.icns": b"icon",
            "Resources/glod-poster.png": b"image",
            "Resources/glod.png": b"strip",
            "Resources/InstrumentSerif.ttf": b"font",
            "Resources/instrumentserif-OFL.txt": b"license",
            "Resources/translations.json": b'{"en": {}}',
        }

    def write(self) -> None:
        with ZipFile(self.archive, "w") as archive:
            for name, content in self.files.items():
                archive.writestr("Anton.app/Contents/" + name, content)

    def test_universal_app(self) -> None:
        self.write()
        mac_bundle.verify(self.archive)

    def test_personal_or_unexpected_file(self) -> None:
        for name in ("Resources/jarvis.db", "../sample", "MacOS/.env", "Resources/draft.json"):
            with self.subTest(name=name):
                self.files[name] = b"private fixture"
                self.write()
                with self.assertRaisesRegex(ValueError, "unexpected"):
                    mac_bundle.verify(self.archive)
                del self.files[name]

    def test_requires_both_architectures(self) -> None:
        self.files["MacOS/Anton"] = self.files["MacOS/Anton"][:4] + struct.pack(">I", 1) + self.files["MacOS/Anton"][8:]
        self.write()
        with self.assertRaisesRegex(ValueError, "universal"):
            mac_bundle.verify(self.archive)

    def test_missing_license(self) -> None:
        del self.files["Resources/instrumentserif-OFL.txt"]
        self.write()
        with self.assertRaisesRegex(ValueError, "missing"):
            mac_bundle.verify(self.archive)
