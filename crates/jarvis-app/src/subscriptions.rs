//! Subscription readings and review history. Aggregates are cached outside frame rendering.
use crate::{app::JarvisApp, language::Words, theme::*};
use jarvis_core::{adaptive, store::Store};
use std::{
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

type Report = (adaptive::Comparison, Vec<adaptive::Report>);

#[derive(Default)]
struct Dashboard {
    last_good: Option<Arc<Report>>,
    checked: Option<Instant>,
    pending: Option<mpsc::Receiver<anyhow::Result<Report>>>,
    failed: bool,
}

impl Dashboard {
    fn update(&mut self, app: &JarvisApp, ctx: &egui::Context, refresh: bool) {
        if let Some(reader) = &self.pending {
            match reader.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                Ok(Ok(report)) => {
                    self.last_good = Some(Arc::new(report));
                    self.failed = false;
                }
                Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => self.failed = true,
            }
            self.checked = Some(Instant::now());
            self.pending = None;
        }
        if !refresh && self.checked.is_some_and(|at| at.elapsed() < Duration::from_secs(60)) {
            return;
        }

        let path = app.store.path().to_owned();
        let ctx = ctx.clone();
        let (send, receive) = mpsc::channel();
        let worker = std::thread::Builder::new().name("anton-subscriptions".into());
        match app.sup.try_spawn_worker(worker, move || {
            let report = Store::open_reader(&path, Duration::from_millis(150))
                .and_then(|db| db.read_snapshot(adaptive::dashboard));
            if send.send(report).is_ok() {
                ctx.request_repaint();
            }
        }) {
            Ok(()) => self.pending = Some(receive),
            Err(_) => {
                self.failed = true;
                self.checked = Some(Instant::now());
            }
        }
    }
}

fn projects(app: &mut JarvisApp, ui: &mut egui::Ui, words: Words) -> anyhow::Result<()> {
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
        // The same look as other choices. The names are the owner's own and are not translated.
        let selection = &mut ui.visuals_mut().selection;
        (selection.bg_fill, selection.stroke.color) = (chosen(), pal().ink);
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
    // The field follows the database until the owner writes something in it.
    let (opened_id, newer_id) = (notes_id.with("opened"), notes_id.with("newer"));
    let current = workday::notes(&app.store, team)?;
    let mut opened = ui.data_mut(|d| d.get_temp::<String>(opened_id)).unwrap_or_else(|| current.clone());
    let mut text = ui.data_mut(|d| d.get_temp::<String>(notes_id)).unwrap_or_else(|| opened.clone());
    if text == opened && opened != current {
        opened.clone_from(&current);
        text = current;
    }
    let mut newer = ui.data_mut(|d| d.get_temp::<String>(newer_id));
    ui.label(title(words.text("Project memory")));
    ui.label(small(words.text("Notes for the selected team. Save a blank field to clear them.")));
    let field = ui.add(egui::TextEdit::multiline(&mut text).id(notes_id.with("editor")).char_limit(2000).desired_rows(2).desired_width(f32::INFINITY));
    crate::text_menu::attach(field, &mut text);
    crate::dialogs::unsaved::newer_text(ui, &mut newer, &mut text);
    let feedback = notes_id.with("saved");
    if ui.add(secondary(words.text("Save project memory"))).clicked() {
        let problem = match app.store.try_interactive_write(|| jarvis_core::edits::save_notes(&app.store, team, &opened, &text)) {
            Ok(saved) => {
                opened.clone_from(&saved);
                text.clone_from(&saved);
                newer = None;
                ui.data_mut(|d| d.insert_temp(feedback, saved));
                String::new()
            }
            Err(error) if crate::dialogs::unsaved::conflict(&error, &mut newer, &mut opened) => String::new(),
            Err(error) => format!("{error:#}"),
        };
        ui.data_mut(|d| d.insert_temp(notes_id.with("problem"), problem));
    }
    if let Some(problem) = ui.data(|d| d.get_temp::<String>(notes_id.with("problem"))).filter(|p| !p.is_empty()) {
        ui.colored_label(pal().red, crate::language::tr_text(problem));
    }
    ui.data_mut(|d| {
        d.insert_temp(notes_id, text.clone());
        d.insert_temp(opened_id, opened);
        match newer {
            Some(newer) => { d.insert_temp(newer_id, newer); }
            None => { d.remove_temp::<String>(newer_id); }
        }
    });
    if ui.data_mut(|d| d.get_temp::<String>(feedback)).as_ref() == Some(&text) {
        ui.label(small(words.text("Project memory saved.")));
    }
    ui.separator();
    let night = ui.add(secondary(words.text("Queue night task"))).clicked();
    crate::lab::panel(app,ui,team)?;
    if night { app.go(crate::app::Route::Night); }
    Ok(())
}

/// A failed click is gone in the next frame, so a busy database is told of in a message that stays.
fn tell(app: &mut JarvisApp, ui: &mut egui::Ui, error: &anyhow::Error) {
    if jarvis_core::store::is_busy_anyhow(error) {
        app.toast_err(crate::app::explain(error));
    } else {
        ui.colored_label(pal().red, error.to_string());
    }
}

pub fn overview(app: &mut JarvisApp, ui: &mut egui::Ui, refresh: bool) {
    let words = Words::new(&app.prefs.ui_language);
    ui.label(egui::RichText::new(words.text("Subscriptions and usage")).font(semibold(20.0)).color(pal().ink));
    let mut provider = adaptive::default_service(&app.store);
    ui.label(title(words.text("Planning and review for new coding teams")));
    ui.horizontal_wrapped(|ui| {
        for p in adaptive::SERVICES {
            let action = words.text("Choose {service}").replace("{service}", adaptive::label(p));
            if choice(ui, provider == p, &action, egui::Role::RadioButton).clicked() {
                match adaptive::set_default_service(&app.store,p) {
                    Ok(()) => provider = p,
                    Err(e) => tell(app, ui, &e),
                }
            }
        }
    });
    ui.label(small(words.text("{service} plans, tests and approves the work. Anton sets the reasoning level. DeepSeek Flash writes and revises the code.")
        .replace("{service}", adaptive::label(provider))));
    let key = ui.scope_id().with(("model-report", app.store.path()));
    let (report, loading, failed) = {
        // Only the UI touches this cache. Background reads return through the channel.
        let cache = ui.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<Dashboard>>>(key).clone());
        let mut state = cache.lock().unwrap_or_else(|e| e.into_inner());
        state.update(app, ui.ctx(), refresh);
        (state.last_good.clone(), state.pending.is_some(), state.failed)
    };
    if failed {
        ui.colored_label(pal().red, words.text("Could not load model history."));
    }
    let price = report.as_deref().map(|(price, _)| price);
    ui.add_space(S2);
    ui.scope(|ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(title(words.text("DeepSeek via Go")));
            if let Some(price) = price.filter(|p| p.tokens > 0) {
                let count = words.text("{count} tokens · 30 days").replace("{count}", &crate::language::tokens(price.tokens));
                ui.label(small(count));
                let range = format!("${:.2}–${:.2}", price.min, price.max);
                ui.label(small(words.text("Estimated direct cost {range}").replace("{range}", &range)));
            } else if price.is_some() {
                ui.label(small(words.text("No Flash or Pro tokens recorded in the last 30 days.")));
            }
            if loading {
                ui.label(small(words.text("Loading…")));
            }
        });
        if price.is_some_and(|p| p.tokens > 0) {
            ui.label(small(words.text("Based on logged tokens and December 2026 DeepSeek cache and peak rates. Excludes subscription fees.")));
        }
        let open = key.with("expanded");
        let mut expanded = ui.data_mut(|d| d.get_temp::<bool>(open)).unwrap_or_default();
        let panel = key.with("projects");
        let mut visible = ui.data_mut(|d| d.get_temp::<bool>(panel)).unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            if ui.add(secondary(words.text("Model history"))).clicked() {
                expanded = !expanded;
                ui.data_mut(|d| d.insert_temp(open, expanded));
            }
            if ui.add(secondary(words.text("Project tools"))).clicked() {
                visible = !visible;
                ui.data_mut(|d| d.insert_temp(panel, visible));
            }
        });
        if visible {
            if let Err(e) = projects(app, ui, words) { tell(app, ui, &e); }
        }
        if let Some((_, rows)) = report.as_deref().filter(|_| expanded) {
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
                        .replace("{tokens}", &crate::language::tokens(score.tokens));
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

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};
    use jarvis_core::supervisor::Supervisor;
    use std::{path::Path, sync::Arc, time::{Duration, Instant}};

    const EMPTY: &str = "No Flash or Pro tokens recorded in the last 30 days.";
    const FAILED: &str = "Could not load model history.";

    struct Page {
        app: JarvisApp,
        refresh: bool,
        refresh_time: Duration,
    }

    fn open(dir: &Path) -> Harness<'static, Page> {
        let sup = Supervisor::new(dir.join("jarvis.db"), dir.into(), "fixture".into(), Arc::new(|_| None));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.into(), sup).unwrap();
        app.prefs.ui_language = "en".into();
        let mut page = Harness::builder()
            .with_size(egui::vec2(1100., 850.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, page: &mut Page| {
                let refresh = std::mem::take(&mut page.refresh);
                let start = Instant::now();
                overview(&mut page.app, ui, refresh);
                if refresh {
                    page.refresh_time = start.elapsed();
                }
            }, Page { app, refresh: false, refresh_time: Duration::ZERO });
        wait_for(&mut page, EMPTY);
        page
    }

    fn wait_for(page: &mut Harness<'static, Page>, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while page.query_by_label_contains(text).is_none() {
            assert!(Instant::now() < deadline, "missing dashboard text: {text}");
            std::thread::sleep(Duration::from_millis(2));
            page.step();
        }
    }

    #[test]
    fn subscription_dashboard_defers_large_queries_past_the_refresh_frame() {
        let dir = tempfile::tempdir().unwrap();
        let mut page = open(dir.path());
        let db = rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap();
        db.execute_batch(
            "WITH RECURSIVE turns(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM turns WHERE n<64000)
             INSERT INTO turn_usage(team_id,member,provider,usage_mode,tier,model,effort,input_tokens,output_tokens,created_at)
             SELECT 'team-' || (n%16),'dev','opencode','balanced',2,'opencode-go/deepseek-v4.1-flash',
                    'default',300,50,unixepoch()*1000 FROM turns;"
        ).unwrap();
        let mut last = EMPTY.to_owned();
        let mut times = Vec::new();
        let mut immediate = 0;
        for i in 1..=5 {
            db.execute("UPDATE turn_usage SET input_tokens=?1 WHERE id=1", [i * 1_000_000]).unwrap();
            let price = adaptive::comparison(&page.state().app.store, 0).unwrap();
            let next = format!("Estimated direct cost ${:.2}–${:.2}", price.min, price.max);
            assert_ne!(last, next);
            page.state_mut().refresh = true;
            page.step();
            times.push(page.state().refresh_time);
            if page.query_by_label_contains(&last).is_none() {
                immediate += 1;
            }
            wait_for(&mut page, &next);
            last = next;
        }
        times.sort();
        eprintln!("16 teams, 64000 turns, median of five dashboard refresh frames: {:?}", times[2]);
        assert_eq!(immediate, 0, "the refresh frame must keep its previous report while the reader works");
    }

    #[test]
    fn subscription_dashboard_keeps_the_last_report_on_failure_and_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let mut page = open(dir.path());
        let db = rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap();
        db.execute_batch("ALTER TABLE go_reviews RENAME TO unavailable_reviews").unwrap();
        page.state_mut().refresh = true;
        page.step();
        wait_for(&mut page, FAILED);
        assert!(page.query_by_label(EMPTY).is_some(), "failed refresh discarded the previous report");
        assert!(page.query_by_label("Project tools").is_some());

        db.execute_batch("ALTER TABLE unavailable_reviews RENAME TO go_reviews").unwrap();
        page.state().app.store.record_turn_usage("team", "dev", "opencode", "balanced", 2,
            adaptive::FLASH, "default", 100, 50).unwrap();
        page.state_mut().refresh = true;
        page.step();
        wait_for(&mut page, "Estimated direct cost");
        assert!(page.query_by_label_contains(FAILED).is_none());
    }
}
