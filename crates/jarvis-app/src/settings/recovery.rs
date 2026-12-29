//! The active data directory stays in place. File checks and SQLite integrity
//! verification run outside the rendering thread, even on a slow volume.
use crate::{app::JarvisApp, language::Words, theme::*};
use jarvis_core::profile_backup::{available, Backup, Recovered};
use jarvis_core::supervisor::Supervisor;
use std::sync::{Arc, Mutex};

#[cfg(test)]
mod tests;

#[derive(Clone, Default)]
enum View {
    #[default]
    Closed,
    Busy,
    Options(Vec<Backup>),
    Restored(Recovered),
    Failed(String),
}

enum Request {
    List,
    Restore(Backup),
}

fn spawn_recovery(
    supervisor: &Supervisor,
    work: impl FnOnce() + Send + 'static,
) -> std::io::Result<()> {
    let builder = std::thread::Builder::new().name("anton-backup".into());
    supervisor.try_spawn_worker(builder, work)
}

pub(super) fn show(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let words = Words::new(&app.prefs.ui_language);
    let id = ui.scope_id().with(("database-backups", &app.data_dir));
    let state: Arc<Mutex<View>> =
        ui.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<View>>>(id).clone());
    let current = state.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let problem = app.services.backup_problem.lock().unwrap().clone();
    let mut request = None;
    ui.scope(|ui| {
        if let Some(reason) = &problem {
            ui.colored_label(pal().red, crate::services::backup_text(words, reason));
        }
        if matches!(current, View::Closed) {
            if ui.add(secondary(words.text("Database backups"))).clicked() {
                request = Some(Request::List);
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(title(words.text("Database backups")));
            if !matches!(current, View::Busy) {
                if ui.add(ghost(words.text("Refresh"))).clicked() {
                    request = Some(Request::List);
                }
                if ui.add(ghost(words.text("Close"))).clicked() {
                    *state.lock().unwrap_or_else(|e| e.into_inner()) = View::Closed;
                }
            }
        });
        ui.label(small(
            words.text("Private data. The active profile stays open."),
        ));
        match current {
            View::Busy => {
                ui.spinner();
            }
            View::Options(options) if options.is_empty() => {
                ui.label(small(words.text("No backups found")));
            }
            View::Options(options) => {
                for backup in options {
                    ui.push_id(backup.name(), |ui| {
                        ui.separator();
                        let created: chrono::DateTime<chrono::Local> = backup.modified().into();
                        ui.label(created.format("%Y-%m-%d %H:%M:%S").to_string());
                        ui.label(small(backup.name()));
                        if ui
                            .add(secondary(words.text("Restore to a new folder")))
                            .clicked()
                        {
                            request = Some(Request::Restore(backup.clone()));
                        }
                    });
                }
            }
            View::Restored(report) => {
                ui.label(title(words.text("Restored database")));
                let folder = report.folder.display().to_string();
                ui.label(&folder);
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!(
                        "{} {} · {} {}",
                        report.tasks,
                        words.text("Tasks"),
                        report.messages,
                        words.text("Messages")
                    ));
                    if ui.add(secondary(words.text("Open folder"))).clicked() {
                        app.open_folder(&folder);
                    }
                });
            }
            View::Failed(reason) => {
                ui.colored_label(pal().red, reason);
            }
            View::Closed => {}
        }
    });
    let Some(request) = request else { return };
    *state.lock().unwrap_or_else(|e| e.into_inner()) = View::Busy;
    let worker = state.clone();
    let ctx = ui.ctx().clone();
    let dir = app.data_dir.clone();
    if let Err(e) = spawn_recovery(&app.sup, move || {
        let result = match request {
            Request::List => available(&dir).map(View::Options),
            Request::Restore(backup) => backup.restore_copy().map(View::Restored),
        };
        *worker.lock().unwrap_or_else(|e| e.into_inner()) =
            result.unwrap_or_else(|e| View::Failed(format!("{e:#}")));
        ctx.request_repaint();
    }) {
        *state.lock().unwrap_or_else(|e| e.into_inner()) = View::Failed(e.to_string());
    }
}
