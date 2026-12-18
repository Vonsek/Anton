//! Run owner-requested source checks off the rendering thread.
use crate::{app::JarvisApp, theme::*};
use anyhow::{ensure, Result};
use jarvis_core::{
    archive,
    lab::{self, Check},
    model::new_id,
    store::Store,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy)]
enum Action {
    Save,
    Restore,
    Verify(Check),
}

#[derive(Clone)]
enum Status {
    Busy,
    Finished(String),
}

fn execute(dir: &Path, team: &str, source: &Path, action: Action) -> Result<String> {
    let store = Store::open(&dir.join("jarvis.db"))?;
    ensure!(
        Path::new(&store.team(team)?.project_path) == source,
        "Projektmappen har ändrats."
    );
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
    let id = new_id();
    let snapshot = root.join(&id);
    let backup = archive::snapshot_source(source, &snapshot)?;
    ensure!(
        backup.verified && backup.files > 0,
        "Ingen verifierad källkod i arkivet."
    );
    if let Action::Verify(check) = action {
        let run = root.join(format!("check-{id}"));
        let log = match check {
            Check::Rust => jarvis_core::review_proof::verify_rust(&store, team, &snapshot, &run)?,
            Check::AntonUi => lab::verify(&snapshot, &run, check)?,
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

pub fn panel(app: &JarvisApp, ui: &mut egui::Ui, team: &str) -> Result<()> {
    let source = PathBuf::from(
        &app.snap
            .team(team)
            .ok_or_else(|| anyhow::anyhow!("Team saknas."))?
            .team()
            .project_path,
    );
    ui.separator();
    ui.label(title("Testlaboratorium"));
    ui.label(small(format!("Källa · {}", source.display())));
    ui.label(small("Lokala kopior utan Git, target, node_modules, länkar och vanliga nyckelfiler. Andra privata filer kan ingå. Återställning skapar en ny mapp och lämnar originalet orört."));
    ui.label(small("Kör endast betrodd kod. Testerna körs i en egen kopia med dina datorbehörigheter. Cargo körs offline. Kopior och byggfiler sparas lokalt."));
    let id = ui.scope_id().with(("lab", team));
    let state: Arc<Mutex<Option<Status>>> = ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Arc<Mutex<Option<Status>>>>(id)
            .clone()
    });
    let last = state
        .lock()
        .map_err(|_| anyhow::anyhow!("Kunde inte läsa teststatus."))?
        .clone();
    if matches!(last, Some(Status::Busy)) {
        ui.spinner();
        ui.label(small("Arbetar i en separat mapp…"));
        return Ok(());
    }
    if let Some(Status::Finished(text)) = last {
        ui.label(small(text));
    } else if let Some(text) = app.store.get_meta(&format!("lab_result:{team}")) {
        ui.label(small(text));
    }
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        for (text, action) in [
            ("Skapa återställningspunkt", Action::Save),
            ("Återställ senaste i ny mapp", Action::Restore),
            ("Testa Rust-kopia", Action::Verify(Check::Rust)),
            ("Visuell QA av Anton", Action::Verify(Check::AntonUi)),
        ] {
            if ui.add(secondary(text)).clicked() {
                chosen = Some(action);
            }
        }
    });
    let Some(action) = chosen else { return Ok(()) };
    let team = team.to_string();
    let dir = app.data_dir.clone();
    let ctx = ui.ctx().clone();
    let worker = state.clone();
    *state
        .lock()
        .map_err(|_| anyhow::anyhow!("Testlåset saknas."))? = Some(Status::Busy);
    if let Err(e) = std::thread::Builder::new()
        .name("anton-lab".into())
        .spawn(move || {
            let mut text = execute(&dir, &team, &source, action)
                .unwrap_or_else(|e| format!("Kontroll avbruten · {e:#}"));
            if let Err(err) = Store::open(&dir.join("jarvis.db"))
                .and_then(|s| s.set_meta(&format!("lab_result:{team}"), &text))
            {
                text.push_str(&format!(" · Kunde inte spara status. {err}"));
            }
            *worker.lock().unwrap_or_else(|e| e.into_inner()) = Some(Status::Finished(text));
            ctx.request_repaint();
        })
    {
        *state.lock().unwrap_or_else(|e| e.into_inner()) = Some(Status::Finished(e.to_string()));
    }
    Ok(())
}
