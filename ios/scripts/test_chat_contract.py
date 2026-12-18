import unittest
from pathlib import Path


class ChatContract(unittest.TestCase):
    def test_edit_and_reply_are_wired_to_the_native_conversation(self):
        root = Path(__file__).resolve().parents[1]
        api = (root / "JarvisKit/Sources/JarvisKit/API.swift").read_text(encoding="utf8")
        view = (root / "App/Sources/ChatView.swift").read_text(encoding="utf8")
        model = (root / "App/Sources/AppModel.swift").read_text(encoding="utf8")
        self.assertIn('post("api/edit"', api)
        self.assertIn("client.api.edit(", model)
        self.assertIn("model.edit(", view)
        self.assertIn('Button("Svara")', view)
        self.assertIn('Button("Redigera")', view)
        self.assertIn("!line.isPending", view)

    def test_poster_and_player_keep_the_core_but_mask_the_dark_surround(self):
        src = Path(__file__).resolve().parents[1] / "App/Sources"
        chat = (src / "ChatView.swift").read_text(encoding="utf8")
        player = (src / "Horizon.swift").read_text(encoding="utf8")
        self.assertIn("luminanceToAlpha()", player)
        self.assertIn("Circle()", player)
        self.assertIn("GlodPoster().frame(width: 44).mask { DiskMask() }", chat)
        self.assertIn(".mask { DiskMask() }", player)
