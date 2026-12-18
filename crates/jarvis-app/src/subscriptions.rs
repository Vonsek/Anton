//! Subscription readings and review history. Aggregates are cached outside frame rendering.
use crate::{app::JarvisApp, theme::*};
use jarvis_core::{adaptive, model::now_ms};

type Report = Result<(adaptive::Comparison, Vec<adaptive::Report>), String>;

fn projects(app: &JarvisApp, ui: &mut egui::Ui) -> anyhow::Result<()> {
    use jarvis_core::workday;
    let teams = &app.snap.teams;
    let Some(first) = teams.first() else {
        ui.label(small("Skapa ett team för att använda projektverktygen."));
        return Ok(());
    };
    let picker = ui.scope_id().with("project-team");
    let mut selected = ui.data_mut(|d| d.get_temp::<String>(picker)).unwrap_or_else(|| first.id().to_owned());
    if !teams.iter().any(|t| t.id() == selected) { selected = first.id().to_owned(); }
    ui.horizontal_wrapped(|ui| {
        for t in teams {
            ui.selectable_value(&mut selected, t.id().to_owned(), &t.team().name);
        }
    });
    ui.data_mut(|d| d.insert_temp(picker, selected.clone()));
    let team = selected.as_str();
    let lead = app.store.lead(team)?;
    if adaptive::managed(&lead.prompt) {
        ui.label(title(format!("Planering och granskning · {}",adaptive::label(lead.provider))));
        let running = app.sup.is_launched(team);
        ui.label(small(if running { "Stoppa teamet innan du byter tjänst." } else {
            "Byte startar nya sessioner på standardkontot. Köade uppdrag följer med och öppna granskningar görs om."
        }));
        for p in adaptive::SERVICES {
            if p != lead.provider && ui.add_enabled(!running,secondary(&format!("Byt teamet till {}",adaptive::label(p)))).clicked() {
                adaptive::switch(&app.store,team,p)?;
            }
        }
    }
    let notes_id = picker.with(team);
    let mut text = match ui.data_mut(|d| d.get_temp::<String>(notes_id)) {
        Some(text) => text,
        None => workday::notes(&app.store, team)?,
    };
    ui.label(title("Projektminne"));
    ui.label(small("Anteckningar för det valda teamets agenter. Spara ett tomt fält för att rensa."));
    ui.add(egui::TextEdit::multiline(&mut text).id(notes_id.with("editor")).char_limit(2000).desired_rows(2).desired_width(f32::INFINITY));
    ui.data_mut(|d| d.insert_temp(notes_id, text.clone()));
    let feedback = notes_id.with("saved");
    if ui.add(secondary("Spara projektminne")).clicked() {
        workday::remember(&app.store, team, &text)?;
        ui.data_mut(|d| d.insert_temp(feedback, text.clone()));
    }
    if ui.data_mut(|d| d.get_temp::<String>(feedback)).as_ref() == Some(&text) {
        ui.label(small("Projektminnet är sparat."));
    }
    ui.separator();
    ui.label(title("Nattpass"));
    ui.label(small("Skickas en gång kl. 23–24 lokal tid när datorn är ledig och teamet körs. Paus och spelläge respekteras. Arbetet kan fortsätta efter midnatt."));
    if !app.sup.is_launched(team) { ui.colored_label(pal().ochre, "Teamet är stoppat."); }
    if let Some((job,due)) = workday::pending(&app.store, team)? {
        let time = chrono::DateTime::from_timestamp_millis(due).ok_or_else(|| anyhow::anyhow!("Ogiltig starttid"))?;
        ui.label(format!("{} · {job}", time.with_timezone(&chrono::Local).format("%d/%m %H:%M")));
        if now_ms() >= due.saturating_add(3_600_000) { ui.label(small("Starttiden har passerat. Ta bort uppdraget för att köa igen.")); }
        if ui.add(secondary("Ta bort ur kön")).clicked() { workday::cancel(&app.store, team, due)?; }
    } else {
        let key = notes_id.with("night");
        let mut job = ui.data_mut(|d| d.get_temp::<String>(key)).unwrap_or_default();
        ui.add(egui::TextEdit::multiline(&mut job).id(key.with("editor")).char_limit(4000).desired_rows(2).hint_text("Vad ska teamet göra i natt?"));
        ui.data_mut(|d| d.insert_temp(key, job.clone()));
        if ui.add_enabled(!job.trim().is_empty(),secondary("Köa nattuppdrag")).clicked() {
            workday::queue(&app.store, team, &job, workday::next_night(chrono::Local::now())?.timestamp_millis())?;
            ui.data_mut(|d| d.remove_temp::<String>(key));
        }
    }
    if let Some(report) = workday::briefing(&app.store, team)? {
        ui.label(title("Senaste nattpasset · tavlans status"));
        ui.label(small(report));
    }
    crate::lab::panel(app,ui,team)?;
    Ok(())
}

pub fn overview(app: &JarvisApp, ui: &mut egui::Ui, refresh: bool) {
    ui.label(heading("Abonnemang och förbrukning"));
    let mut provider = adaptive::default_service(&app.store);
    ui.label(title("Planering och granskning för nya kodteam"));
    ui.horizontal_wrapped(|ui| {
        for p in adaptive::SERVICES {
            if ui.selectable_label(provider == p, format!("Välj {}",adaptive::label(p))).clicked() {
                match adaptive::set_default_service(&app.store,p) {
                    Ok(()) => provider = p,
                    Err(e) => { ui.colored_label(pal().red,e.to_string()); }
                }
            }
        }
    });
    ui.label(small(format!("{} planerar, testar och godkänner. Anton väljer resonemangsnivå. DeepSeek Flash kodar och rättar.",adaptive::label(provider))));
    let key = ui.scope_id().with("model-report");
    let now = now_ms();
    let mut cached = ui.data_mut(|d| d.get_temp::<(i64, Report)>(key));
    if refresh || cached.as_ref().is_none_or(|(ts, _)| now - ts > 60_000) {
        let report = adaptive::dashboard(&app.store).map_err(|e| e.to_string());
        ui.data_mut(|d| d.insert_temp(key, (now, report.clone())));
        cached = Some((now, report));
    }
    let Some((_, report)) = cached else { return };
    let (price, rows) = match report {
        Ok(values) => values,
        Err(message) => {
            ui.colored_label(pal().red, format!("Kunde inte läsa modellhistoriken. {message}"));
            return;
        }
    };
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(title("DeepSeek via Go"));
            if price.tokens > 0 {
                pill(ui, pal().accent_ink, &format!("{} token · 30 dagar", tokens(price.tokens)));
                ui.label(small(format!("Direktpris cirka ${:.2}–${:.2}", price.min, price.max)));
            } else {
                ui.label(small("Inga registrerade Flash- eller Pro-token de senaste 30 dagarna."));
            }
        });
        if price.tokens > 0 {
            ui.label(small("Jämförelsen använder loggade token och DeepSeeks prisintervall för cache och högtrafik i december 2026. Abonnemangsavgiften ingår inte."));
        }
        let open = key.with("expanded");
        let mut expanded = ui.data_mut(|d| d.get_temp::<bool>(open)).unwrap_or_default();
        if ui.add(secondary("Modellhistorik")).clicked() {
            expanded = !expanded;
            ui.data_mut(|d| d.insert_temp(open, expanded));
        }
        let panel = key.with("projects");
        let mut visible = ui.data_mut(|d| d.get_temp::<bool>(panel)).unwrap_or_default();
        if ui.add(secondary("Projektverktyg")).clicked() {
            visible = !visible;
            ui.data_mut(|d| d.insert_temp(panel, visible));
        }
        if visible {
            if let Err(e) = projects(app, ui) { ui.colored_label(pal().red, e.to_string()); }
        }
        if expanded {
            if rows.is_empty() { ui.label(small("Inga bedömda Go-körningar ännu.")); }
            for row in rows {
                ui.separator();
                ui.label(title(format!("{} · {} · {}", row.team, row.category, row.service)));
                for (model, score) in [("Flash", &row.history.flash), ("Pro", &row.history.pro)] {
                    if score.approved == 0 && score.rejected == 0 { continue; }
                    ui.label(small(format!("{model}   {} godkända   {} returer   {} token",
                        score.approved, score.rejected, tokens(score.tokens))));
                }
                ui.label(small(if row.history.promote() {
                    "Många returer i denna grupp. Anton väger in alla tjänsters resultat när han väljer nivå."
                } else {
                    "En retur betyder att granskaren har begärt en ändring."
                }));
            }
            ui.label(small("Senaste tio bedömda inlämningarna per tjänst, team och kategori inom 30 dagar. Token avser utvecklarens inlämningstur. Antalet godkännanden mäter inte granskarens kvalitet."));
        }
    });
}
