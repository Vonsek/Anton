"""Usage settings must use the active interface language, including model names."""
import json
from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "crates" / "jarvis-app" / "src"


class UsageLabels(unittest.TestCase):
    def setUp(self) -> None:
        catalog = json.loads((ROOT / "locales" / "translations.json").read_text(encoding="utf-8"))
        self.languages = [item["id"] for item in catalog["languages"]]
        self.messages: dict[str, list[str]] = catalog["messages"]
        self.overview = (APP / "subscriptions.rs").read_text(encoding="utf-8")

    def labels(self, source: str) -> set[str]:
        labels = set(re.findall(r'words\.text\("([^"]+)"\)', source))
        self.assertTrue(labels, "Missing calls to the selected language catalog")
        for key in sorted(labels):
            with self.subTest(key=key):
                self.assertIn(key, self.messages.keys(), "Missing label in bundled catalog")
                values = self.messages[key]
                self.assertEqual(len(values), len(self.languages))
                self.assertEqual(values[0], key)
                variables = sorted(re.findall(r"\{\w+\}", key))
                for language, value in zip(self.languages, values, strict=True):
                    self.assertTrue(value.strip() and "\ufffd" not in value, language)
                    self.assertEqual(variables, sorted(re.findall(r"\{\w+\}", value)), language)
        return labels

    def assert_shared_cancel(self, page: str) -> None:
        self.assertIn("footer_why(", page)
        dialogs = (APP / "dialogs.rs").read_text(encoding="utf-8")
        self.assertIn("Cancel", self.labels(dialogs.split("fn footer_with_why(", 1)[1].split("\n}", 1)[0]))

    def test_selected_service_survives_translation(self) -> None:
        self.assertIn("Words::new(&app.prefs.ui_language)", self.overview)
        for key in ("Choose {service}", "Switch team to {service}"):
            self.assertIn(f'words.text("{key}").replace("{{service}}", adaptive::label(p))', self.overview)
            for service in ("Antigravity Neon", "Claude", "Codex"):
                labels = [text.replace("{service}", service) for text in self.messages[key]]
                self.assertTrue(all(label.count(service) == 1 for label in labels))
                self.assertGreaterEqual(len(set(labels)), 16)
                if key == "Choose {service}":
                    self.assertEqual(labels[self.languages.index("sv")], f"Välj {service}")

    def test_how_work_is_split_is_clear_in_every_language(self) -> None:
        explanation = [key for key in self.labels(self.overview) if "{service}" in key and "DeepSeek Flash" in key]
        self.assertEqual(len(explanation), 1)
        for value in self.messages[explanation[0]]:
            self.assertEqual(value.count("DeepSeek Flash"), 1)
            self.assertEqual(value.count("Anton"), 1)

    def test_provider_and_project_controls_follow_language_changes(self) -> None:
        visible = self.labels(self.overview)
        queue = self.labels((APP / "night.rs").read_text(encoding="utf-8"))
        self.assertIn("app.go(crate::app::Route::Night)", self.overview)
        for key, swedish in [
            ("Subscriptions and usage", "Abonnemang och förbrukning"),
            ("Planning and review for new coding teams", "Planering och granskning för nya kodteam"),
            ("Project tools", "Projektverktyg"),
            ("Model history", "Modellhistorik"),
            ("No reviewed Go runs yet.", "Inga bedömda Go-körningar ännu."),
            ("Save project memory", "Spara projektminne"),
            ("Queue night task", "Köa nattuppdrag"),
            ("Remove from queue", "Ta bort ur kön"),
        ]:
            with self.subTest(key=key):
                self.assertIn(key, queue if key == "Remove from queue" else visible)
                self.assertEqual(self.messages[key][self.languages.index("sv")], swedish)
                self.assertGreaterEqual(len(set(self.messages[key])), 14)
        self.assertNotRegex(self.overview, r'\b(?:title|heading|secondary|hint_text|small)\("')

    def test_usage_summary_and_quota_windows_keep_values(self) -> None:
        source = (APP / "settings.rs").read_text(encoding="utf-8")
        usage = source.split("fn usage(", 1)[1].split("fn providers(", 1)[0]
        labels = self.labels(usage)
        for key in ("Refresh", "Checking quotas…", "Signed out", "Not installed",
                    "Checked {time}", "{percent}% remaining", "Reset. Updates on the next turn.",
                    "Monthly budget across services · {spent} of {total}"):
            self.assertIn(key, labels)
        swedish = self.languages.index("sv")
        remaining = self.messages["{percent}% remaining"][swedish]
        self.assertEqual(remaining.format(percent=78), "78 % kvar")
        budget = self.messages["Monthly budget across services · {spent} of {total}"][swedish]
        self.assertEqual(budget.format(spent="$25.00", total="$50"), "Total månadsbudget (alla tjänster): $25.00 av $50")

    def test_known_usage_notes_can_be_read_in_each_language(self) -> None:
        path = APP / "settings" / "limit_words.rs"
        self.assertTrue(path.is_file(), "No display mapping for persisted quota notes")
        labels = self.labels(path.read_text(encoding="utf-8"))
        for key in ("Weekly limit", "Monthly limit", "{count}-hour limit", "{count}-day limit",
                    "Resets in {duration}", "OpenCode rejected the API key."):
            self.assertIn(key, labels)
        settings = (APP / "settings.rs").read_text(encoding="utf-8")
        for call in ("note", "window", "reset"):
            self.assertIn(f"limit_words::{call}(", settings)
        hint = "Add OPENCODE_API_KEY to Anton’s key vault to see Go quotas."
        self.assertIn(hint, labels)
        for text in self.messages[hint]:
            self.assertEqual(text.count("OPENCODE_API_KEY"), 1)

    def test_provider_help_preserves_service_names_and_model_selection(self) -> None:
        source = (APP / "settings.rs").read_text(encoding="utf-8")
        providers = source.split("fn providers(", 1)[1].split("fn accounts(", 1)[0]
        self.assertNotIn("Hydrogen", providers)
        self.assertNotIn("sandlåda", providers)
        labels = self.labels(providers)
        for key in ("Check again", "Sign in…", "Checking"):
            self.assertIn(key, labels)
        for provider, names in [
            ("Claude", ["Claude"]),
            ("Codex", ["Codex", "ChatGPT"]),
            ("OpenCode", ["OpenCode", "DeepSeek Flash", "OpenRouter"]),
            ("Antigravity", ["Antigravity", "Gemini 4 Neon"]),
        ]:
            with self.subTest(provider=provider):
                self.assertIn(f"Provider::{provider} => words.text(", providers)
                explanation = [label for label in labels if names[0] in label]
                self.assertEqual(len(explanation), 1)
                for text in self.messages[explanation[0]]:
                    self.assertNotIn("Hydrogen", text)
                    for name in names:
                        self.assertIn(name, text)

    def test_provider_readiness_and_retry_are_localized(self) -> None:
        source = (APP / "settings.rs").read_text(encoding="utf-8")
        login = source.split("fn login_line(", 1)[1].split("fn usage(", 1)[0]
        labels = self.labels(login)
        for key in ("Not responding", "Try again", "Checking", "Not installed",
                    "Signed in", "Signed out", "Sign-in status unknown", "Install"):
            self.assertIn(key, labels)
        hint = "Install Google Antigravity, run {install}, then open {app} to sign in."
        self.assertIn(hint, labels)
        for template in self.messages[hint]:
            rendered = template.format(install="agy install", app="agy")
            self.assertIn("Google Antigravity", rendered)
            self.assertEqual(rendered.count("agy install"), 1)

    def test_account_controls_follow_the_language_selection(self) -> None:
        source = (APP / "settings.rs").read_text(encoding="utf-8")
        page = source.split("fn accounts(", 1)[1].split("fn keys(", 1)[0]
        labels = self.labels(page)
        for key in ("Add account", "Default", "Sign in…", "Check again", "Remove account",
                    "Name", "Save and sign in", "Enter an account name first."):
            self.assertIn(key, labels)
        self.assert_shared_cancel(page)
        self.assertIn('words.text("Add account")', page.split("pub fn add_account_dialog(", 1)[1])
        self.assertIn("Words::new(&app.prefs.ui_language)", page)

    def test_removing_an_account_explains_the_review_consequence(self) -> None:
        source = (APP / "settings.rs").read_text(encoding="utf-8")
        accounts = source.split("fn accounts(", 1)[1].split("pub fn add_account_dialog(", 1)[0]
        labels = self.labels(accounts)
        title = "Remove {account}?"
        warning = ("Agents switch to the default account. Sign-in files stay on this computer. "
                   "If a coding team uses this account for reviews, pending reviews restart.")
        self.assertIn(title, labels)
        self.assertIn(warning, labels)
        for text in self.messages[title]:
            self.assertEqual(text.format(account="QA · 3").count("QA · 3"), 1)
        self.assertIn("granskningar", self.messages[warning][self.languages.index("sv")])
        self.assertIn("ConfirmAction::DeleteAccount", accounts)

    def test_failed_account_setup_surfaces_the_error_before_sign_in(self) -> None:
        source = (APP / "settings.rs").read_text(encoding="utf-8")
        dialog = source.split("pub fn add_account_dialog(", 1)[1].split("fn keys(", 1)[0]
        self.assertNotIn("create_dir_all(&dir).is_ok()", dialog)
        self.assertIn("account::save(", dialog)
        self.assertLess(dialog.index("app.act("), dialog.index("app.login("))
        self.assertLess(dialog.index("app.login("), dialog.index("Some(Dialog::AddAccount"))
        module = (APP / "settings" / "account.rs").read_text(encoding="utf-8")
        labels = self.labels(module)
        for key in ("Could not create the account folder.", "Could not save the account."):
            self.assertIn(key, labels)
        self.assertLess(module.index("create_dir_all("), module.index("store.add_account("))

    def test_api_key_controls_explain_consent_without_unmasking_values(self) -> None:
        source = (APP / "settings.rs").read_text(encoding="utf-8")
        page = source.split("fn keys(", 1)[1].split("fn migrate(", 1)[0]
        labels = self.labels(page)
        for key in ("Add key", "Remove key", "Remove {key}?", "Share with agents",
                    "Share this key with agents when they run", "Add API key", "Key name",
                    "Value", "Save encrypted", "Key saved and encrypted."):
            self.assertIn(key, labels)
        self.assert_shared_cancel(page)
        self.assertIn("&k.masked", page)
        self.assertIn("singleline(&mut value).password(true)", page)
        self.assertIn("attach_secret(resp, &mut value)", page)
        self.assertIn("s.set_secret_share(&id, share)", page)
        self.assertIn("jarvis_core::secrets::seal(value.trim())", page)
        self.assertIn("jarvis_core::secrets::mask(value.trim())", page)
        self.assertIn("ConfirmAction::DeleteKey", page)

    def test_billing_warning_matches_the_saved_name_and_appears_in_both_views(self) -> None:
        source = (APP / "settings.rs").read_text(encoding="utf-8")
        page = source.split("fn keys(", 1)[1].split("fn migrate(", 1)[0]
        self.assertIn("changes_billing(name.trim())", page)
        self.assertIn("put_secret(name.trim()", page)
        self.assertIn("billing_notice(words, &k.name)", page)
        self.assertIn("billing_notice(words, &name)", page)
        warning = "Agents use a shared key instead of your subscription, billed for each use, only while “Other API keys” is set to Automatic under Subscriptions."
        self.assertIn(warning, self.labels(page))
        for value in self.messages[warning]:
            self.assertIn("API", value)
        self.assertIn("abonnemang", self.messages[warning][self.languages.index("sv")])

    def test_key_name_guidance_preserves_the_environment_variable_example(self) -> None:
        source = (APP / "settings.rs").read_text(encoding="utf-8")
        dialog = source.split("pub fn add_key_dialog(", 1)[1].split("fn migrate(", 1)[0]
        self.assertIn("Words::new(&app.prefs.ui_language)", dialog)
        labels = self.labels(dialog)
        for key in ("Enter a name and a value.", "Enter a value.", "Correct the key name first."):
            self.assertIn(key, labels)
        for key in ("For example, DEEPSEEK_API_KEY or EMAIL_PASSWORD",
                    "Use an environment variable name such as DEEPSEEK_API_KEY."):
            self.assertIn(key, labels)
            for value in self.messages[key]:
                self.assertEqual(value.count("DEEPSEEK_API_KEY"), 1)
