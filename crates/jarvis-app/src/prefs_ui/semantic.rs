//! Profile-local opt-in. The worker checks files, but only the active page can save the choice.
use crate::{app::JarvisApp, language::Words, theme::{pal, secondary, S2}};
use egui::Ui;
use jarvis_core::{brain::local_memory::{self, Setting}, prefs::Prefs, store::Store};
use std::{path::PathBuf, sync::{mpsc, Arc, Mutex, OnceLock}, time::Instant};

type Commit = Box<dyn FnOnce(&Store) -> anyhow::Result<()> + Send>;

struct Pending {
    profile: PathBuf,
    previous: Setting,
    folder: PathBuf,
    reply: mpsc::Receiver<anyhow::Result<Commit>>,
}

#[derive(Default)]
pub(super) struct Panel {
    last_frame: u64,
    focused: bool,
    snapshot: Option<Instant>,
    saved_advice: Option<bool>,
    setting: Option<Setting>,
    hint: Option<Arc<OnceLock<PathBuf>>>,
    presence: Option<mpsc::Receiver<bool>>,
    missing: bool,
    pending: Option<Pending>,
    retry: Option<PathBuf>,
}

pub(super) fn draw(app: &mut JarvisApp, ui: &mut Ui) -> Arc<Mutex<Panel>> {
    let id = ui.scope_id().with(("local-question-matching", app.store.path()));
    let state = ui.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<Panel>>>(id).clone());
    {
        let mut panel = state.lock().unwrap_or_else(|e| e.into_inner());
        let frame = ui.ctx().cumulative_frame_nr();
        if frame.saturating_sub(panel.last_frame) > 1 { *panel = Panel::default(); }
        panel.last_frame = frame;
        panel.refresh(app, ui);
        panel.controls(app, ui);
    }
    ui.add_space(S2);
    state
}

impl Panel {
    fn refresh(&mut self, app: &mut JarvisApp, ui: &Ui) {
        let focused = ui.input(|input| input.focused);
        let regained_focus = focused && !self.focused;
        self.focused = focused;
        if regained_focus || self.snapshot != Some(app.snapshot_time()) {
            self.snapshot = Some(app.snapshot_time());
            // Report contention immediately. Restore the normal wait before handling any clicks.
            let limit = app.store.wait_at_most(Some(std::time::Duration::ZERO));
            self.saved_advice = app.refresh_project_advice();
            // An unreadable setting gets recovery controls, never an environment fallback.
            let current = local_memory::load(&app.store).ok();
            app.store.wait_at_most(limit);
            let changed = self.setting != current;
            if changed {
                self.setting = current;
                self.pending = None;
                self.retry = None;
                self.missing = false;
            }
            if changed || regained_focus {
                self.hint = None;
                // Files may have moved while away. Replace the receiver so late replies are ignored.
                self.presence = self.setting.as_ref().and_then(Setting::folder).map(|folder| {
                    let (send, receive) = mpsc::channel();
                    let ctx = ui.ctx().clone();
                    app.sup.spawn_worker(move || {
                        let present = jarvis_core::brain::semantic_files_present(&folder);
                        if send.send(present).is_ok() { ctx.request_repaint(); }
                    });
                    receive
                });
            }
        }
        if let Some(reply) = &self.presence {
            self.missing = match reply.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => true,
                Ok(present) => !present,
            };
            self.presence = None;
            #[cfg(test)]
            super::semantic_tests::LAST_PRESENCE.set(Some(!self.missing));
        }
    }

    fn controls(&mut self, app: &mut JarvisApp, ui: &mut Ui) {
        let words = Words::new(&app.prefs.ui_language);
        let label = words.text("Find earlier answers by meaning");
        let help = format!("{} {}", words.text("Compare short questions in the main chat on this computer."),
            words.text("Selected excerpts can be sent to your chat service."));
        let Some(setting) = &self.setting else {
            ui.label(label);
            ui.colored_label(pal().red, words.text("Could not read status from the database right now."));
            ui.horizontal_wrapped(|ui| {
                if ui.add(secondary(words.text("Refresh"))).clicked() { self.snapshot = None; }
                if ui.add(secondary(words.text("Off"))).clicked() { self.disable(app); }
            });
            return;
        };
        let advice = app.prefs.project_advice && self.saved_advice == Some(true);
        let configured = setting.folder().is_some();
        if advice && !configured {
            self.suggest_folder(app);
        } else {
            self.hint = None;
        }
        let changed = super::row_named(ui, label, &help, |ui, _| {
            let mut selected = configured;
            let status = words.text(if selected { "On" } else { "Off" });
            ui.add_enabled(configured || (advice && self.pending.is_none()), egui::Checkbox::new(&mut selected, status))
                .accessible_name(label).changed()
        });
        if changed {
            if configured { self.disable(app); } else { self.choose(app, ui); }
            return;
        }
        if self.saved_advice.is_none() {
            ui.colored_label(pal().red, words.text("Could not read status from the database right now."));
            if ui.add(secondary(words.text("Refresh"))).clicked() { self.snapshot = None; }
        } else if !advice {
            super::note(ui, words.text("Paused while project advice is off."));
        } else if self.pending.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(words.text("Checking model files…"));
                if ui.add(secondary(words.text("Cancel"))).clicked() { self.pending = None; }
            });
        } else if configured || self.retry.is_some() {
            if self.retry.is_some() {
                ui.colored_label(pal().red, words.text("The model could not be verified. Choose another folder or try again."));
            } else if self.missing {
                super::note(ui, words.text("Model files are missing. Reconnect the drive or choose another folder."));
            }
            ui.horizontal_wrapped(|ui| {
                if ui.add(secondary(words.text("Choose model folder"))).clicked() {
                    self.choose(app, ui);
                } else if self.retry.is_some() || self.missing {
                    if ui.add(secondary(words.text("Try again"))).clicked() {
                        if let Some(path) = self.retry.take().or_else(|| self.setting.as_ref()?.folder()) {
                            self.start(app, ui, path);
                        }
                    }
                }
            });
        }
    }

    fn disable(&mut self, app: &mut JarvisApp) {
        self.pending = None;
        self.retry = None;
        let result = local_memory::disable(&app.store);
        app.act(result);
        self.snapshot = None;
    }

    // Cache the lookup while this setting is shown. An early click opens the normal picker.
    fn suggest_folder(&mut self, app: &JarvisApp) {
        if self.hint.is_some() { return; }
        let hint = Arc::new(OnceLock::new());
        self.hint = Some(hint.clone());
        #[cfg(test)]
        let Some(install) = super::semantic_tests::install_dir() else { return };
        #[cfg(test)]
        let checked = super::semantic_tests::HINT_CHECKED.take();
        app.sup.spawn_worker(move || {
            #[cfg(not(test))]
            let Some(install) = crate::app::install_dir() else { return };
            let Some(parent) = install.parent() else { return };
            let candidate = parent.join("Anton-models").join("MiniLM");
            if jarvis_core::brain::semantic_files_present(&candidate) {
                hint.get_or_init(|| candidate);
            }
            #[cfg(test)]
            if let Some(done) = checked { done.send(()).expect("hint observer disconnected"); }
        });
    }

    fn choose(&mut self, app: &JarvisApp, ui: &Ui) {
        let initial = self.hint.as_ref().and_then(|hint| hint.get()).map(PathBuf::as_path);
        #[cfg(not(test))]
        let choice = {
            let mut picker = rfd::FileDialog::new();
            if let Some(path) = initial { picker = picker.set_directory(path); }
            picker.pick_folder()
        };
        #[cfg(test)]
        let choice = super::semantic_tests::pick_folder_at(initial);
        if let Some(folder) = choice { self.start(app, ui, folder); }
    }

    fn start(&mut self, app: &JarvisApp, ui: &Ui, folder: PathBuf) {
        let Some(previous) = self.setting.clone() else { return };
        let (send, reply) = mpsc::channel();
        self.retry = None;
        self.pending = Some(Pending {
            profile: app.store.path().to_owned(), previous, folder: folder.clone(), reply,
        });
        #[cfg(test)]
        super::semantic_tests::defer(folder, send);
        #[cfg(not(test))]
        {
            let ctx = ui.ctx().clone();
            app.sup.spawn_worker(move || {
                let result = local_memory::prepare(&folder).map(|verified| -> Commit {
                    Box::new(move |store| local_memory::enable(store, &verified))
                });
                if send.send(result).is_ok() { ctx.request_repaint(); }
            });
        }
        ui.ctx().request_repaint();
    }

    pub(super) fn finish(&mut self, app: &mut JarvisApp, ui: &Ui) {
        if !app.prefs.project_advice || self.saved_advice != Some(true) {
            self.pending = None;
            self.retry = None;
            return;
        }
        let Some(pending) = &self.pending else { return };
        // Wait for a press on Cancel to resolve before applying a result.
        if ui.input(|i| i.pointer.any_down()) { return; }
        let result = pending.reply.try_recv();
        if matches!(result, Err(mpsc::TryRecvError::Empty)) { return; }
        let Some(pending) = self.pending.take() else { return };
        if pending.profile != app.store.path() { return; }
        ui.ctx().request_repaint();
        let Ok(Ok(commit)) = result else {
            self.retry = Some(pending.folder);
            return;
        };
        // Another window may have opted out during verification. Read and save under one lock.
        let store = &app.store;
        let saved = store.try_interactive_write(|| {
            let (prefs, unknown) = Prefs::read_with_unknown(store)?;
            // Unreadable state also invalidates the request. Refresh shows recovery controls.
            if !prefs.project_advice || unknown.iter().any(|key| key == "project_advice")
                || local_memory::load(store).ok().as_ref() != Some(&pending.previous) {
                return Ok(());
            }
            commit(store)
        });
        app.act(saved);
        // Retrying after a disconnected drive can verify the same folder again.
        self.setting = None;
        self.snapshot = None;
    }
}
