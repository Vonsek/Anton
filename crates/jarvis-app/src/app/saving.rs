//! The settings window writes only what the owner changed. A choice is saved at once
//! and goes back if that fails. Typed text is saved after a short rest and never dropped.
use super::JarvisApp;
use jarvis_core::prefs::Prefs;
use std::time::{Duration, Instant};

const REST: Duration = Duration::from_millis(500);
const AGAIN: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct Saving {
    /// The settings as last read or written. A save writes the difference from these.
    saved: Prefs,
    /// Text that is on screen but not yet in the database.
    typed: Option<Typed>,
    /// Why the settings could not be read at start.
    pub(crate) problem: Option<String>,
    /// Fields from another version of Anton, kept as they are in the database.
    unknown: Vec<String>,
    read_again: Option<Instant>,
    phone_waits: bool,
    #[cfg(any(test, feature = "desktop-probe"))]
    quiet: bool,
}

struct Typed {
    prefs: Prefs,
    due: Instant,
    told: bool,
}

impl JarvisApp {
    /// Merge this permission alone. Adopting all preferences would discard unsaved text.
    #[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
    pub(crate) fn refresh_project_advice(&mut self) -> Option<bool> {
        let (stored, unknown) = Prefs::read_with_unknown(&self.store).ok()?;
        if unknown.iter().any(|key| key == "project_advice") { return None; }
        let previous = self.saving.saved.project_advice;
        // Keep a local edit and the rollback copy of a pending save in sync with its baseline.
        if self.prefs.project_advice == previous {
            self.prefs.project_advice = stored.project_advice;
        }
        if let Some(typed) = self.saving.typed.as_mut() {
            if typed.prefs.project_advice == previous {
                typed.prefs.project_advice = stored.project_advice;
            }
        }
        self.saving.saved.project_advice = stored.project_advice;
        Some(stored.project_advice)
    }

    /// Reads the settings. If that fails nothing is written, and Anton keeps trying.
    pub(super) fn read_prefs(&mut self) {
        match Prefs::read_with_unknown(&self.store) {
            Ok((prefs, unknown)) => {
                if !unknown.is_empty() && unknown != self.saving.unknown {
                    self.toast_info("Några inställningar kommer från en annan version av Anton. De är kvar men används inte.");
                }
                self.saving.unknown = unknown;
                self.adopt(prefs);
            }
            Err(error) => {
                if self.saving.problem.is_none() {
                    self.toast_err(format!("Inställningarna kunde inte läsas. Inget har ändrats. {error:#}"));
                    self.prefs = Prefs::load(&self.store);
                    self.saving.saved = self.prefs.clone();
                }
                self.saving.problem = Some(format!("{error:#}"));
                self.saving.read_again = Some(Instant::now() + AGAIN);
            }
        }
    }

    /// Tests and screenshots: no background computer checks, no speech, no Windows toasts.
    #[cfg(any(test, feature = "desktop-probe"))]
    pub(crate) fn quiet_prefs(&mut self) {
        self.prefs.pc_watch = false;
        self.prefs.speak_replies = false;
        self.prefs.desktop_notifications = false;
        self.saving.saved = self.prefs.clone();
        self.saving.quiet = true;
    }

    #[cfg_attr(not(any(test, feature = "desktop-probe")), allow(unused_mut))]
    fn adopt(&mut self, mut prefs: Prefs) {
        #[cfg(any(test, feature = "desktop-probe"))]
        if self.saving.quiet {
            prefs.pc_watch = self.prefs.pc_watch;
            prefs.speak_replies = self.prefs.speak_replies;
            prefs.desktop_notifications = self.prefs.desktop_notifications;
        }
        self.prefs = prefs.clone();
        self.saving.saved = prefs;
        self.saving.typed = None;
        self.saving.problem = None;
        self.saving.read_again = None;
    }

    /// Saves a choice at once. If that fails, the choice goes back and typed text stays.
    pub fn save_prefs(&mut self) -> bool {
        let result = self.prefs.save_desktop(&self.saving.saved, &self.store);
        match self.act(result) {
            Some(saved) => {
                self.adopt(saved);
                true
            }
            None => {
                self.prefs = self.saving.typed.as_ref().map_or(&self.saving.saved, |t| &t.prefs).clone();
                false
            }
        }
    }

    /// A choice that nothing else waits for. A busy database only delays it: it stays on screen and
    /// is saved like typed text.
    pub(crate) fn save_choice(&mut self) {
        match self.prefs.save_desktop(&self.saving.saved, &self.store) {
            Ok(saved) => self.adopt(saved),
            Err(error) if error.to_string() == jarvis_core::store::NOT_SAVED => self.save_prefs_soon(),
            Err(_) => { self.save_prefs(); }
        }
    }

    /// Text and sliders: saves once the owner has rested for a moment.
    pub(crate) fn save_prefs_soon(&mut self) {
        let told = self.saving.typed.as_ref().is_some_and(|t| t.told);
        self.saving.typed = Some(Typed { prefs: self.prefs.clone(), due: Instant::now() + REST, told });
    }

    /// For a settings page whose controls changed in this frame.
    pub(crate) fn keep_prefs(&mut self, ctx: &egui::Context) {
        if ctx.text_edit_focused() || ctx.input(|i| i.pointer.any_down()) {
            self.save_prefs_soon();
        } else {
            self.save_choice();
        }
    }

    pub(crate) fn settle_prefs(&mut self) {
        let now = Instant::now();
        if self.saving.typed.as_ref().is_some_and(|t| now >= t.due) {
            self.write_typed();
        } else if self.saving.typed.is_none() && self.saving.read_again.is_some_and(|at| now >= at) {
            self.saving.read_again = None;
            if self.saving.problem.is_some() {
                self.read_prefs();
            }
            if self.saving.problem.is_none() && std::mem::take(&mut self.saving.phone_waits) {
                self.start_phone_app();
            }
        }
    }

    /// Retries a failed write without a new warning each time, and keeps the text on screen.
    fn write_typed(&mut self) -> bool {
        match self.prefs.save_desktop(&self.saving.saved, &self.store) {
            Ok(saved) => {
                self.adopt(saved);
                if self.saving.phone_waits {
                    self.saving.read_again = Some(Instant::now());
                }
                true
            }
            Err(error) => {
                let mut first = false;
                if let Some(typed) = &mut self.saving.typed {
                    typed.due = Instant::now() + AGAIN;
                    first = !std::mem::replace(&mut typed.told, true);
                }
                if first {
                    self.toast_err(format!("Det du skrev är inte sparat än. Anton försöker igen. {error:#}"));
                }
                false
            }
        }
    }

    /// The window is closing: the last typed text gets a second to reach the database. A fault that
    /// does not pass must not take the time from all that comes after it.
    pub(super) fn flush_prefs(&mut self, until: Instant) {
        let last = until.min(Instant::now() + Duration::from_secs(1));
        while self.saving.typed.is_some() && !self.write_typed() && Instant::now() < last {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The phone key can be made only when the saved settings are known.
    pub(super) fn phone_key_ready(&mut self) -> bool {
        if self.saving.problem.is_none() {
            if self.prefs.mobile_token.len() >= 20 {
                return true;
            }
            if self.saving.unknown.iter().any(|field| field == "mobile_token") {
                return false;
            }
            self.prefs.ensure_mobile_token();
            if self.save_prefs() {
                return true;
            }
        }
        self.saving.phone_waits = true;
        self.saving.read_again = Some(Instant::now() + AGAIN);
        false
    }

    /// Shown in General while the saved settings cannot be read.
    pub(crate) fn prefs_problem(&mut self, ui: &mut egui::Ui) {
        use crate::language::tr;
        let Some(problem) = self.saving.problem.clone() else { return };
        ui.colored_label(crate::theme::pal().red, tr("Inställningarna kunde inte läsas. Inget har ändrats."));
        ui.label(crate::language::tr_text(&problem));
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("Försök igen")).clicked() {
                self.read_prefs();
            }
            if problem.contains(jarvis_core::prefs::UNREADABLE)
                && ui.button(tr("Återställ inställningarna (en kopia sparas)")).clicked()
            {
                let restored = Prefs::start_over(&self.store);
                if let Some(prefs) = self.act(restored) {
                    self.adopt(prefs);
                }
            }
        });
        ui.add_space(crate::theme::S3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarvis_core::{store::Store, supervisor::Supervisor};
    use std::sync::Arc;

    fn app(dir: &std::path::Path) -> JarvisApp {
        let sup = Supervisor::new(dir.join("jarvis.db"), dir.into(), "fixture".into(), Arc::new(|_| None));
        JarvisApp::headless(&egui::Context::default(), dir.into(), sup).unwrap()
    }

    fn due_now(app: &mut JarvisApp) {
        app.saving.typed.as_mut().unwrap().due = Instant::now();
    }

    #[test]
    fn a_setting_changed_elsewhere_survives_a_save_in_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let phone = Store::open(&dir.path().join("jarvis.db")).unwrap();
        Prefs::change(&phone, |p| p.house_rules = "From the phone".into()).unwrap();
        app.prefs.ui_scale = 1.25;
        assert!(app.save_prefs());
        let saved = Prefs::read(&app.store).unwrap();
        assert_eq!((saved.house_rules.as_str(), saved.ui_scale), ("From the phone", 1.25));
        assert_eq!(app.prefs.house_rules, "From the phone", "the window shows what is saved");
    }

    #[test]
    fn typed_text_stays_through_a_busy_database_and_is_saved_later() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let writer = rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        app.prefs.house_rules = "A long rule".into();
        app.save_prefs_soon();
        app.toasts.clear();
        for _ in 0..3 {
            due_now(&mut app);
            app.settle_prefs();
        }
        assert_eq!(app.prefs.house_rules, "A long rule");
        assert_eq!(app.toasts.len(), 1, "one warning, not one per attempt");

        app.prefs.reduce_motion = !app.prefs.reduce_motion;
        let choice = app.prefs.reduce_motion;
        assert!(!app.save_prefs());
        assert_eq!(app.prefs.house_rules, "A long rule", "a failed choice must not take the text with it");
        assert_ne!(app.prefs.reduce_motion, choice);

        writer.execute_batch("ROLLBACK").unwrap();
        due_now(&mut app);
        app.settle_prefs();
        assert_eq!(Prefs::read(&app.store).unwrap().house_rules, "A long rule");
    }

    #[test]
    fn a_choice_waits_for_a_busy_database_instead_of_going_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let writer = rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let choice = !app.prefs.reduce_motion;
        app.prefs.reduce_motion = choice;
        app.toasts.clear();
        app.keep_prefs(&egui::Context::default());
        assert_eq!(app.prefs.reduce_motion, choice);
        assert!(app.toasts.is_empty());
        writer.execute_batch("ROLLBACK").unwrap();
        due_now(&mut app);
        app.settle_prefs();
        assert_eq!(Prefs::read(&app.store).unwrap().reduce_motion, choice);
    }

    #[test]
    fn text_typed_just_before_closing_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.prefs.house_rules = "Last words".into();
        app.save_prefs_soon();
        app.flush_prefs(Instant::now() + Duration::from_secs(60));
        assert_eq!(Prefs::read(&app.store).unwrap().house_rules, "Last words");
    }

    #[test]
    fn damaged_settings_stay_until_the_owner_restores_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.store.set_meta("prefs", "{damaged").unwrap();
        app.read_prefs();
        assert!(app.saving.problem.is_some());
        app.prefs.mobile_on = true;
        app.prefs.mobile_token.clear();
        assert!(!app.phone_key_ready(), "no new phone key without the saved settings");
        assert!(!app.save_prefs());
        assert_eq!(app.store.read_meta("prefs").unwrap().as_deref(), Some("{damaged"));
    }

    #[test]
    fn a_phone_key_from_another_version_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.store.set_meta("prefs", r#"{"mobile_on":true,"mobile_token":{"next":"format"}}"#).unwrap();
        app.read_prefs();
        assert!(app.saving.problem.is_none());
        assert!(!app.phone_key_ready());
        assert!(app.store.read_meta("prefs").unwrap().unwrap().contains("next"));
    }
}
