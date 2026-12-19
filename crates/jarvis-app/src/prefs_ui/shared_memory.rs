//! Shared owner actions run against the exact row the owner saw. Reads and
//! the existing shared search stay separate from the direct conversation.
use crate::{app::JarvisApp, language::Words, theme::*};
use jarvis_core::{
    memory::{owner, Memory},
    store::Store,
};
use std::sync::{mpsc, Arc, Mutex};

enum Change {
    Pin(bool),
    Forget,
    Correct(String),
}

struct Draft {
    original: Memory,
    text: String,
}

struct Pending {
    id: String,
    result: mpsc::Receiver<anyhow::Result<bool>>,
    success: &'static str,
}

#[derive(Default)]
pub(super) struct State {
    draft: Option<Draft>,
    pending: Option<Pending>,
    revision: u64,
}

pub(super) fn state(ui: &mut egui::Ui, scope: egui::Id) -> Arc<Mutex<State>> {
    ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Arc<Mutex<State>>>(scope)
            .clone()
    })
}

impl State {
    fn submit(&mut self, app: &JarvisApp, ui: &egui::Ui, shown: Memory, change: Change) {
        if self.pending.is_some() {
            return;
        }
        let success = match change {
            Change::Pin(true) => "Minnet är fäst",
            Change::Pin(false) => "Minnet är lösgjort",
            Change::Forget => "Minnet är glömt",
            Change::Correct(_) => "Minnet är rättat",
        };
        let (sender, result) = mpsc::channel();
        self.pending = Some(Pending {
            id: shown.id.clone(),
            result,
            success,
        });
        let path = app.store.path().to_owned();
        let ctx = ui.ctx().clone();
        // Keep the worker away from the editor lock while SQLite waits for a writer.
        app.sup.spawn_worker(move || {
            let result = Store::open_delivery(&path, Arc::default()).and_then(|db| match change {
                Change::Pin(on) => owner::pin(&db, &shown, on),
                Change::Forget => owner::forget(&db, &shown),
                Change::Correct(text) => owner::correct(&db, &shown, &text),
            });
            if sender.send(result).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    pub(super) fn poll(&mut self, app: &mut JarvisApp) {
        let Some(pending) = &self.pending else { return };
        let failed = Words::new(&app.prefs.ui_language)
            .text("Could not save this change. Check the latest note and try again.");
        let result = match pending.result.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("{failed}")),
            Ok(result) => result,
        };
        if let Some(changed) = app.act(result) {
            if changed {
                app.toast(pending.success);
                if self.editing(&pending.id) {
                    self.draft = None;
                }
            } else {
                app.toast_err(failed);
            }
        }
        self.pending = None;
    }

    pub(super) fn editing(&self, id: &str) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|draft| draft.original.id == id)
    }

    pub(super) fn buttons(&mut self, app: &JarvisApp, ui: &mut egui::Ui, note: &Memory) {
        let ready = self.pending.is_none();
        if ui
            .add_enabled(ready && self.draft.is_none(), secondary("Rätta"))
            .clicked()
        {
            self.revision += 1;
            self.draft = Some(Draft {
                original: note.clone(),
                text: note.text.clone(),
            });
        }
        // Never retire the note under an open editor. Other rows remain usable.
        let enabled = ready && !self.editing(&note.id);
        let pin = if note.pinned { "Lös upp" } else { "Fäst" };
        if ui.add_enabled(enabled, secondary(pin)).clicked() {
            self.submit(app, ui, note.clone(), Change::Pin(!note.pinned));
        }
        if ui.add_enabled(enabled, secondary("Glöm")).clicked() {
            self.submit(app, ui, note.clone(), Change::Forget);
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.id == note.id)
        {
            ui.spinner();
        }
    }

    pub(super) fn keep_unlisted_draft(
        &mut self,
        app: &JarvisApp,
        ui: &mut egui::Ui,
        rows: &[Memory],
    ) {
        let Some(draft) = &self.draft else { return };
        if !rows.iter().any(|row| row.id == draft.original.id) {
            // Search and concurrent removal can both hide the source card.
            // Keep the draft available for copying or cancellation.
            ui.label(small(&draft.original.text));
            self.editor(app, ui);
        }
    }

    pub(super) fn editor(&mut self, app: &JarvisApp, ui: &mut egui::Ui) {
        let Some(draft) = &mut self.draft else { return };
        let ready = self.pending.is_none();
        let field = egui::TextEdit::singleline(&mut draft.text)
            .id(ui
                .scope_id()
                .with((app.store.path(), &draft.original.id, self.revision)))
            .desired_width(ui.available_width())
            .hint_text("Skriv den rättade texten");
        let response = ui.add_enabled(ready, field);
        if ready {
            crate::text_menu::attach(response, &mut draft.text);
        }
        let (save, cancel) = ui
            .horizontal(|ui| {
                let save = ui.add_enabled(ready, primary("Spara")).clicked();
                let cancel = ui.add_enabled(ready, secondary("Avbryt")).clicked();
                (save, cancel)
            })
            .inner;
        if save {
            let shown = draft.original.clone();
            let text = draft.text.clone();
            self.submit(app, ui, shown, Change::Correct(text));
        } else if cancel {
            self.draft = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::{JarvisApp, ToastKind};
    use egui::accesskit::Role;
    use egui_kittest::{kittest::Queryable, Harness};
    use jarvis_core::{memory, supervisor::Supervisor};
    use rusqlite::Connection;
    use std::{
        path::Path,
        sync::{mpsc, Arc},
        thread,
        time::{Duration, Instant},
    };

    type Page = Harness<'static, JarvisApp>;

    fn open(dir: &Path, notes: &[&str]) -> Page {
        let sup = Supervisor::new(
            dir.join("jarvis.db"),
            dir.to_owned(),
            "fixture".into(),
            Arc::new(|_| None),
        );
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.to_owned(), sup).unwrap();
        app.prefs.ui_language = "en".into();
        for note in notes {
            assert!(memory::remember(&app.store, note, "lead").unwrap());
        }
        let mut page = Harness::builder()
            .with_size(egui::vec2(830., 850.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app| super::super::memory(app, ui), app);
        page.run_steps(3);
        page
    }

    fn click(page: &mut Page, label: &str) {
        page.get_by_label(label).click();
        page.run_steps(3);
    }

    fn feedback(page: &mut Page, expected: ToastKind) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while page.state().toasts.is_empty() {
            assert!(Instant::now() < deadline, "Missing shared memory feedback");
            page.step();
            thread::yield_now();
        }
        let feedback = std::mem::take(&mut page.state_mut().toasts);
        assert_eq!(feedback.len(), 1);
        assert!(
            feedback[0].kind == expected,
            "Unexpected shared memory feedback: {}",
            feedback[0].text
        );
        if expected == ToastKind::Error {
            assert_eq!(
                feedback[0].text,
                "Could not save this change. Check the latest note and try again."
            );
        }
        page.run_steps(3);
    }

    fn edit_first(page: &mut Page, original: &str) -> String {
        page.get_all_by_label("Rätta").next().unwrap().click();
        page.run_steps(3);
        page.get_all_by_role(Role::TextInput)
            .find(|node| node.value().as_deref() == Some(original))
            .unwrap()
            .focus();
        page.run_steps(2);
        page.input_mut().events.push(egui::Event::Text("!".into()));
        page.run_steps(3);
        page.get_all_by_role(Role::TextInput)
            .filter_map(|node| node.value())
            .find(|value| value.contains(original) && value.contains('!'))
            .unwrap()
    }

    fn click_with_writer(page: &mut Page, label: &str) {
        let db = Connection::open(page.state().store.path()).unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (release, held) = mpsc::channel();
        let writer = thread::spawn(move || {
            // Release early only after the UI has handled the click. The timeout
            // lets a blocking implementation return so the test can explain why.
            let responsive = held.recv_timeout(Duration::from_secs(2)).is_ok();
            db.execute_batch("COMMIT").unwrap();
            responsive
        });
        let start = Instant::now();
        click(page, label);
        let elapsed = start.elapsed();
        let sent = release.send(()).is_ok();
        let responsive = writer.join().unwrap();
        eprintln!("Shared memory, {label} and three UI steps with a writer: {elapsed:?}");
        assert!(
            sent && responsive,
            "{label} blocked on the profile writer for {elapsed:?}"
        );
        assert!(
            page.state().toasts.is_empty(),
            "Reported success before the transaction could commit"
        );
        feedback(page, ToastKind::Ok);
    }

    #[test]
    fn shared_owner_writes_do_not_wait_for_profile_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["Original rule"]);
        click_with_writer(&mut page, "Fäst");
        assert!(memory::all(&page.state().store).unwrap()[0].pinned);
        click_with_writer(&mut page, "Lös upp");
        assert!(!memory::all(&page.state().store).unwrap()[0].pinned);
        let draft = edit_first(&mut page, "Original rule");
        click_with_writer(&mut page, "Spara");
        assert_eq!(memory::all(&page.state().store).unwrap()[0].text, draft);
        click_with_writer(&mut page, "Glöm");
        assert!(memory::all(&page.state().store).unwrap().is_empty());
    }

    #[test]
    fn shared_stale_correction_keeps_newer_text_and_owner_draft() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["Earlier guidance"]);
        let original = memory::all(&page.state().store).unwrap().remove(0);
        let draft = edit_first(&mut page, &original.text);
        assert!(memory::correct(
            &page.state().store,
            &original.id,
            "Current guidance",
            "user"
        )
        .unwrap());
        page.run_steps(3);
        click(&mut page, "Spara");
        feedback(&mut page, ToastKind::Error);
        assert_eq!(
            memory::all(&page.state().store).unwrap()[0].text,
            "Current guidance"
        );
        assert!(page
            .get_all_by_role(Role::TextInput)
            .any(|node| node.value().as_deref() == Some(draft.as_str())));
        assert!(memory::forget_id(&page.state().store, &original.id).unwrap());
        page.run_steps(3);
        assert!(page
            .get_all_by_role(Role::TextInput)
            .any(|node| node.value().as_deref() == Some(draft.as_str())));
        click(&mut page, "Avbryt");
        assert!(page.query_by_label("Spara").is_none());
        assert!(memory::all(&page.state().store).unwrap().is_empty());
    }

    #[test]
    fn shared_ignored_pin_and_forget_are_not_reported_as_success() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["This row stays"]);
        let db = Connection::open(page.state().store.path()).unwrap();
        db.execute_batch("CREATE TRIGGER ignore_change BEFORE UPDATE ON memories BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        for label in ["Fäst", "Glöm"] {
            click(&mut page, label);
            feedback(&mut page, ToastKind::Error);
            assert!(!memory::all(&page.state().store).unwrap()[0].pinned);
        }
    }

    #[test]
    fn shared_forget_preserves_another_open_draft() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["Remove this fact", "Keep this rule"]);
        let draft = edit_first(&mut page, "Keep this rule");
        page.get_all_by_label("Glöm").nth(1).unwrap().click();
        page.run_steps(3);
        feedback(&mut page, ToastKind::Ok);
        let rows = memory::all(&page.state().store).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "Keep this rule");
        assert!(page
            .get_all_by_role(Role::TextInput)
            .any(|node| node.value().as_deref() == Some(draft.as_str())));
    }
}
