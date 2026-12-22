import re
import unittest
from pathlib import Path


class ChatContract(unittest.TestCase):
    def test_edit_and_reply_are_wired_to_the_native_conversation(self):
        root = Path(__file__).resolve().parents[1]
        api = (root / "JarvisKit/Sources/JarvisKit/API.swift").read_text(encoding="utf8")
        view = (root / "App/Sources/ChatView.swift").read_text(encoding="utf8")
        model = (root.parent / "macOS/Sources/AntonMac/Workspace.swift").read_text(encoding="utf8")
        self.assertIn('post("api/edit"', api)
        self.assertIn("service.api.edit(", model)
        self.assertIn("desk.edit(line)", view)
        self.assertIn("desk.draft.reply = line", view)
        self.assertIn("!line.isPending", view)

    def test_the_phone_builds_the_tested_mac_conversation_model(self):
        """The files listed in project.yml must exist and stay free of AppKit."""
        root = Path(__file__).resolve().parents[1]
        project = (root / "project.yml").read_text(encoding="utf8")
        shared = sorted(set(re.findall(r"path: (\.\./\S+)", project)))
        self.assertIn("../macOS/Sources/AntonMac/Workspace.swift", shared)
        for name in shared:
            file = (root / name).resolve()
            self.assertTrue(file.is_file(), name)
            if file.suffix == ".swift":
                source = file.read_text(encoding="utf8")
                self.assertNotRegex(source, r"\b(?:import AppKit|NS(?:App|Window|Pasteboard|Font|View)\w*|controlActiveState)\b", name)

    def test_background_check_identifier_matches_the_bundle_permission(self):
        root = Path(__file__).resolve().parents[1]
        source = (root / "App/Sources/AttentionNotifier.swift").read_text(encoding="utf8")
        task = re.search(r'static let task = "([^"]+)"', source).group(1)
        self.assertIn(f"BGTaskSchedulerPermittedIdentifiers: [{task}]", (root / "project.yml").read_text(encoding="utf8"))

    def test_poster_and_player_keep_the_core_but_mask_the_dark_surround(self):
        src = Path(__file__).resolve().parents[1] / "App/Sources"
        chat = (src / "ChatView.swift").read_text(encoding="utf8")
        player = (src / "Horizon.swift").read_text(encoding="utf8")
        self.assertIn("luminanceToAlpha()", player)
        self.assertIn("Circle()", player)
        self.assertIn("GlodPoster().frame(width: 44).mask { DiskMask() }", chat)
        self.assertIn(".mask { DiskMask() }", player)
