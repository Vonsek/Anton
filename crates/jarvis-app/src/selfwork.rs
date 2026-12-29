//! What Anton wants to change in himself, what he is working on, and the way back.
//! Every button acts on the exact text or revision that is shown.
use crate::app::{JarvisApp, Route, SettingsTab};
use crate::language::Words;
use crate::prefs_ui::{row, slider_row, toggle};
use crate::theme::*;
use eframe::egui::{self, RichText};
use jarvis_core::selfbuild::changes::{self, Change, Origin, State};
use jarvis_core::selfbuild::source::{self, Source};

/// How many finished changes the history shows before "Show more".
const HISTORY: usize = 3;

/// Titles Anton writes himself are fixed phrases. A request keeps the owner's words.
fn title(words: Words, c: &Change) -> &str {
    if c.origin != Origin::Learned { return &c.title; }
    let fixed = jarvis_core::lessons::KINDS.iter().map(|k| k.label)
        .chain(["Turns that time out", "Conversations that grow too long", "Agents that crash"]);
    fixed.into_iter().find(|t| *t == c.title).map_or(c.title.as_str(), |t| words.text(t))
}

/// What the waiting update contains.
pub(crate) fn contents(app: &JarvisApp, words: Words) -> Vec<String> {
    let all = &app.release.changes;
    let Some(c) = all.iter().find(|c| c.state == State::Ready) else { return vec![] };
    std::iter::once(c).chain(all.iter().filter(|p| c.parts.contains(&p.id))).map(|c| title(words, c).to_owned()).collect()
}

fn proposals(app: &JarvisApp) -> Vec<Change> {
    let now = jarvis_core::model::now_ms();
    let mut list: Vec<_> = app.release.changes.iter()
        .filter(|c| c.state == State::Proposed || c.state == State::Later && c.until <= now).cloned().collect();
    list.sort_by_key(|c| (std::cmp::Reverse(c.rank()), c.id));
    list
}

/// One quiet line in the main chat. Nothing pops up.
pub(crate) fn badge(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let words = Words::new(&app.prefs.ui_language);
    let waits = app.release.changes.iter().any(|c| matches!(c.state, State::Owner | State::Grown));
    let n = proposals(app).len();
    if n == 0 && !waits { return; }
    let text = if waits { words.text("A change needs your answer").to_owned() } else {
        words.text("Suggestions for Anton: {count}").replace("{count}", &n.to_string())
    };
    // Ochre only when it waits for an answer. A suggestion can wait.
    let label = RichText::new(format!("{}  {text}", egui_phosphor::regular::WRENCH)).color(if waits { pal().ochre } else { pal().ink2 });
    let line = egui::Button::new(label).frame_when_inactive(false).stroke(egui::Stroke::NONE)
        .corner_radius(egui::CornerRadius::same(R_SM)).min_size(egui::vec2(0.0, 30.0));
    if ui.add(line).clicked() {
        app.go(Route::Settings(SettingsTab::SelfWork));
    }
    ui.add_space(S2);
}

fn dim(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.add(egui::Label::new(RichText::new(text).size(14.0).color(pal().ink2)).wrap());
}

fn problem(words: Words, c: &Change) -> Option<String> {
    let text = match c.note.as_deref()? {
        "no_source" => words.text("Anton needs his own copy of his source before he can change himself."),
        "source_dirty" => words.text("The source folder has changes that are not saved in Git."),
        "no_reviewer" | "no_team" => words.text("The development team has no independent reviewer."),
        "budget" => words.text("The monthly budget is used up."),
        "no_shell" => words.text("PowerShell 7 is missing. Anton needs it to test and build."),
        "test_reaches" => words.text("A new test can do more than compare values. It has not been run. Allow it only if you expected it."),
        "line_moved" => words.text("Anton's source has changed outside an approved change. Allow it only if you made the change yourself."),
        "line_behind" => words.text("The source folder lacks code that is in the version you run. Update the folder first."),
        "running_unknown" => words.text("Anton cannot tell which version you run, so an update could lose code. Install a finished release first."),
        "interrupted" => words.text("The update was interrupted. Anton put back the previous version and your data."),
        "not_started" => words.text("The update never began. Nothing was changed."),
        "replaced" => words.text("You installed another version during the update. It is still there."),
        "mixed" => words.text("The two program files do not belong together. Install Anton again."),
        "busy" => words.text("The computer is busy. Anton tries again soon."),
        "edited" => words.text("The text was changed after the approval. Approve it again."),
        "attempts" => words.text("The work did not pass the tests or the review."),
        "build" | "single_instance" | "rehearsal" | "upgrade" => words.text("The new version did not pass the build or the checks."),
        "rolled_back" => words.text("The new version did not start. Anton went back to the previous one."),
        note if note.starts_with("source_") => words.text("This folder cannot be used. Choose a separate Git copy of Anton that nobody else works in."),
        _ => return Some(format!("{}: {}", words.text("Error"), c.detail)),
    };
    Some(text.to_owned())
}

pub(crate) fn step(words: Words, state: State) -> &'static str {
    words.text(match state {
        State::Approved => "Waiting to start",
        State::Work => "Agents are working",
        State::Test => "Running all tests",
        State::Review => "Independent review",
        State::Owner => "Waiting for your review",
        State::Grown => "Larger than you approved",
        State::Build => "Building the new version",
        State::Verify => "Checking the new version",
        State::Ready => "Ready to install",
        State::Installing | State::Undoing => "Installing",
        State::Installed => "Installed",
        State::Undone => "Undone",
        State::Stopped => "Stopped",
        State::Failed => "Not finished",
        State::Proposed | State::Later | State::Never | State::Joined => "Suggestions",
    })
}

fn source_row(app: &mut JarvisApp, ui: &mut egui::Ui, words: Words) {
    let text = app.release.source.as_ref().map(|source| match source {
        Source::Ready(dir, _) => words.text("Anton works in his own copy: {path}").replace("{path}", &dir.display().to_string()),
        Source::Unset => words.text("Anton needs his own copy of his source before he can change himself.").to_owned(),
        Source::Missing(dir) => words.text("The source folder is missing: {path}").replace("{path}", &dir.display().to_string()),
        Source::Unusable(..) => words.text("This folder cannot be used. Choose a separate Git copy of Anton that nobody else works in.").to_owned(),
    });
    if let Some(text) = text { dim(ui, text); }
    ui.add_space(S1);
    if ui.add(secondary(words.text("Choose Anton's source folder"))).clicked() {
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            choose(app, words, &dir);
        }
    }
}

pub(crate) fn choose(app: &mut JarvisApp, words: Words, dir: &std::path::Path) {
    match app.patiently(|app| source::connect(&mut app.store, dir)) {
        Ok(_) => app.toast_info(words.text("Anton works in his own copy: {path}").replace("{path}", &dir.display().to_string())),
        Err(e) if e.to_string() == "source_busy" => app.toast_err(words.text("Finish or stop the current change first.")),
        Err(e) if e.to_string().starts_with("source_") =>
            app.toast_err(words.text("This folder cannot be used. Choose a separate Git copy of Anton that nobody else works in.")),
        Err(e) => app.toast_err(format!("{e:#}")),
    }
    app.dirty = true;
}

/// `first` is the change to answer first: only it has a filled button.
fn active(app: &mut JarvisApp, ui: &mut egui::Ui, words: Words, c: &Change, first: bool) {
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = S1;
        ui.label(RichText::new(title(words, c)).font(semibold(16.0)).color(pal().ink));
        for part in app.release.changes.iter().filter(|p| c.parts.contains(&p.id)) {
            dim(ui, format!("•  {}", title(words, part)));
        }
        pill(ui, if matches!(c.state, State::Owner | State::Grown) { pal().ochre } else { pal().blue }, step(words, c.state));
        if let Some(text) = problem(words, c) { dim(ui, text); }
        if c.state == State::Owner {
            if c.line.is_some() {
                // Who changed what there. Plain text from Git, never an instruction.
                dim(ui, c.detail.as_str());
            } else {
                dim(ui, words.text("These files protect you, your budget or the tests. Allow the change only if you expected it."));
            }
            for file in &c.guarded { ui.label(RichText::new(file).monospace().size(12.0).color(pal().ink)); }
        }
        if let Some(a) = &c.approval {
            let numbers = format!("{} / {} tokens · +/- {} / {}", crate::language::tokens(c.used), crate::language::tokens(a.tokens), c.lines, a.lines);
            // When it has grown, the numbers are what the button allows.
            if c.state == State::Grown { dim(ui, numbers); } else { ui.label(small(numbers)); }
        }
        ui.add_space(S1);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = S2;
            let go = match c.state {
                State::Owner => Some(("Allow this change", 0)),
                State::Grown => Some(("Allow this change", 1)),
                State::Ready if app.release.ready => Some(("Restart and update", 2)),
                _ => None,
            };
            if let Some((label, what)) = go {
                let label = words.text(label);
                if ui.add(if first { primary(label) } else { secondary(label) }).clicked() {
                    let result = match what {
                        0 => changes::allow_guarded(&app.store, c.id, c.question()),
                        1 => changes::allow_larger(&app.store, c.id),
                        _ => { let ctx = ui.ctx().clone(); app.restart_into_update(&ctx); Ok(()) }
                    };
                    app.act(result);
                }
            }
            if !matches!(c.state, State::Installing | State::Undoing) && ui.add(secondary(words.text("Stop"))).clicked() {
                let id = c.id;
                app.work(&format!("change:{id}"), move |sup| sup.stop_self_change(id), |app, result| {
                    app.act(result);
                });
            }
        });
    });
    ui.add_space(S3);
}

fn why(words: Words, c: &Change) -> String {
    match c.origin {
        Origin::Learned => words.text("Happened {count} times in {projects} projects.")
            .replace("{count}", &c.seen.to_string()).replace("{projects}", &c.reason),
        Origin::Asked => words.text("This came up in a conversation with you.").to_owned(),
        Origin::Reported => words.text("Reported from {project}. Times: {count}")
            .replace("{count}", &c.seen.to_string()).replace("{project}", &c.reason),
    }
}

fn suggestion(app: &mut JarvisApp, ui: &mut egui::Ui, words: Words, c: &Change, accounts: &str, busy: bool, alone: bool) {
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = S1;
        ui.horizontal(|ui| {
            let mut on = app.picked.contains(&c.id);
            if ui.checkbox(&mut on, RichText::new(format!("{}. {}", c.id, title(words, c))).font(semibold(16.0)).color(pal().ink)).changed() {
                if on { app.picked.insert(c.id); } else { app.picked.remove(&c.id); }
            }
        });
        // The owner approves this text, and the agents get it word for word. Show all of it.
        if title(words, c) != c.title { dim(ui, format!("”{}”", c.title)); }
        dim(ui, words.text("Goal: {text}").replace("{text}", &format!("”{}”", c.goal)));
        dim(ui, words.text("Measured by: {text}").replace("{text}", &format!("”{}”", c.acceptance)));
        dim(ui, why(words, c));
        let benefit = match c.benefit.as_str() {
            "reviews" => Some("Fewer returned tasks"),
            "failures" => Some("Fewer failed runs"),
            _ => None,
        };
        if let Some(text) = benefit { dim(ui, words.text(text)); }
        if let Some(text) = problem(words, c) { dim(ui, text); }
        ui.add(egui::Label::new(small(format!("≈ {} tokens · +/- {}{accounts}", crate::language::tokens(c.size.tokens()), c.size.lines()))).wrap());
        ui.add_space(S1);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = S2;
            // One filled button in the view: this one when there is nothing else to choose.
            let label = words.text("Build");
            if !busy && ui.add(if alone { primary(label) } else { secondary(label) }).clicked() { build(app, std::slice::from_ref(c)); }
            for (label, forever) in [("Not now", false), ("Never", true)] {
                if ui.add(quiet(words.text(label))).clicked() {
                    let result = changes::decline(&app.store, c.id, forever);
                    app.act(result);
                    app.picked.remove(&c.id);
                }
            }
        });
    });
    ui.add_space(S2);
}

fn build(app: &mut JarvisApp, shown: &[Change]) {
    let result = changes::approve_shown(&app.store, shown);
    if app.act(result).is_some() {
        app.picked.clear();
        app.sup.signal_work();
    }
}

/// Whether this change has a button that the owner should press.
fn asks(app: &JarvisApp, c: &Change) -> bool {
    matches!(c.state, State::Owner | State::Grown) || c.state == State::Ready && app.release.ready
}

pub fn page(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let words = Words::new(&app.prefs.ui_language);
    // A folder that is missing stops everything, so it comes first. One that works is a detail.
    let missing = app.release.source.as_ref().is_some_and(|source| !matches!(source, Source::Ready(..)));
    if missing {
        source_row(app, ui, words);
        ui.add_space(S4);
    }
    let current = changes::pick(&app.release.changes).cloned();
    let mut answered = false;
    if let Some(c) = &current {
        answered = asks(app, c);
        active(app, ui, words, c, true);
    }
    // Approvals that wait for it.
    let next: Vec<_> = app.release.changes.iter().rev()
        .filter(|c| c.state.open() && current.as_ref().is_some_and(|now| now.id != c.id)).cloned().collect();
    for c in &next {
        active(app, ui, words, c, !answered);
        answered |= asks(app, c);
    }

    ui.label(crate::theme::title(words.text("Suggestions")));
    dim(ui, words.text("Nothing is built until you approve it."));
    ui.add_space(S2);
    let mut list = proposals(app);
    list.truncate(12);
    let accounts = app.release.accounts.iter().map(|a| {
        let name = a.name.as_deref().map(|n| format!(" ({n})")).unwrap_or_default();
        let left = a.left.map(|n| format!(" {n} %")).unwrap_or_default();
        format!(" · {}{name}{left}", a.provider.label())
    }).collect::<String>();
    for c in &list { suggestion(app, ui, words, c, &accounts, current.is_some(), list.len() == 1 && !answered); }
    app.picked.retain(|id| list.iter().any(|c| c.id == *id));
    if current.is_none() && app.picked.len() > 1 {
        let label = format!("{} ({})", words.text("Build"), app.picked.len());
        if ui.add(primary(&label)).clicked() {
            let shown: Vec<_> = list.iter().filter(|c| app.picked.contains(&c.id)).cloned().collect();
            build(app, &shown);
        }
    }
    ui.add_space(S4);

    let past: Vec<_> = app.release.changes.iter()
        .filter(|c| matches!(c.state, State::Installed | State::Undone | State::Failed | State::Stopped)).take(20).cloned().collect();
    if !past.is_empty() {
        ui.label(crate::theme::title(words.text("History")));
        ui.add_space(S2);
        let open_id = egui::Id::unique("self-history-open");
        let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
        // The way back to the previous version never folds away.
        let kept = |i: usize, c: &Change| open || i < HISTORY || app.release.undoable == Some(c.id);
        let shown: Vec<_> = past.iter().enumerate().filter(|(i, c)| kept(*i, *c)).map(|(_, c)| c).collect();
        let hidden = past.len() - shown.len();
        for c in shown {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(title(words, c)).size(14.0).color(pal().ink));
                dim(ui, format!("{} · {}", step(words, c.state), ago_in(words, c.installed_at.unwrap_or(c.updated_at))));
            });
            if let Some(text) = problem(words, c) { dim(ui, text); }
            if let Some(path) = &c.kept {
                dim(ui, words.text("The other data file is kept here: {path}").replace("{path}", &path.display().to_string()));
            }
            if c.state == State::Installed && current.is_none() {
                if app.release.undoable == Some(c.id) {
                    let replaces = jarvis_core::selfbuild::release::undo_replaces_data(&app.store, c).unwrap_or(false);
                    if replaces { dim(ui, words.text("Going back also restores the data from before the update. The newer data is kept in a copy.")); }
                    if ui.add(secondary(words.text("Go back to the previous version"))).clicked() {
                        let ctx = ui.ctx().clone();
                        app.undo_update(&ctx, c.id);
                    }
                }
            }
            ui.add_space(S2);
        }
        if hidden > 0 || open && past.len() > HISTORY {
            let label = if open { words.text("Show fewer").to_owned() } else {
                words.text("Show more ({count})").replace("{count}", &hidden.to_string())
            };
            if ui.add(quiet(&label)).clicked() { ui.data_mut(|d| d.insert_temp(open_id, !open)); }
        }
        ui.add_space(S3);
    }

    let p = &mut app.prefs;
    let mut changed = row(ui, "Uppdatera automatiskt", "När inget körs. Annars frågar Anton en gång för varje uppdatering.", |ui| toggle(ui, &mut p.self_install));
    changed |= row(ui, "Bygg små förbättringar utan att fråga", "Bara problem som Anton själv har räknat. Ändringar av skydd, budget eller tester väntar alltid på dig.", |ui| toggle(ui, &mut p.self_build_auto));
    if p.self_build_auto {
        changed |= slider_row(ui, "Gräns för 30 dagar", "", egui::Slider::new(&mut p.self_build_limit_m, 1..=100).suffix(" M tokens"));
    }
    if changed { app.save_choice(); }
    if !missing {
        ui.add_space(S3);
        source_row(app, ui, words);
    }
}
