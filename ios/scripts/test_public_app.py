import unittest
from pathlib import Path

from test_scripts import INFO, make_source


class PublicAppTests(unittest.TestCase):
    def test_phone_uses_the_shared_host_transport(self) -> None:
        ios = Path(__file__).resolve().parents[1]
        project = (ios / "project.yml").read_text(encoding="utf-8")
        for filename in ("WindowsHost.swift", "Workspace.swift"):
            path = f"../macOS/Sources/AntonMac/{filename}"
            self.assertIn(f"- path: {path}", project)
            self.assertTrue((ios / path).is_file(), path)
        sources = ios / "App/Sources"
        self.assertIn("transport: WindowsHost()", (sources / "AppModel.swift").read_text(encoding="utf-8"))
        for source in sources.rglob("*.swift"):
            self.assertNotIn("struct APIClient {", source.read_text(encoding="utf-8"), source.name)

    def test_source_has_english_store_copy(self) -> None:
        manifest = make_source.build_source(INFO, 1, "0" * 64, "app", "icon", "source", "", "2026-12-29")
        app = manifest["apps"][0]
        self.assertIn("your projects", app["subtitle"])
        self.assertIn("your own computer", app["localizedDescription"])
