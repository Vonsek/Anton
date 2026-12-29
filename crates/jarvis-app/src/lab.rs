//! Run owner-requested source checks off the rendering thread.
use crate::{app::JarvisApp, theme::*};
use anyhow::{ensure, Result};
use jarvis_core::{
    archive,
    lab::{self, Check},
    model::new_id,
    review_proof::automatic::{self, Access},
    store::Store,
};
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex};

#[derive(Clone)]
enum Action {
    Save,
    Restore,
    Verify(Check),
    GrantTests(Check),
    GrantCommand(String),
    /// The project as it is, with whichever built-in runner fits it.
    GrantBuiltIn,
}

impl Action {
    fn grants(&self) -> bool {
        matches!(self, Self::GrantTests(_) | Self::GrantCommand(_) | Self::GrantBuiltIn)
    }
}

#[derive(Clone)]
enum Status {
    /// Set the flag to stop the tests. Other work is short and has none.
    Busy(Option<Arc<AtomicBool>>),
    Finished(String),
}

fn execute(dir: &Path, team: &str, source: &Path, action: Action, stop: &AtomicBool) -> Result<String> {
    let store = Store::open(&dir.join("jarvis.db"))?;
    ensure!(
        Path::new(&store.team(team)?.project_path) == source,
        "Projektmappen har ändrats."
    );
    if action.grants() {
        match &action {
            Action::GrantCommand(command) => automatic::permission_command(&store, team, source, command)?,
            Action::GrantTests(suite) => automatic::permission_for(&store, team, source, Some(*suite))?,
            _ => automatic::permission(&store, team, source, true)?,
        }
        return Ok("Automatiska tester tillåtna för den här mappen.".into());
    }
    let root = dir.join("lab").join(archive::sha256_hex(team.as_bytes()));
    let key = format!("source_snapshot:{team}");
    if matches!(action, Action::Restore) {
        let id = store
            .get_meta(&key)
            .ok_or_else(|| anyhow::anyhow!("Skapa en återställningspunkt först."))?;
        ensure!(
            id.len() == 12 && id.bytes().all(|c| c.is_ascii_hexdigit()),
            "Okänt arkiv."
        );
        let dest = root.join(format!("restored-{}", new_id()));
        let report = archive::restore_archive(&root.join(id), &dest)?;
        ensure!(report.verified, "Återställningen kunde inte verifieras.");
        return Ok(format!("Återställd kopia · {}", dest.display()));
    }
    lab::tidy_copies(&root, store.get_meta(&key).as_deref());
    let id = new_id();
    let snapshot = root.join(&id);
    let backup = archive::snapshot_source(source, &snapshot)?;
    ensure!(
        backup.verified && backup.files > 0,
        "Ingen verifierad källkod i arkivet."
    );
    if let Action::Verify(check) = action {
        let run = root.join(format!("check-{id}"));
        let running = || !stop.load(Ordering::SeqCst);
        let log = match check {
            Check::AntonUi => lab::verify_while(&snapshot, &run, check, None, &|| lab::go_on(&running))?,
            Check::Own => anyhow::bail!("Granskaren startar ditt eget testkommando."),
            _ => jarvis_core::review_proof::verify_for_owner(&store, team, &snapshot, &run, check, running)?,
        };
        return Ok(format!(
            "Tester godkända för kopia {id} · {}",
            log.display()
        ));
    }
    store.set_meta(&key, &id)?;
    Ok(format!(
        "{} filer sparade · {}",
        backup.files,
        snapshot.display()
    ))
}

type Shared = Arc<Mutex<Option<Status>>>;

fn status_of(ui: &mut egui::Ui, team: &str) -> Shared {
    ui.data_mut(|d| d.get_temp_mut_or_default::<Shared>(egui::Id::unique(("lab", team))).clone())
}

/// The owner's own test command. Returns what was written when the button is pressed.
fn command_row(ui: &mut egui::Ui, team: &str, suggested: &str, button: &str, may_be_empty: bool) -> Option<String> {
    let id = egui::Id::unique(("lab-command", team));
    let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| suggested.to_owned());
    let hint = crate::language::tr("Testkommando, till exempel npm ci && npm test");
    let mut run = None;
    ui.horizontal_wrapped(|ui| {
        let width = (ui.available_width() - 160.0).clamp(160.0, 460.0);
        let field = ui.add(egui::TextEdit::singleline(&mut text).id(id.with("field")).char_limit(500).desired_width(width).hint_text(hint));
        field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, crate::language::tr("Testkommando")));
        crate::text_menu::attach(field, &mut text);
        if ui.add_enabled(may_be_empty || !text.trim().is_empty(), secondary(button)).clicked() {
            run = Some(text.trim().to_owned());
        }
    });
    ui.data_mut(|d| d.insert_temp(id, text));
    run
}

/// Asked once for each project, on the project's own page.
pub fn question(app: &mut JarvisApp, ui: &mut egui::Ui, view: &crate::state::TeamView) {
    let Some(suggested) = &view.test_question else { return };
    let team = view.id().to_owned();
    let state = status_of(ui, &team);
    let last = state.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let busy = matches!(last, Some(Status::Busy(_)));
    let (mut allow, mut decline) = (None, false);
    egui::Frame::new().fill(pal().raised).stroke(egui::Stroke::new(1.0, pal().rule))
        .corner_radius(egui::CornerRadius::same(R_MD)).inner_margin(egui::Margin::same(12))
        .outer_margin(egui::Margin::symmetric(16, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(title(crate::language::tr("Får Anton köra tester i det här projektet?")));
            ui.label(small(if jarvis_core::selfbuild::is_source_cached(std::path::Path::new(&view.team().project_path)) {
                crate::language::tr("Då kan granskarens godkännande bekräftas av riktiga testkörningar. Testerna körs i en egen kopia med dina datorbehörigheter, så tillåt bara kod du litar på. Det här är Antons egen kod, så utan tester blir ändringen inte godkänd.")
            } else {
                crate::language::tr("Då kan granskarens godkännande bekräftas av riktiga testkörningar. Testerna körs i en egen kopia med dina datorbehörigheter, så tillåt bara kod du litar på. Säger du nej räcker granskarens egen rapport.")
            }));
            ui.add_enabled_ui(!busy, |ui| {
                allow = command_row(ui, &team, suggested, crate::language::tr("Tillåt"), suggested.is_empty());
                decline = ui.add(ghost(crate::language::tr("Inte nu"))).clicked();
            });
            if let Some(Status::Finished(text)) = &last {
                ui.label(small(crate::language::tr_text(text)));
            }
        });
    if decline {
        let done = automatic::decline(&app.store, &team);
        app.act(done);
    } else if let Some(command) = allow {
        let action = if command.is_empty() { Action::GrantBuiltIn } else { Action::GrantCommand(command) };
        start(app, ui.ctx(), &team, PathBuf::from(&view.team().project_path), action, &state);
    }
}

pub fn panel(app: &JarvisApp, ui: &mut egui::Ui, team: &str) -> Result<()> {
    let view = app.snap.team(team).ok_or_else(|| anyhow::anyhow!("Team saknas."))?;
    let source = PathBuf::from(&view.team().project_path);
    let words = crate::language::Words::new(&app.prefs.ui_language);
    ui.separator();
    ui.label(title(crate::language::tr("Testlaboratorium")));
    ui.label(small(crate::language::tr_text(format!("Källa · {}", source.display()))));
    ui.label(small(crate::language::tr("Lokala kopior utan Git, target, node_modules, länkar och vanliga nyckelfiler. Andra privata filer kan ingå. Återställning skapar en ny mapp och lämnar originalet orört.")));
    ui.label(small(crate::language::tr("Kör endast betrodd kod. Testerna körs i en egen kopia med dina datorbehörigheter. Cargo körs offline. Kopior och byggfiler sparas lokalt.")));
    let state = status_of(ui, team);
    let last = state
        .lock()
        .map_err(|_| anyhow::anyhow!("Kunde inte läsa teststatus."))?
        .clone();
    let mut chosen = None;
    if view.review_access == Access::Invalid {
        ui.label(small(words.text("Saved test permission could not be read. Automatic tests are off.")));
        if ui.add(secondary(words.text("Reset test permission"))).clicked() {
            automatic::permission(&app.store, team, &source, false)?;
        }
    } else if view.review_tests || view.lead().is_some_and(|lead| jarvis_core::adaptive::managed(&lead.prompt)) {
        ui.label(small(words.text("Only allow trusted projects. Tests run with your computer permissions.")));
        for (suite, label) in [
            (Check::Rust, words.text("Allow automatic Rust tests in a copy")),
            (Check::Python, words.text("Allow automatic Python tests in a copy")),
            (Check::Node, words.text("Allow automatic Node.js tests in a copy")),
        ] {
            let mut active = view.review_access == Access::Allowed(suite);
            let can_change = active || (!view.review_tests && !matches!(last, Some(Status::Busy(_))));
            if ui.add_enabled(can_change, egui::Checkbox::new(&mut active, label)).changed() {
                if active {
                    // Checking the folder may involve a slow or disconnected drive.
                    chosen = Some(Action::GrantTests(suite));
                } else {
                    // Revocation must also work if the project directory is gone.
                    automatic::permission(&app.store, team, &source, false)?;
                }
            }
        }
        if let Some(command) = &view.test_command {
            let mut active = true;
            let label = format!("{} · {command}", crate::language::tr("Tillåt ditt eget testkommando i kopia"));
            if ui.checkbox(&mut active, label).changed() {
                automatic::permission(&app.store, team, &source, false)?;
            }
        } else if !view.review_tests && !matches!(last, Some(Status::Busy(_))) {
            ui.label(small(crate::language::tr("Behöver projektet installera paket eller ett eget testprogram? Skriv kommandot själv. Det får hämta paket från nätet.")));
            let suggested = view.test_question.as_deref().unwrap_or_default();
            if let Some(command) = command_row(ui, team, suggested, crate::language::tr("Tillåt eget testkommando"), false) {
                chosen = Some(Action::GrantCommand(command));
            }
        }
        if view.lab_queued && view.review_tests {
            ui.label(small(crate::language::tr("Test begärt av granskaren. Väntar på resultat…")));
        }
    }
    if let Some(Status::Busy(stop)) = &last {
        ui.spinner();
        ui.label(small(crate::language::tr("Arbetar i en separat mapp…")));
        if let Some(stop) = stop.as_ref().filter(|stop| !stop.load(Ordering::SeqCst)) {
            if ui.add(secondary("Stoppa testerna")).clicked() {
                stop.store(true, Ordering::SeqCst);
            }
        }
        return Ok(());
    }
    if let Some(Status::Finished(text)) = last {
        ui.label(small(crate::language::tr_text(text)));
    } else if let Some(text) = &view.lab_result {
        ui.label(small(crate::language::tr_text(text)));
    }
    ui.horizontal_wrapped(|ui| {
        for (text, action) in [
            ("Skapa återställningspunkt", Action::Save),
            ("Återställ senaste i ny mapp", Action::Restore),
            (words.text("Test Rust copy"), Action::Verify(Check::Rust)),
            (words.text("Test Python copy"), Action::Verify(Check::Python)),
            (words.text("Test Node.js copy"), Action::Verify(Check::Node)),
            ("Visuell QA av Anton", Action::Verify(Check::AntonUi)),
        ] {
            if ui.add(secondary(text)).clicked() {
                chosen = Some(action);
            }
        }
    });
    if let Some(action) = chosen {
        start(app, ui.ctx(), team, source, action, &state);
    }
    Ok(())
}

fn start(app: &JarvisApp, ctx: &egui::Context, team: &str, source: PathBuf, action: Action, state: &Shared) {
    let team = team.to_string();
    let dir = app.data_dir.clone();
    let ctx = ctx.clone();
    let worker = state.clone();
    let stop = Arc::new(AtomicBool::new(false));
    *state.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(Status::Busy(matches!(action, Action::Verify(_)).then(|| stop.clone())));
    if let Err(e) = std::thread::Builder::new()
        .name("anton-lab".into())
        .spawn(move || {
            let grants = action.grants();
            let result = execute(&dir, &team, &source, action, &stop);
            let status = if grants {
                result.err().map(|e| Status::Finished(format!("Kunde inte tillåta tester · {e:#}")))
            } else {
                let text = result.unwrap_or_else(|e| format!("Kontroll avbruten · {e:#}"));
                // Successful writes appear with the next background snapshot.
                Store::open(&dir.join("jarvis.db"))
                    .and_then(|s| {
                        ensure!(Path::new(&s.team(&team)?.project_path) == source, "Projektet har flyttats.");
                        s.set_meta(&format!("lab_result:{team}"), &text)
                    })
                    .err()
                    .map(|err| Status::Finished(format!("{text} · Kunde inte spara status. {err}")))
            };
            *worker.lock().unwrap_or_else(|e| e.into_inner()) = status;
            ctx.request_repaint();
        })
    {
        *state.lock().unwrap_or_else(|e| e.into_inner()) = Some(Status::Finished(e.to_string()));
    }
}
