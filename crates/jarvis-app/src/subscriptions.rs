//! Subscription readings and review history. Aggregates are cached outside frame rendering.
use crate::{app::JarvisApp, language::Words, theme::*};
use jarvis_core::{adaptive, model::now_ms};

type Report = Result<(adaptive::Comparison, Vec<adaptive::Report>), String>;

fn projects(app: &JarvisApp, ui: &mut egui::Ui, words: Words) -> anyhow::Result<()> {
    use jarvis_core::workday;
    let teams = &app.snap.teams;
    let Some(first) = teams.first() else {
        ui.label(small(words.text("Create a team to use project tools.")));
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
        ui.label(title(format!("{} · {}", words.text("Planning and review"), adaptive::label(lead.provider))));
        let running = app.sup.is_launched(team);
        ui.label(small(if running { words.text("Stop the team before switching services.") } else {
            words.text("Switching starts new sessions on the default account. Queued work stays in place. Open reviews restart.")
        }));
        for p in adaptive::SERVICES {
            if p == lead.provider { continue; }
            let action = words.text("Switch team to {service}").replace("{service}", adaptive::label(p));
            if ui.add_enabled(!running, secondary(&action)).clicked() {
                adaptive::switch(&app.store,team,p)?;
            }
        }
    }
    let notes_id = picker.with(team);
    let mut text = match ui.data_mut(|d| d.get_temp::<String>(notes_id)) {
        Some(text) => text,
        None => workday::notes(&app.store, team)?,
    };
    ui.label(title(words.text("Project memory")));
    ui.label(small(words.text("Notes for the selected team. Save a blank field to clear them.")));
    let field = ui.add(egui::TextEdit::multiline(&mut text).id(notes_id.with("editor")).char_limit(2000).desired_rows(2).desired_width(f32::INFINITY));
    crate::text_menu::attach(field, &mut text);
    ui.data_mut(|d| d.insert_temp(notes_id, text.clone()));
    let feedback = notes_id.with("saved");
    if ui.add(secondary(words.text("Save project memory"))).clicked() {
        workday::remember(&app.store, team, &text)?;
        ui.data_mut(|d| d.insert_temp(feedback, text.clone()));
    }
    if ui.data_mut(|d| d.get_temp::<String>(feedback)).as_ref() == Some(&text) {
        ui.label(small(words.text("Project memory saved.")));
    }
    ui.separator();
    ui.label(title(words.text("Night shift")));
    ui.label(small(words.text("Starts once between 23:00 and midnight local time if the computer is idle and the team is active. Pauses and game mode apply. Work can continue past midnight.")));
    if !app.sup.is_launched(team) { ui.colored_label(pal().ochre, words.text("The team is stopped.")); }
    if let Some((job,due)) = workday::pending(&app.store, team)? {
        let time = chrono::DateTime::from_timestamp_millis(due).ok_or_else(|| anyhow::anyhow!(words.text("Invalid start time")))?;
        ui.label(format!("{} · {job}", time.with_timezone(&chrono::Local).format("%d/%m %H:%M")));
        if now_ms() >= due.saturating_add(3_600_000) { ui.label(small(words.text("The start window has passed. Remove this task to queue it again."))); }
        if ui.add(secondary(words.text("Remove from queue"))).clicked() { workday::cancel(&app.store, team, due)?; }
    } else {
        let key = notes_id.with("night");
        let mut job = ui.data_mut(|d| d.get_temp::<String>(key)).unwrap_or_default();
        let field = ui.add(egui::TextEdit::multiline(&mut job).id(key.with("editor")).char_limit(4000).desired_rows(2).hint_text(words.text("What should the team do tonight?")));
        crate::text_menu::attach(field, &mut job);
        ui.data_mut(|d| d.insert_temp(key, job.clone()));
        if ui.add_enabled(!job.trim().is_empty(),secondary(words.text("Queue night task"))).clicked() {
            workday::queue(&app.store, team, &job, workday::next_night(chrono::Local::now())?.timestamp_millis())?;
            ui.data_mut(|d| d.remove_temp::<String>(key));
        }
    }
    if let Some(report) = workday::briefing(&app.store, team)? {
        ui.label(title(words.text("Last night shift · board status")));
        ui.label(small(report));
    }
    crate::lab::panel(app,ui,team)?;
    Ok(())
}

pub fn overview(app: &JarvisApp, ui: &mut egui::Ui, refresh: bool) {
    let words = Words::new(&app.prefs.ui_language);
    ui.label(heading(words.text("Subscriptions and usage")));
    let mut provider = adaptive::default_service(&app.store);
    ui.label(title(words.text("Planning and review for new coding teams")));
    ui.horizontal_wrapped(|ui| {
        for p in adaptive::SERVICES {
            let action = words.text("Choose {service}").replace("{service}", adaptive::label(p));
            if ui.selectable_label(provider == p, action).clicked() {
                match adaptive::set_default_service(&app.store,p) {
                    Ok(()) => provider = p,
                    Err(e) => { ui.colored_label(pal().red,e.to_string()); }
                }
            }
        }
    });
    ui.label(small(words.text("{service} plans, tests and approves the work. Anton sets the reasoning level. DeepSeek Flash writes and revises the code.")
        .replace("{service}", adaptive::label(provider))));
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
            ui.colored_label(pal().red, format!("{} {message}", words.text("Could not load model history.")));
            return;
        }
    };
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(title(words.text("DeepSeek via Go")));
            if price.tokens > 0 {
                let count = words.text("{count} tokens · 30 days").replace("{count}", &tokens(price.tokens));
                pill(ui, pal().accent_ink, &count);
                let range = format!("${:.2}–${:.2}", price.min, price.max);
                ui.label(small(words.text("Estimated direct cost {range}").replace("{range}", &range)));
            } else {
                ui.label(small(words.text("No Flash or Pro tokens recorded in the last 30 days.")));
            }
        });
        if price.tokens > 0 {
            ui.label(small(words.text("Based on logged tokens and December 2026 DeepSeek cache and peak rates. Excludes subscription fees.")));
        }
        let open = key.with("expanded");
        let mut expanded = ui.data_mut(|d| d.get_temp::<bool>(open)).unwrap_or_default();
        if ui.add(secondary(words.text("Model history"))).clicked() {
            expanded = !expanded;
            ui.data_mut(|d| d.insert_temp(open, expanded));
        }
        let panel = key.with("projects");
        let mut visible = ui.data_mut(|d| d.get_temp::<bool>(panel)).unwrap_or_default();
        if ui.add(secondary(words.text("Project tools"))).clicked() {
            visible = !visible;
            ui.data_mut(|d| d.insert_temp(panel, visible));
        }
        if visible {
            if let Err(e) = projects(app, ui, words) { ui.colored_label(pal().red, e.to_string()); }
        }
        if expanded {
            if rows.is_empty() { ui.label(small(words.text("No reviewed Go runs yet."))); }
            for row in rows {
                ui.separator();
                let category = history_label(words, &row.category);
                let service = history_label(words, &row.service);
                ui.label(title(format!("{} · {category} · {service}", row.team)));
                for (model, score) in [("Flash", &row.history.flash), ("Pro", &row.history.pro)] {
                    if score.approved == 0 && score.rejected == 0 { continue; }
                    let result = words.text("Approved {approved} · Changes requested {changes} · Tokens {tokens}")
                        .replace("{approved}", &score.approved.to_string())
                        .replace("{changes}", &score.rejected.to_string())
                        .replace("{tokens}", &tokens(score.tokens));
                    ui.label(small(format!("{model}   {result}")));
                }
                ui.label(small(if row.history.promote() {
                    words.text("Many changes requested in this group. Anton uses results across services to choose the reasoning level.")
                } else {
                    words.text("A change request means the reviewer asked for a revision.")
                }));
            }
            ui.label(small(words.text("Last 10 reviews per service, team and category in 30 days. Tokens cover the submission turn. Approval counts do not measure reviewer quality.")));
        }
    });
}

// These identifiers come from stored reviews. Keep their original values in
// the database and pass through unfamiliar service or category names.
fn history_label(words: Words, value: &str) -> &str {
    match value {
        "Gränssnitt" => words.text("Interface"),
        "Felsökning" => words.text("Debugging"),
        "Tester" => words.text("Tests"),
        "Dokumentation" => words.text("Documentation"),
        "Utveckling" => words.text("Development"),
        "Tidigare granskare" => words.text("Previous reviewer"),
        _ => value,
    }
}
