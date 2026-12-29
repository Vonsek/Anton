"""Exercise the distribution boundary with throwaway fixtures only."""
from hashlib import sha256
from pathlib import Path
import tempfile
import unittest
from zipfile import ZipFile

import windows_portable as portable


class DistributionTests(unittest.TestCase):
    def setUp(self) -> None:
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.out = self.root / "dist"
        self.release = self.root / "bin"
        self.release.mkdir()
        self.commit = "d" * 40
        self.vault = self.root / "cargo" / "registry" / "src" / "index.crates.io-local"
        self.license = self.vault / "example-1.2.3" / "LICENSE"
        self.license.parent.mkdir(parents=True)
        self.license.write_text("Test component permission", encoding="utf-8")
        self.license.with_name("Cargo.toml").write_text(
            '[package]\nname="example"\nversion="1.2.3"\nlicense="MIT"\n', encoding="utf-8"
        )
        self.tree = "example v1.2.3\nexample v1.2.3 (*)\njarvis-app v0.2.0 (Z:/workspace)"
        (self.release / "jarvis.exe").write_bytes(b"MZ" + self.commit.encode("ascii"))
        (self.release / "jarvis-mcp.exe").write_bytes(b"MZbridge")

    def build(self) -> Path:
        return portable.build(self.release, self.out, self.root / "cargo", self.tree, self.commit)

    def test_only_clean_program_files_are_delivered(self) -> None:
        private = self.release / "data"
        private.mkdir()
        for path in [private / "jarvis.db", private / "vault", self.release / "private.exe",
                     self.release / ".env", self.release / "jarvis.pdb", self.license.with_name("local.env")]:
            path.write_bytes(b"fixture that should remain private")
        zip_path = self.build()
        with ZipFile(zip_path) as archive:
            names = archive.namelist()
            self.assertEqual(sorted(n for n in names if n.endswith(".exe")), ["jarvis-mcp.exe", "jarvis.exe"])
            self.assertIn("README.md", names)
            self.assertEqual(names.count("LICENSES/crates/example-1.2.3/LICENSE"), 1)
            self.assertIn(b"example/1.2.3", archive.read("DEPENDENCIES.txt"))
            self.assertIn(self.commit.encode("ascii"), archive.read("BUILD.txt"))
            for entry in names:
                self.assertNotIn(b"fixture that should remain private", archive.read(entry))
                self.assertNotIn(b"Z:/workspace", archive.read(entry))
            self.assertIsNone(archive.testzip())
        sidecar = zip_path.with_suffix(".zip.sha256").read_text(encoding="ascii")
        self.assertEqual(sidecar.strip(), sha256(zip_path.read_bytes()).hexdigest() + "  " + zip_path.name)

    def test_patched_crate_uses_vendored_licenses_and_revision(self) -> None:
        vendor = portable.ROOT / "vendor/tiny_http"
        cache = self.vault / "tiny_http-0.12.0"
        cache.mkdir()
        (cache / "Cargo.toml").write_bytes((vendor / "Cargo.toml").read_bytes())
        (cache / "LICENSE-MIT").write_bytes(b"Unpatched registry copy")
        self.tree += f"\ntiny_http v0.12.0 ({vendor})"
        with ZipFile(self.build()) as archive:
            inventory = archive.read("DEPENDENCIES.txt").decode("utf-8")
            self.assertIn(f"https://github.com/Vonsek/Anton/tree/{self.commit}/vendor/tiny_http", inventory)
            self.assertNotIn("crates.io/crates/tiny_http", inventory)
            self.assertNotIn(str(vendor), inventory)
            for name in ("LICENSE-MIT", "LICENSE-APACHE"):
                self.assertEqual(archive.read(f"LICENSES/crates/tiny_http-0.12.0/{name}"),
                                 (vendor / name).read_bytes())

    def test_wrong_revision_and_old_binary_are_rejected(self) -> None:
        self.commit = "e" * 40
        with self.assertRaisesRegex(ValueError, "revision"):
            self.build()
        self.assertFalse(any(self.out.glob("*.zip")))

    def test_missing_licenses_and_malformed_records_are_rejected(self) -> None:
        self.license.unlink()
        with self.assertRaisesRegex(ValueError, "license"):
            self.build()
        for tree in ["", "unknown", "../evil v1.0", "evil v../1.0"]:
            self.tree = tree
            with self.assertRaises(ValueError):
                self.build()
        self.assertFalse(any(self.out.glob("*.zip")))

    def test_missing_bridge_and_output_replacement_are_rejected(self) -> None:
        path = self.build()
        with self.assertRaises(FileExistsError):
            self.build()
        self.assertTrue(path.is_file())
        (self.release / "jarvis-mcp.exe").unlink()
        with self.assertRaises(FileNotFoundError):
            self.build()
