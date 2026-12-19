"""Cross-platform UI strings, served without sending chat text for translation."""
import json
from pathlib import Path
import re
import unittest


def reject_duplicate_keys(pairs: list[tuple[str, object]]) -> dict[str, object]:
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate translation")
    return result


class CatalogTests(unittest.TestCase):
    def setUp(self) -> None:
        source = Path(__file__).resolve().parents[1] / "locales" / "translations.json"
        self.catalog = json.loads(source.read_text(encoding="utf-8"), object_pairs_hook=reject_duplicate_keys)
        self.languages = [item["id"] for item in self.catalog["languages"]]

    def test_native_names_and_english_default(self) -> None:
        self.assertEqual(self.languages[0], "en")
        self.assertEqual(len(set(self.languages)), len(self.languages))
        self.assertTrue(set("en sv es fr de pt it nl pl ru uk tr ar hi bn zh-Hans ja ko id vi ur".split()).issubset(self.languages))
        for item in self.catalog["languages"]:
            self.assertTrue(item["name"].strip())
            self.assertEqual(item["rtl"], item["id"] in {"ar", "ur"})

    def test_database_recovery_controls_are_translated(self) -> None:
        messages = self.catalog["messages"]
        for key in ["Database backups", "Restore to a new folder", "Restored database",
                    "No backups found", "Open folder", "Private data. The active profile stays open."]:
            self.assertIn(key, messages.keys(), f"missing recovery control {key}")

    def test_owner_consent_identifies_the_selected_test_suite(self) -> None:
        messages = self.catalog["messages"]
        for suite in ["Rust", "Python"]:
            for key in [f"Test {suite} copy", f"Allow automatic {suite} tests in a copy"]:
                self.assertIn(key, messages.keys(), f"missing review control {key}")
                for value in messages[key]:
                    self.assertIn(suite, value)
        source = Path(__file__).resolve().parents[1] / "crates/jarvis-app/src/lab.rs"
        for key in re.findall(r'words\.text\("([^"]+)"\)', source.read_text(encoding="utf-8")):
            self.assertIn(key, messages.keys(), f"missing lab label {key}")

    def test_every_visible_key_has_a_value_in_each_language(self) -> None:
        messages = self.catalog["messages"]
        for key in ["Language", "Settings", "Connect", "Projects", "Send", "Reply", "Edit", "Disconnect"]:
            self.assertIn(key, messages)
            self.assertGreaterEqual(len(set(messages[key])), 12, key)
        for key, row in messages.items():
            with self.subTest(key=key):
                self.assertEqual(len(row), len(self.languages))
                self.assertEqual(row[0], key)
                variables = sorted(re.findall(r"\{[a-zA-Z0-9_]+\}", key))
                for i, value in enumerate(row):
                    self.assertTrue(value.strip() and "\ufffd" not in value, self.languages[i])
                    self.assertEqual(variables, sorted(re.findall(r"\{[a-zA-Z0-9_]+\}", value)), self.languages[i])

    def test_mac_controls_and_errors_never_silently_fall_back_to_english(self) -> None:
        root = Path(__file__).resolve().parents[1] / "macOS/Sources/AntonMac"
        needed = set()
        for module in ["AntonMac", "Workspace", "Conversation", "Language", "ProjectPanel"]:
            swift = (root / f"{module}.swift").read_text(encoding="utf-8")
            for line in swift.splitlines():
                if "NSLog(" in line:
                    continue
                needed.update(re.findall(r'"([A-Z][^"\\]*)"', line))
        needed -= {"English", "Anton", "Windows · ", "Tänker"}
        self.assertGreater(len(needed), 45)
        self.assertEqual(sorted(needed - self.catalog["messages"].keys()), [])

    def test_windows_chat_controls_have_translations(self) -> None:
        messages = self.catalog["messages"]
        for key in ["Home", "Chat", "Open Anton", "Recent conversations", "Show earlier messages",
                    "Write to Anton…", "Save changes", "Cancel", "Remove attachment",
                    "Send", "Reply", "Edit", "Allow", "Deny", "New team"]:
            self.assertIn(key, messages.keys(), f"missing desktop control {key}")
        source = Path(__file__).resolve().parents[1] / "crates" / "jarvis-app" / "src"
        for name in ["shell", "home", "welcome", "conv", "chat", "prefs_ui", "settings"]:
            text = (source / f"{name}.rs").read_text(encoding="utf-8")
            for key in re.findall(r'words\.text\("([^"]+)"\)', text):
                self.assertIn(key, messages.keys(), f"missing {name} label {key}")
