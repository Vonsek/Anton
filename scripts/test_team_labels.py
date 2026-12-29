"""Team navigation and destructive controls follow the saved language."""
import json
from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "crates" / "jarvis-app" / "src"


class TeamLabels(unittest.TestCase):
    def setUp(self) -> None:
        catalog = json.loads((ROOT / "locales" / "translations.json").read_text(encoding="utf-8"))
        self.languages = [item["id"] for item in catalog["languages"]]
        self.messages: dict[str, list[str]] = catalog["messages"]
        self.source = (APP / "team.rs").read_text(encoding="utf-8")

    def labels(self, source: str) -> set[str]:
        labels = set(re.findall(r'words\.text\("([^"]+)"\)', source))
        self.assertTrue(labels, "No selected-language labels")
        for key in sorted(labels):
            with self.subTest(key=key):
                self.assertIn(key, self.messages.keys())
                values = self.messages[key]
                self.assertEqual(len(values), len(self.languages))
                self.assertEqual(values[0], key)
                variables = sorted(re.findall(r"\{\w+\}", key))
                for language, value in zip(self.languages, values, strict=True):
                    self.assertTrue(value.strip() and "\ufffd" not in value, language)
                    self.assertEqual(variables, sorted(re.findall(r"\{\w+\}", value)), language)
        return labels

    def test_tab_labels_and_counts_follow_language_selection(self) -> None:
        app = (APP / "app.rs").read_text(encoding="utf-8")
        self.assertIn("words.text(tab.label())", self.source)
        sv = self.languages.index("sv")
        for tab, key, swedish in [
            ("Conversation", "Conversations", "Samtal"), ("Tasks", "Tasks", "Uppgifter"),
            ("Agents", "Agents", "Agenter"), ("Map", "Map", "Karta"), ("Log", "Log", "Logg"),
        ]:
            with self.subTest(tab=tab):
                self.assertIn(f'TeamTab::{tab} => "{key}"', app)
                self.assertEqual(self.messages[key][sv], swedish)
                self.assertEqual(len(self.messages[key]), len(self.languages))
                for language in ("zh-Hans", "ja", "ko", "ar"):
                    self.assertNotEqual(self.messages[key][self.languages.index(language)], swedish)
        self.assertIn("{count} waiting", self.labels(self.source))
        self.assertEqual(self.messages["{count} waiting"][sv].format(count=1), "1 väntar")

    def test_tab_hit_areas_fit_narrow_windows_and_keep_accessible_names(self) -> None:
        tabs = self.source.split("fn tabs(", 1)[1].split("const ZOOM_BAR_W", 1)[0]
        self.assertIn("if compact", tabs)
        self.assertIn("row.width()", tabs)
        self.assertIn("egui::Role::Tab", tabs)
        self.assertIn("Alt+", tabs)
        self.assertIn("TeamTab::ALL", tabs)
        self.assertIn("narrow_tabs_keep_all_localized_targets_clickable", self.source)

    def test_team_actions_and_zoom_are_translated(self) -> None:
        labels = self.labels(self.source)
        for key in ("More", "Start", "Stop", "Delete team", "Members as JSON", "Save as template",
                    "Team settings", "Open project folder", "Zoom in", "Zoom out", "Reset zoom"):
            self.assertIn(key, labels)

    def test_team_delete_preserves_counts_and_project_folder(self) -> None:
        title = "Delete {team}?"
        warning = ("This deletes all team tasks, messages and log entries from Anton. "
                   "Currently loaded · {tasks} tasks · {messages} messages.")
        folder = "The project folder {path} stays on disk."
        labels = self.labels(self.source)
        self.assertIn(title, labels)
        self.assertIn(warning, labels)
        self.assertIn(folder, labels)
        self.assertIn("ConfirmAction::DeleteTeam", self.source)
        self.assertIn('if !team.project_path.is_empty()', self.source)
        self.assertIn('.replace("{messages}", &tv.messages.len().to_string())', self.source)
        self.assertIn('.replace("{tasks}", &tv.tasks.len().to_string())', self.source)
        self.assertIn("Inläst", self.messages[warning][self.languages.index("sv")])
        for text, location in zip(self.messages[warning], self.messages[folder], strict=True):
            path = "Work/{tasks} · β"
            body = text.format(tasks=71, messages=853) + location.format(path=path)
            for value in ("71", "853", path):
                self.assertEqual(body.count(value), 1)

    def test_log_filters_and_clear_confirmation_keep_their_scope(self) -> None:
        source = (APP / "logs.rs").read_text(encoding="utf-8")
        labels = self.labels(source)
        for key in ("All agents", "Tools", "Text", "Errors", "Thinking", "Clear log",
                    "Clear the team log?", "No entries match the current filters."):
            self.assertIn(key, labels)
        self.assertIn("Diagnostics", self.labels((APP / "team.rs").read_text(encoding="utf-8")))
        warning = "This deletes the log entries for this team. Chat and tasks stay in place."
        self.assertIn(warning, labels)
        self.assertIn("ConfirmAction::ClearLogs(id.clone())", source)
        for option in ("log_tools", "log_text", "log_errors", "log_thinking"):
            self.assertIn(f"ui.checkbox(&mut u.{option},", source)
        self.assertIn("LogKind::System => true", source)
        self.assertIn("Show ({count} of {total})", labels)
        for template in self.messages["Show ({count} of {total})"]:
            result = template.format(count=2, total=4)
            self.assertIn("2", result)
            self.assertIn("4", result)

    def test_tool_labels_keep_raw_details_and_known_provider_errors(self) -> None:
        source = (APP / "logs.rs").read_text(encoding="utf-8")
        labels = self.labels(source)
        for key in ("Original error", "Tool output", "Sent a message to {recipient}",
                    "Created task", "Updated task", "Commented on task",
                    "The request timed out.", "Could not reach the service. Check your connection."):
            self.assertIn(key, labels)
        self.assertIn("Words::new(&app.prefs.ui_language)", source)
        self.assertIn("jarvis_core::supervisor::humanize_error(raw)", source)
        self.assertIn("return raw.to_string()", source)
        self.assertIn("tool_log_text(words, &l.text)", source)
        recipient = "QA · {β}"
        for template in self.messages["Sent a message to {recipient}"]:
            self.assertEqual(template.format(recipient=recipient).count(recipient), 1)
