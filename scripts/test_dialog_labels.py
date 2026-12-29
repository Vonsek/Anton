"""Verify destructive desktop actions and disclosure warnings in the bundled languages."""
import json
from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "crates" / "jarvis-app" / "src"


class DialogLabels(unittest.TestCase):
    def setUp(self) -> None:
        catalog = json.loads((ROOT / "locales" / "translations.json").read_text(encoding="utf-8"))
        self.languages = [item["id"] for item in catalog["languages"]]
        self.messages: dict[str, list[str]] = catalog["messages"]
        self.source = (APP / "dialogs.rs").read_text(encoding="utf-8")

    def function(self, name: str) -> str:
        body = self.source.split(f"fn {name}(", 1)[1]
        return re.split(r"\n(?:pub )?fn ", body, maxsplit=1)[0]

    def test_destructive_actions_are_named_and_can_be_cancelled(self) -> None:
        confirm = self.function("confirm")
        self.assertIn("Words::new(&app.prefs.ui_language)", confirm)
        for action, label in [
            ("DeleteTeam", "Delete team"), ("DeleteMember", "Remove member"),
            ("DeleteTask", "Delete task"), ("DeleteAccount", "Remove account"),
            ("DeleteKey", "Remove key"), ("DeleteTemplate", "Delete template"),
            ("ClearLogs", "Clear log"), ("SignIn", "Replace sign-in"),
        ]:
            with self.subTest(action=action):
                self.assertIn(f'ConfirmAction::{action}(_) => words.text("{label}")', confirm)
        self.assertIn('ConfirmAction::ResetChoices => words.text("Reset")', confirm)
        self.assertIn('secondary(words.text("Cancel"))', confirm)
        self.assertIn("app.confirm(action)", confirm)
        self.assertIn("if no || close", confirm)
        self.assertIn("if !app.prefs.confirm_deletes", self.function("show"))

    def test_removal_preserves_the_target_and_explains_what_remains(self) -> None:
        for name, key, variable, value, body in [
            ("edit_member", "Remove {member}?", "member", "QA · {v2}",
             "The agent leaves the team. Its messages stay in the chat."),
            ("task", "Delete task #{number}?", "number", "1729",
             "This deletes the task and all its comments."),
        ]:
            with self.subTest(name=name):
                source = self.function(name)
                for text in (key, body):
                    self.assertIn(f'words.text("{text}")', source)
                for template in self.messages[key]:
                    self.assertEqual(template.format(**{variable: value}).count(value), 1)
        self.assertIn("!direct && !d.is_new && !d.member.is_lead", self.function("edit_member"))

    def test_bulk_replacement_warns_before_applying_and_reports_file_errors(self) -> None:
        editor = self.function("members_json")
        warning = "This replaces every member except the lead with the list above. You cannot undo this."
        self.assertIn(f'words.text("{warning}")', editor)
        self.assertIn('words.text("Replace members"), error.is_none()', editor)
        self.assertIn('words.text("Fix the errors in the list first.")', self.function("footer_danger"))
        self.assertNotIn("let _ = std::fs::write", editor)
        self.assertIn('words.text("Could not save the JSON file.")', editor)
        self.assertIn('words.text("Could not read the JSON file.")', editor)
        self.assertIn("app.toast_err(", editor)
        self.assertIn("portable::parse_members_json", editor)
        self.assertIn("sup.replace_members", editor)
        self.assertIn("inte att ångra", self.messages[warning][self.languages.index("sv")])

    def test_copy_and_restart_controls_warn_about_their_effect(self) -> None:
        diagnostics = self.function("diagnostics")
        self.assertNotIn("Inga nycklar finns med", diagnostics)
        warning = "Review the report before sharing. It includes local paths, session IDs and recent errors."
        self.assertIn(f'words.text("{warning}")', diagnostics)
        self.assertIn('words.text("Copy report")', diagnostics)
        self.assertIn("ctx.copy_text(text)", diagnostics)
        restart = self.function("relaunch")
        self.assertIn('words.text("Start new conversations for all agents")', restart)
        self.assertIn("&mut st.fresh", restart)
        for name in ("footer_danger", "footer_with_why"):
            self.assertIn('secondary(words.text("Cancel"))', self.function(name))

    def test_each_dialog_label_exists_in_all_languages(self) -> None:
        keys = set(re.findall(r'words\.text\("([^"]+)"\)', self.source))
        self.assertTrue(keys, "No selected-language dialog labels")
        for key in sorted(keys):
            with self.subTest(key=key):
                self.assertIn(key, self.messages.keys())
                values = self.messages[key]
                self.assertEqual(len(values), len(self.languages))
                self.assertEqual(values[0], key)
                variables = sorted(re.findall(r"\{\w+\}", key))
                for language, value in zip(self.languages, values, strict=True):
                    self.assertTrue(value.strip() and "\ufffd" not in value, language)
                    self.assertEqual(variables, sorted(re.findall(r"\{\w+\}", value)), language)
