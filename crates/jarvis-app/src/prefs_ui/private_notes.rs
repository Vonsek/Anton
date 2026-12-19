//! Owner controls for the direct conversation. The private page must never
//! enter the shared memory search, source lookup or edit paths.
use crate::{app::JarvisApp, language::Words, theme::*};
use jarvis_core::{
    assistant,
    memory::private::{self, Note, MAX_NOTE_CHARS},
    model::USER,
    store::Store,
};
use std::{
    path::Path,
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

const PAGE_SIZE: usize = 8;

enum Change {
    Save(Option<Note>, String),
    TogglePin(Note),
    Forget(Note),
}

enum Receipt {
    Saved(String),
    PinUpdated(String),
    Forgotten,
}

impl Change {
    fn apply(self, path: &Path) -> anyhow::Result<Receipt> {
        let db = Store::open_delivery(path, Arc::default())?;
        Ok(match self {
            Self::Save(original, text) => {
                let saved = match original {
                    Some(note) => private::correct(&db, &note, &text)?,
                    None => private::add(&db, &text)?,
                };
                Receipt::Saved(saved.id)
            }
            Self::TogglePin(note) => {
                Receipt::PinUpdated(private::pin(&db, &note, !note.pinned)?.id)
            }
            Self::Forget(note) => {
                private::forget(&db, &note)?;
                Receipt::Forgotten
            }
        })
    }
}

/// A failed refresh must not turn a committed save into a retry.
struct Reply {
    write: Option<anyhow::Result<Receipt>>,
    notes: anyhow::Result<Vec<Note>>,
}

#[derive(Default)]
struct Panel {
    visible: bool,
    last_frame: u64,
    pending: Option<mpsc::Receiver<Reply>>,
    notes: Option<Vec<Note>>,
    write_ok: Option<bool>,
    page: usize,
    draft: String,
    edit: Option<(Note, String)>,
    focus_editor: bool,
    revision: u64,
}

/// Returns true when this frame belongs to the private page.
pub(super) fn show(app: &JarvisApp, ui: &mut egui::Ui) -> bool {
    let words = Words::new(&app.prefs.ui_language);
    let id = ui.scope_id().with(("private-notes", app.store.path()));
    let state = ui.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<Panel>>>(id).clone());
    // The worker never takes this lock. It only sends a result to the UI.
    let mut panel = state.lock().unwrap_or_else(|e| e.into_inner());
    let frame = ui.ctx().cumulative_frame_nr();
    if frame.saturating_sub(panel.last_frame) > 1 {
        panel.visible = false;
    }
    panel.last_frame = frame;
    panel.poll();
    let changed = super::segmented(
        ui,
        &mut panel.visible,
        &[
            (false, words.text("Shared memory")),
            (true, words.text("Private notes")),
        ],
    );
    ui.add_space(S3);
    if !panel.visible {
        panel.notes = None;
        return false;
    }
    if changed {
        panel.page = 0;
        panel.start(app, ui, None);
    }
    panel.draw(app, ui, words, id);
    true
}

impl Panel {
    fn start(&mut self, app: &JarvisApp, ui: &egui::Ui, change: Option<Change>) {
        if self.pending.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        self.pending = Some(receiver);
        self.write_ok = None;
        let path = app.store.path().to_owned();
        let ctx = ui.ctx().clone();
        app.sup.spawn_worker(move || {
            let write = change.map(|action| action.apply(&path));
            let notes = Store::open_reader(&path, Duration::from_millis(150))
                .and_then(|db| private::all(&db));
            if sender.send(Reply { write, notes }).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    fn poll(&mut self) {
        let Some(pending) = &self.pending else { return };
        let reply = match pending.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending = None;
                self.notes = None;
                return;
            }
            Ok(reply) => reply,
        };
        self.pending = None;
        self.write_ok = reply.write.as_ref().map(Result::is_ok);
        let target = match reply.write {
            Some(Ok(Receipt::Saved(id))) => {
                if self.edit.take().is_none() {
                    self.draft.clear();
                }
                self.revision += 1;
                Some(id)
            }
            Some(Ok(Receipt::PinUpdated(id))) => Some(id),
            _ => None,
        };
        // Surface failures without copying private text or database paths to logs.
        self.notes = reply.notes.ok();
        if let Some(notes) = &self.notes {
            self.page = target
                .and_then(|id| notes.iter().position(|note| note.id == id))
                .map(|index| index / PAGE_SIZE)
                .unwrap_or_else(|| self.page.min(notes.len().saturating_sub(1) / PAGE_SIZE));
        }
    }

    fn editor(&mut self, ui: &mut egui::Ui, words: Words, id: egui::Id) -> (bool, Option<Change>) {
        let busy = self.pending.is_some();
        let editing = self.edit.is_some();
        let draft = match &mut self.edit {
            Some((_, text)) => text,
            None => &mut self.draft,
        };
        let field = ui.add_enabled(
            !busy,
            egui::TextEdit::multiline(draft)
                .id(id.with(self.revision))
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .hint_text(words.text("Write a private note")),
        );
        if !busy {
            if self.focus_editor {
                field.request_focus();
                field.scroll_to_me(Some(egui::Align::Center));
                self.focus_editor = false;
            }
            if crate::text_menu::attach(field, draft).changed() {
                self.write_ok = None;
            }
        }
        let count = draft.trim().chars().count();
        let valid = (1..=MAX_NOTE_CHARS).contains(&count);
        let mut change = None;
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            let save = if editing {
                words.text("Save changes")
            } else {
                words.text("Save")
            };
            if ui
                .add_enabled(!busy && valid && self.notes.is_some(), primary(save))
                .clicked()
            {
                change = Some(match &self.edit {
                    Some((original, text)) => Change::Save(Some(original.clone()), text.clone()),
                    None => Change::Save(None, self.draft.clone()),
                });
            }
            if editing && ui.add_enabled(!busy, ghost(words.text("Cancel"))).clicked() {
                self.edit = None;
                self.revision += 1;
                self.write_ok = None;
            }
            let budget = small(format!("{count} / {MAX_NOTE_CHARS}"));
            ui.label(if count > MAX_NOTE_CHARS {
                budget.color(pal().red)
            } else {
                budget
            });
            refresh = ui
                .add_enabled(!busy, ghost(words.text("Refresh")))
                .clicked();
            if busy {
                ui.spinner();
            } else if self.write_ok == Some(true) {
                ui.label(small(words.text("Done")));
            }
        });
        (refresh, change)
    }

    fn draw(&mut self, app: &JarvisApp, ui: &mut egui::Ui, words: Words, id: egui::Id) {
        ui.add(egui::Label::new(small(words.text(
            "These notes are for your direct chat with Anton. Forgotten notes stay in the local history.",
        ))).wrap());
        ui.add_space(S2);
        let busy = self.pending.is_some();
        let editing = self.edit.is_some();
        let (refresh, mut change) = self.editor(ui, words, id);
        if self.write_ok == Some(false) {
            ui.colored_label(
                pal().red,
                words.text("Could not save this change. Check the latest note and try again."),
            );
        }
        if let Some(notes) = &self.notes {
            if notes.is_empty() && !busy {
                ui.label(small(words.text("No private notes yet")));
            }
            if notes.len() > PAGE_SIZE {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!busy && self.page > 0, ghost(words.text("Back")))
                        .clicked()
                    {
                        self.page -= 1;
                    }
                    ui.label(small(format!(
                        "{} / {}",
                        self.page + 1,
                        notes.len().div_ceil(PAGE_SIZE)
                    )));
                    if ui
                        .add_enabled(
                            !busy && (self.page + 1) * PAGE_SIZE < notes.len(),
                            ghost(words.text("More notes")),
                        )
                        .clicked()
                    {
                        self.page += 1;
                    }
                });
            }
            for note in notes.iter().skip(self.page * PAGE_SIZE).take(PAGE_SIZE) {
                ui.add_space(S2);
                ui.push_id(&note.id, |ui| {
                    card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(note.text.as_str()).wrap());
                        ui.horizontal_wrapped(|ui| {
                            let who = if note.source == USER {
                                words.text("You")
                            } else {
                                assistant::NAME
                            };
                            ui.label(small(format!(
                                "{who} · {}",
                                super::memory_day(note.updated_at)
                            )));
                            let enabled = !busy && !editing;
                            let pin = if note.pinned {
                                secondary(words.text("Unpin"))
                            } else {
                                ghost(words.text("Pin"))
                            };
                            if ui.add_enabled(enabled, pin).clicked() {
                                change = Some(Change::TogglePin(note.clone()));
                            }
                            if ui.add_enabled(enabled, ghost(words.text("Edit"))).clicked() {
                                self.edit = Some((note.clone(), note.text.clone()));
                                self.revision += 1;
                                self.focus_editor = true;
                                self.write_ok = None;
                                ui.ctx().request_repaint();
                            }
                            if ui
                                .add_enabled(enabled, ghost(words.text("Forget")))
                                .clicked()
                            {
                                change = Some(Change::Forget(note.clone()));
                            }
                        });
                    });
                });
            }
        } else if !busy {
            ui.colored_label(
                pal().red,
                words.text("Could not load private notes. Try refreshing."),
            );
        }
        if refresh || change.is_some() {
            self.start(app, ui, change);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::{JarvisApp, Route, SettingsTab};
    use egui::accesskit::Role;
    use egui_kittest::{kittest::Queryable, Harness};
    use jarvis_core::{memory, supervisor::Supervisor};
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    type Panel = Harness<'static, JarvisApp>;

    fn open(dir: &std::path::Path) -> Panel {
        let sup = Supervisor::new(
            dir.join("jarvis.db"),
            dir.to_owned(),
            "fixture".into(),
            Arc::new(|_| None),
        );
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.to_owned(), sup).unwrap();
        app.prefs.ui_language = "en".into();
        app.route = Route::Settings(SettingsTab::Memory);
        let mut h = Harness::builder()
            .with_size(egui::vec2(830., 850.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(
                |ui, app: &mut JarvisApp| {
                    if app.route == Route::Settings(SettingsTab::Memory) {
                        super::super::memory(app, ui);
                    }
                },
                app,
            );
        h.run_steps(3);
        h
    }

    fn click(h: &mut Panel, button: &str) {
        h.get_by_label(button).click();
        h.run_steps(3);
    }

    fn wait_for(h: &mut Panel, label: &str) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while h.query_by_label(label).is_none() {
            assert!(
                Instant::now() < deadline,
                "Missing private note control or text: {label}"
            );
            h.step();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn enter(h: &mut Panel, text: &str) -> String {
        h.get_by_role(Role::MultilineTextInput).focus();
        h.run_steps(2);
        h.input_mut()
            .events
            .push(egui::Event::Text(text.to_owned()));
        h.run_steps(3);
        h.get_by_role(Role::MultilineTextInput).value().unwrap()
    }

    #[test]
    fn private_notes_owner_actions_do_not_edit_the_shared_list() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = open(tmp.path());
        memory::remember(&h.state().store, "A shared fact", "user").unwrap();
        h.run_steps(3);
        assert!(h.query_by_label("A shared fact").is_some());
        click(&mut h, "Private notes");
        wait_for(&mut h, "No private notes yet");
        assert!(h.query_by_label("A shared fact").is_none());
        assert_eq!(enter(&mut h, "One owner note"), "One owner note");
        click(&mut h, "Save");
        wait_for(&mut h, "One owner note");
        click(&mut h, "Pin");
        wait_for(&mut h, "Unpin");
        let unfinished = enter(&mut h, "Unfinished new note");
        click(&mut h, "Edit");
        let edited = enter(&mut h, "!");
        assert!(edited.contains("One owner note") && edited.contains('!'));
        click(&mut h, "Save changes");
        wait_for(&mut h, &edited);
        assert_eq!(
            h.get_by_role(Role::MultilineTextInput).value().as_deref(),
            Some(unfinished.as_str())
        );
        click(&mut h, "Shared memory");
        assert!(h.query_by_label(&edited).is_none());
        assert!(h.query_by_label("A shared fact").is_some());
        assert!(memory::search(&h.state().store, "owner note")
            .unwrap()
            .is_empty());
        drop(h);
        let mut h = open(tmp.path());
        assert!(
            h.query_by_label(&edited).is_none(),
            "private text leaked on reopen"
        );
        click(&mut h, "Private notes");
        wait_for(&mut h, &edited);
        click(&mut h, "Unpin");
        wait_for(&mut h, "Pin");
        click(&mut h, "Forget");
        wait_for(&mut h, "No private notes yet");
        click(&mut h, "Shared memory");
        assert!(h.query_by_label("A shared fact").is_some());
    }

    #[test]
    fn private_notes_load_error_is_retryable_and_returning_starts_in_shared_memory() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = open(tmp.path());
        memory::private::add(&h.state().store, "Personal preference").unwrap();
        let db = rusqlite::Connection::open(h.state().store.path()).unwrap();
        db.execute_batch("ALTER TABLE anton_notes RENAME TO fixture_unavailable")
            .unwrap();
        click(&mut h, "Private notes");
        wait_for(&mut h, "Could not load private notes. Try refreshing.");
        assert!(h.query_by_label("No private notes yet").is_none());
        db.execute_batch("ALTER TABLE fixture_unavailable RENAME TO anton_notes")
            .unwrap();
        click(&mut h, "Refresh");
        wait_for(&mut h, "Personal preference");
        h.state_mut().route = Route::Home;
        h.run_steps(3);
        h.state_mut().route = Route::Settings(SettingsTab::Memory);
        h.run_steps(3);
        assert!(h.query_by_label("Personal preference").is_none());
        assert!(h.query_by_label("Private notes").is_some());
        assert!(h.query_by_role(Role::MultilineTextInput).is_none());
    }

    #[test]
    fn private_notes_stale_editor_cannot_replace_a_newer_correction() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = open(tmp.path());
        let original = memory::private::add(&h.state().store, "Earlier text").unwrap();
        click(&mut h, "Private notes");
        wait_for(&mut h, "Earlier text");
        click(&mut h, "Edit");
        let draft = enter(&mut h, "!");
        let corrected =
            memory::private::correct(&h.state().store, &original, "Current note").unwrap();
        click(&mut h, "Save changes");
        wait_for(
            &mut h,
            "Could not save this change. Check the latest note and try again.",
        );
        assert_eq!(
            h.get_by_role(Role::MultilineTextInput).value().as_deref(),
            Some(draft.as_str())
        );
        assert!(h.query_by_label("Current note").is_some());
        assert_eq!(memory::private::all(&h.state().store).unwrap(), [corrected]);
        click(&mut h, "Cancel");
        assert!(h.query_by_label("Save changes").is_none());
    }

    #[test]
    fn private_notes_rejected_writes_keep_the_draft_and_a_retry_uses_the_worker() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = open(tmp.path());
        click(&mut h, "Private notes");
        wait_for(&mut h, "No private notes yet");
        let db = rusqlite::Connection::open(h.state().store.path()).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_note BEFORE INSERT ON anton_notes
             BEGIN SELECT RAISE(ABORT, 'fixture rejected write'); END;",
        )
        .unwrap();
        let draft = enter(&mut h, "Keep this draft");
        click(&mut h, "Save");
        wait_for(
            &mut h,
            "Could not save this change. Check the latest note and try again.",
        );
        assert_eq!(
            h.get_by_role(Role::MultilineTextInput).value().as_deref(),
            Some(draft.as_str())
        );
        db.execute_batch("DROP TRIGGER reject_note; BEGIN IMMEDIATE;")
            .unwrap();
        let start = Instant::now();
        click(&mut h, "Save");
        click(&mut h, "Save");
        let elapsed = start.elapsed();
        db.execute_batch("COMMIT").unwrap();
        eprintln!("Private note with an active writer, two clicks and six frames: {elapsed:?}");
        assert!(
            elapsed < Duration::from_millis(450),
            "UI waited for its own writer"
        );
        wait_for(&mut h, &draft);
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM anton_notes", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
}
