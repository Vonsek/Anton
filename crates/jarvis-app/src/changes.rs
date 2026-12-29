//! What a thread changed in the code: a line under its header, and a window where the owner
//! reads the changes and merges or discards them. Git runs on worker threads only.

use crate::app::{Dialog, JarvisApp, UndoAction};
use crate::language::Words;
use crate::theme::{self, *};
use egui::{vec2, CornerRadius, Margin, Rect, RichText, Sense, Stroke};
use jarvis_core::threads::changes::{self, names, Changes, Diff, Doing, FileChange, Kind, LineKind, Looked};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ROW: f32 = 20.0;
pub(crate) const FILE_ROW: f32 = 44.0;
/// A merge that takes longer than this says what it is doing.
const SHORT: Duration = Duration::from_secs(2);
/// Room for two line numbers and a sign.
const GUTTER: f32 = 112.0;

#[derive(Clone)]
pub enum Job {
    /// The owner said yes to the large files when true.
    Merge(Looked, bool),
    Discard(Looked),
    Undo(String),
    /// Go on without the repair of a change that was cut off.
    Leave,
    /// To an earlier version. Without a look it is the undo of that, from whatever is there now.
    Back(Option<Looked>, String),
}

#[derive(Default)]
struct Seen {
    /// The latest look. `Ok(None)` before the thread's first turn.
    latest: Option<Result<Option<Arc<Changes>>, String>>,
    /// The look stops when the last part is dropped.
    looking: Option<(Instant, Receiver<anyhow::Result<Option<Changes>>>, Arc<()>)>,
    next: Option<Instant>,
    busy: bool,
    job: Option<(Instant, Job, Receiver<anyhow::Result<String>>)>,
    /// Why the last merge or discard was refused.
    problem: Option<String>,
}

#[derive(Default)]
pub struct State {
    seen: HashMap<String, Seen>,
}

impl State {
    /// A merge, a discard or an undo is under way.
    pub(crate) fn works(&self) -> bool {
        self.seen.values().any(|seen| seen.job.is_some())
    }

    /// For a test that waits in vain.
    #[cfg(test)]
    pub(crate) fn told(&self) -> Vec<String> {
        self.seen.values().map(|s| format!("merge or discard under way: {}, look for {:?}, refused: {:?}",
            s.job.is_some(), s.looking.as_ref().map(|(began, ..)| began.elapsed()), s.problem)).collect()
    }
}

type Loaded = anyhow::Result<Diff>;

#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Discard,
    Large,
}

/// The open window.
#[derive(Default)]
pub struct View {
    id: String,
    file: Option<String>,
    /// The version of the files and the file it shows.
    shown: Option<((String, String), Result<Diff, String>)>,
    loading: Option<((String, String), Receiver<Loaded>)>,
    /// What the owner knows that they are looking at.
    version: Option<Looked>,
    asking: Option<Ask>,
}

/// Runs on a worker thread. The receiver only disappears when the window closes.
pub(crate) fn work<T: Send + 'static>(app: &JarvisApp, run: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Receiver<anyhow::Result<T>> {
    let (tx, rx) = channel();
    app.sup.spawn_worker(move || { tx.send(run()).ok(); });
    rx
}

pub(crate) fn receive<T>(rx: &Receiver<anyhow::Result<T>>) -> Option<anyhow::Result<T>> {
    match rx.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!("Försöket avbröts oväntat."))),
    }
}

pub(crate) fn busy(app: &JarvisApp, id: &str) -> bool {
    app.snap.team(id).is_some_and(|t| t.members.first().is_some_and(|m| t.rt(&m.id).status.is_busy()))
}

/// Looks at the files again when the thread starts or stops, and now and then in between.
pub(crate) fn look(app: &mut JarvisApp, id: &str) {
    let busy = busy(app, id);
    let seen = app.services.changes.seen.entry(id.to_owned()).or_default();
    let due = seen.latest.is_none() || seen.busy != busy || seen.next.is_none_or(|t| Instant::now() >= t);
    if seen.looking.is_some() || seen.job.is_some() || !due { return; }
    seen.busy = busy;
    let (db, thread) = (app.store.path().to_owned(), id.to_owned());
    let wanted = Arc::new(());
    let asked = Arc::downgrade(&wanted);
    let rx = work(app, move || changes::look(&jarvis_core::store::Store::open(&db)?, &thread, asked));
    if let Some(seen) = app.services.changes.seen.get_mut(id) { seen.looking = Some((Instant::now(), rx, wanted)); }
}

pub fn start(app: &mut JarvisApp, id: &str, job: Job) {
    if app.services.changes.seen.get(id).is_some_and(|s| s.job.is_some()) { return; }
    let (db, data, thread, what) = (app.store.path().to_owned(), app.data_dir.clone(), id.to_owned(), job.clone());
    let rx = work(app, move || {
        let store = jarvis_core::store::Store::open(&db)?;
        match what {
            Job::Merge(looked, large) => changes::merge(&store, &data, &thread, &looked, large),
            Job::Discard(looked) => changes::discard(&store, &data, &thread, &looked),
            Job::Undo(saved) => changes::undo(&store, &data, &thread, &saved).map(|_| saved),
            Job::Leave => changes::leave_as_it_is(&store, &data, &thread).map(|_| thread),
            Job::Back(looked, version) => {
                let looked = match looked {
                    Some(looked) => looked,
                    None => changes::load(&store, &thread)?.ok_or_else(|| anyhow::anyhow!(changes::CHANGED))?.looked(),
                };
                changes::history::go_back(&store, &data, &thread, &looked, &version)
            }
        }
    });
    let seen = app.services.changes.seen.entry(id.to_owned()).or_default();
    seen.problem = None;
    // Both read the same files, and the look would show what no longer is.
    seen.looking = None;
    seen.job = Some((Instant::now(), job, rx));
}

/// Lets a merge or discard finish before Anton closes. If it takes longer, the next start repairs it.
/// A look only has to stop, so that neither Git nor the copies of the files are left behind.
pub fn finish(app: &mut JarvisApp) {
    let wait = |until: Instant| until.saturating_duration_since(Instant::now());
    let seen = &mut app.services.changes.seen;
    let looks: Vec<_> = seen.values_mut().filter_map(|s| s.looking.take()).map(|(_, rx, _)| rx).collect();
    let until = Instant::now() + Duration::from_secs(30);
    for (.., rx) in seen.values_mut().filter_map(|s| s.job.take()) {
        rx.recv_timeout(wait(until)).ok();
    }
    let until = Instant::now() + Duration::from_secs(5);
    for rx in looks {
        rx.recv_timeout(wait(until)).ok();
    }
}

#[test]
fn closing_anton_stops_a_look_and_waits_until_it_has_cleaned_up() {
    use jarvis_core::supervisor::Supervisor;
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup.clone()).unwrap();
    let (wanted, cleaned) = (Arc::new(()), Arc::new(AtomicBool::new(false)));
    let (asked, done) = (Arc::downgrade(&wanted), cleaned.clone());
    let rx = work(&app, move || {
        let until = Instant::now() + Duration::from_secs(20);
        while asked.strong_count() > 0 && Instant::now() < until { std::thread::sleep(Duration::from_millis(5)); }
        let stopped = asked.strong_count() == 0;
        std::thread::sleep(Duration::from_millis(300));
        done.store(stopped, Ordering::SeqCst);
        Ok(None)
    });
    app.services.changes.seen.entry("tråd".into()).or_default().looking = Some((Instant::now(), rx, wanted));
    finish(&mut app);
    assert!(cleaned.load(Ordering::SeqCst), "Anton closed while a look was still going on");
    drop(app);
    sup.stop_all_and_wait(Duration::from_secs(5));
    dir.close().unwrap();
}

/// Takes in finished work. Runs once per frame.
pub fn tick(app: &mut JarvisApp) {
    let mut done = Vec::new();
    for (id, seen) in &mut app.services.changes.seen {
        if let Some((job, result)) = seen.job.as_ref().and_then(|(_, job, rx)| Some((job.clone(), receive(rx)?))) {
            // A look from before this finished shows what no longer is.
            (seen.job, seen.looking, seen.next) = (None, None, None);
            if result.is_ok() { seen.latest = None; }
            done.push((id.clone(), job, result));
        }
        if let Some((began, result)) = seen.looking.as_ref().and_then(|(began, rx, _)| Some((*began, receive(rx)?))) {
            seen.looking = None;
            seen.latest = Some(result.map(|c| c.map(Arc::new)).map_err(|e| format!("{e:#}")));
            // A large project takes longer to read, so it is read less often.
            let pause = Duration::from_secs(if seen.busy { 10 } else { 60 });
            seen.next = Some(Instant::now() + pause.max(began.elapsed() * 10));
        }
    }
    for (id, job, result) in done {
        let time = match &mut app.dialog { Some(Dialog::Time(view)) if view.id == id => Some(view), _ => None };
        if let (Some(time), Err(why)) = (time, &result) {
            time.refused(format!("{why:#}"));
            continue;
        }
        let time = matches!(&app.dialog, Some(Dialog::Time(view)) if view.id == id);
        let mut view = match &mut app.dialog { Some(Dialog::Changes(view)) if view.id == id => Some(view), _ => None };
        let open = view.is_some() || time;
        match (job, result) {
            (_, Err(why)) if open => {
                let why = format!("{why:#}");
                if let Some(seen) = app.services.changes.seen.get_mut(&id) {
                    // What the window shows is no longer so. The owner looks at the next one instead.
                    if let Some(view) = view.as_mut().filter(|_| why == changes::CHANGED) { (seen.latest, view.version) = (None, None); }
                    seen.problem = Some(why);
                }
                continue;
            }
            (_, Err(why)) => { app.toast_err(format!("{why:#}")); continue; }
            (Job::Merge(..), Ok(branch)) => app.toast(format!("Sammanslaget med {branch}")),
            (Job::Discard(_), Ok(saved)) => app.toast_undo("Ändringarna är borttagna", UndoAction::DiscardChanges { id: id.clone(), saved }),
            (Job::Undo(_), Ok(_)) | (Job::Back(None, _), Ok(_)) => app.toast("Ångrat"),
            (Job::Back(..), Ok(saved)) => app.toast_undo("Filerna är som de var då", UndoAction::GoBack { id: id.clone(), saved }),
            // The note under the thread's name says what it means.
            (Job::Leave, Ok(_)) => app.refresh(),
        }
        if open { app.dialog = None; }
    }
}

pub(crate) fn count(words: Words, files: usize) -> String {
    if files == 1 { words.text("1 file changed").into() } else { words.text("{count} files changed").replace("{count}", &files.to_string()) }
}

pub(crate) fn plus_minus(job: &mut egui::text::LayoutJob, added: usize, removed: usize) {
    let mut add = |text: String, color| job.append(&text, 10.0, egui::TextFormat::simple(medium(14.0), color));
    if added > 0 { add(format!("+{added}"), pal().green); }
    if removed > 0 { add(format!("−{removed}"), pal().red); }
}

/// The line under a thread's header. The main chat only has notes, about threads that are not shown.
pub fn line(app: &mut JarvisApp, ui: &mut egui::Ui, id: &str) {
    let main = id == jarvis_core::assistant::ID;
    let Some(t) = app.snap.team(id).filter(|t| if main { t.changes_note.is_some() } else { jarvis_core::threads::is_thread(id) && crate::home::project(t, |id| app.snap.team_name(id)).is_some() }) else { return };
    let own = !main && t.members.first().is_some_and(|m| m.worktree);
    let note = t.changes_note.clone().filter(|_| own || main);
    let waits = t.changes_waits;
    let words = Words::new(&app.prefs.ui_language);
    if own { look(app, id); }
    let (mut open, mut undo, mut noted, mut leave, mut time) = (false, None, false, false, None);
    egui::Frame::new().inner_margin(Margin { left: 28, right: 28, top: 0, bottom: 8 }).show(ui, |ui| {
        if !main { ui.horizontal(|ui| {
            // The same height all the time, so the conversation stays put.
            ui.set_min_height(24.0);
            let quiet = |icon: &str, text: &str| RichText::new(format!("{icon}  {text}")).size(14.0).color(pal().ink2);
            if !own {
                ui.label(quiet("\u{E24A}", words.text("Works directly in the project folder")));
                return;
            }
            match app.services.changes.seen.get(id).and_then(|s| s.latest.as_ref()) {
                None => {}
                Some(Err(why)) => { ui.label(quiet("\u{E278}", words.text("Could not read the changes"))).on_hover_text(crate::language::tr_text(why)); }
                Some(Ok(Some(c))) if !c.files.is_empty() => {
                    let mut text = egui::text::LayoutJob::default();
                    text.append(&format!("\u{E278}  {}", count(words, c.files.len())), 0.0, egui::TextFormat::simple(medium(14.0), pal().ink));
                    plus_minus(&mut text, c.added, c.removed);
                    text.append("\u{E13A}", 10.0, egui::TextFormat::simple(egui::FontId::proportional(14.0), pal().ink3));
                    open = ui.add(egui::Button::new(text).frame(false)).on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(words.text("Show the changes")).clicked();
                }
                Some(Ok(c)) => {
                    let saved = c.as_ref().and_then(|c| c.undo.as_ref());
                    if let Some(saved) = saved {
                        ui.label(quiet("\u{E278}", words.text("The discarded changes are saved")));
                        if ui.add(ghost(words.text("Undo"))).clicked() { undo = Some(saved.clone()); }
                    }
                    // There is nothing to open, so this is the only place that can say it.
                    if let Some(c) = c.as_ref().filter(|c| !c.left_out.is_empty()) {
                        ui.add(egui::Label::new(quiet("\u{E278}", &not_included(words, c))).truncate());
                    } else if saved.is_none() {
                        ui.label(quiet("\u{E278}", words.text("No changes yet")));
                    }
                }
            }
            if let Some(Ok(Some(c))) = app.services.changes.seen.get(id).and_then(|s| s.latest.as_ref()) {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = format!("{}  {}", crate::time_machine::ICON, crate::language::tr("Tidsmaskin"));
                    if ui.add(ghost(&label)).on_hover_text(crate::language::tr("Se hur projektet såg ut tidigare, och gå tillbaka dit")).clicked() { time = Some(c.clone()); }
                });
            }
        }); }
        if let Some(note) = &note {
            // Each line is about something of its own.
            let text: Vec<String> = note.lines().map(crate::language::tr_text).collect();
            ui.add(egui::Label::new(RichText::new(text.join("\n")).size(14.0).color(pal().red)).wrap());
            // Closing a reason to wait would only bring it back with the next try.
            if waits { leave = ui.add(ghost(words.text("Leave everything as it is"))).clicked(); }
            else { noted = ui.add(ghost(words.text("Close"))).clicked(); }
        }
    });
    if noted && changes::forget_note(&app.store, id).is_ok() { app.refresh(); }
    if open {
        if let Some(seen) = app.services.changes.seen.get_mut(id) { (seen.problem, seen.next) = (None, None); }
        app.dialog = Some(Dialog::Changes(View { id: id.to_owned(), ..Default::default() }));
    }
    if let Some(saved) = undo { start(app, id, Job::Undo(saved)); }
    if leave { start(app, id, Job::Leave); }
    if let Some(now) = time { app.dialog = Some(Dialog::Time(Box::new(crate::time_machine::View::new(id, now)))); }
}

fn not_included(words: Words, c: &Changes) -> String {
    words.text("Not included, because it is a link or a project of its own: {files}").replace("{files}", &names(&c.left_out))
}

pub fn show(app: &mut JarvisApp, ctx: &egui::Context, mut view: View) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let screen = ctx.content_rect().size();
    let (width, height) = ((screen.x - 112.0).clamp(280.0, 1240.0), (screen.y - 284.0).max(120.0));
    let working = busy(app, &view.id);
    let seen = app.services.changes.seen.get(&view.id);
    let (since, problem) = (seen.and_then(|s| s.job.as_ref()).map(|job| job.0), seen.and_then(|s| s.problem.clone()));
    let running = since.is_some();
    let latest = seen.and_then(|s| s.latest.clone());
    let current = match &latest { Some(Ok(Some(c))) if !c.files.is_empty() => Some(c.clone()), _ => None };
    // A folder that is on no branch is named instead. The merge then explains what to do.
    let into = current.as_ref().and_then(|c| c.into.clone()).or_else(|| app.snap.team(&view.id).and_then(|t| crate::home::project(t, |id| app.snap.team_name(id)))).unwrap_or_default();
    if let Some(c) = &current {
        view.version.get_or_insert_with(|| c.looked());
        load(app, &mut view, c);
    }

    let (mut job, mut closed) = (None, false);
    let (_, outside) = crate::dialogs::modal(ctx, "changes", width, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(words.text("Code changes")).font(semibold(20.0)).color(pal().ink));
            let Some(c) = &current else { return };
            ui.add_space(S2);
            let mut text = egui::text::LayoutJob::default();
            text.append(&count(words, c.files.len()), 0.0, egui::TextFormat::simple(egui::FontId::proportional(14.0), pal().ink2));
            plus_minus(&mut text, c.added, c.removed);
            ui.label(text);
        });
        if current.as_ref().is_some_and(|c| c.uncommitted) {
            crate::dialogs::help(ui, words.text("Includes work that is not committed yet."));
        }
        if let Some(c) = current.as_ref().filter(|c| !c.left_out.is_empty()) {
            crate::dialogs::help(ui, &not_included(words, c));
        }
        ui.add_space(S2);
        let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        match (&current, &latest) {
            (Some(c), _) => body(ui, words, &mut view, c, area),
            (None, latest) => {
                let text = match latest {
                    Some(Err(why)) => format!("{}. {}", words.text("Could not read the changes"), crate::language::tr_text(why)),
                    Some(Ok(Some(c))) if !c.left_out.is_empty() => not_included(words, c),
                    Some(_) => words.text("No changes yet").into(),
                    None => words.text("Loading…").into(),
                };
                ui.put(area, egui::Label::new(RichText::new(text).size(14.0).color(pal().ink2)).wrap());
            }
        }
        // The buttons stay below the whole area, also while a file loads and it is almost empty.
        ui.advance_cursor_after_rect(area);
        ui.add_space(S2);
        // A question, a problem or nothing, always with room for a line, so the buttons stay put.
        let asked = view.asking.zip(current.as_ref()).filter(|_| !running).map(|(ask, c)| match ask {
            Ask::Discard => words.text("Discard everything this thread has changed? You can undo it.").to_owned(),
            Ask::Large => words.text("{files} is very large and stays in the project's history for good. Merge anyway?").replace("{files}", &names(&c.large)),
        });
        let (note, color) = if let Some(question) = asked {
            (question, pal().ink)
        } else if let Some(why) = &problem {
            (crate::language::tr_text(why), pal().red)
        } else if working {
            (words.text("The thread is working. Wait until it is done or stop it first.").to_owned(), pal().ink2)
        } else {
            (String::new(), pal().ink2)
        };
        ui.vertical(|ui| {
            ui.set_min_height(20.0);
            if !note.is_empty() {
                ui.add(egui::Label::new(RichText::new(note).size(14.0).color(color)).wrap());
            }
        });
        ui.horizontal(|ui| {
            let Some(c) = current.as_ref().filter(|_| !running) else {
                if let Some(since) = since {
                    ui.add(egui::Spinner::new().size(20.0));
                    if let Some(doing) = changes::doing(&view.id).filter(|_| since.elapsed() > SHORT) {
                        ui.label(RichText::new(words.text(match doing {
                            Doing::Reading => "Reading the thread's files…",
                            Doing::Comparing => "Comparing with the project folder…",
                            Doing::Moving => "Putting the files in place…",
                        })).size(14.0).color(pal().ink2));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| closed = ui.add(secondary(words.text("Close"))).clicked());
                return;
            };
            if let Some(ask) = view.asking {
                let yes = match ask { Ask::Discard => words.text("Discard changes"), Ask::Large => words.text("Merge anyway") };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!working, danger(yes)).clicked() {
                        job = Some(match ask { Ask::Discard => Job::Discard(c.looked()), Ask::Large => Job::Merge(c.looked(), true) });
                    }
                    if ui.add(secondary(words.text("Cancel"))).clicked() { view.asking = None; }
                });
                return;
            }
            if ui.add_enabled(!working, danger(words.text("Discard changes"))).clicked() {
                if app.prefs.confirm_deletes { view.asking = Some(Ask::Discard) } else { job = Some(Job::Discard(c.looked())) }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = crate::home::trim_to(ui.painter(), &words.text("Merge into {branch}").replace("{branch}", &into), (ui.available_width() - 180.0).max(120.0), medium(14.0));
                if primary_when(ui, !working, &label, words.text("The thread is working. Wait until it is done or stop it first.")).clicked() {
                    if c.large.is_empty() { job = Some(Job::Merge(c.looked(), false)) } else { view.asking = Some(Ask::Large) }
                }
                closed = ui.add(secondary(words.text("Close"))).clicked();
            });
        });
    });
    if let Some(job) = job {
        view.asking = None;
        // The files are read again now and then, so the list can be newer than what the owner has read.
        if let Some(c) = current.filter(|c| view.version != Some(c.looked())) {
            // They look at this one now. One that comes later needs another look.
            view.version = Some(c.looked());
            if let Some(seen) = app.services.changes.seen.get_mut(&view.id) { seen.problem = Some(changes::CHANGED.into()); }
        } else {
            start(app, &view.id, job);
        }
    }
    (!closed && !outside).then_some(Dialog::Changes(view))
}

/// Reads the chosen file. The earlier text stays until the new one is here.
fn load(app: &JarvisApp, view: &mut View, c: &Arc<Changes>) {
    let file = c.files.iter().find(|f| Some(&f.path) == view.file.as_ref()).unwrap_or(&c.files[0]).clone();
    view.file = Some(file.path.clone());
    let key = (c.tree.clone(), file.path.clone());
    if let Some(result) = view.loading.as_ref().and_then(|(_, rx)| receive(rx)) {
        view.shown = view.loading.take().map(|(key, _)| (key, result.map_err(|e| format!("{e:#}"))));
    }
    let known = view.shown.as_ref().map(|s| &s.0) == Some(&key) || view.loading.as_ref().map(|l| &l.0) == Some(&key);
    if !known {
        let c = c.clone();
        view.loading = Some((key, work(app, move || c.diff(&file))));
    }
}

fn body(ui: &mut egui::Ui, words: Words, view: &mut View, c: &Changes, area: Rect) {
    // Side by side when there is room, otherwise the files above the text.
    let (files, text) = if area.width() >= 720.0 {
        let x = area.left() + 300.0;
        (Rect::from_min_max(area.min, egui::pos2(x, area.bottom())), Rect::from_min_max(egui::pos2(x + S3, area.top()), area.max))
    } else {
        let y = area.top() + (area.height() * 0.3).max(FILE_ROW);
        (Rect::from_min_max(area.min, egui::pos2(area.right(), y)), Rect::from_min_max(egui::pos2(area.left(), y + S2), area.max))
    };
    ui.scope_builder(egui::UiBuilder::new().max_rect(files), |ui| {
        ui.set_clip_rect(files.intersect(ui.clip_rect()));
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("changed-files").auto_shrink([false, false]).show_rows(ui, FILE_ROW, c.files.len(), |ui, range| {
            for file in &c.files[range] {
                if file_row(ui, words, file, view.file.as_ref() == Some(&file.path)).clicked() { view.file = Some(file.path.clone()); }
            }
        });
    });
    ui.painter().rect(text, CornerRadius::same(R_SM), pal().page, Stroke::new(1.0, pal().rule), egui::StrokeKind::Inside);
    let inner = text.shrink(1.0);
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
        ui.set_clip_rect(inner.intersect(ui.clip_rect()));
        let Some(((_, path), result)) = &view.shown else { return };
        let Some(file) = c.files.iter().find(|f| &f.path == path) else { return };
        ui.spacing_mut().item_spacing.y = 0.0;
        let title = file.old.as_ref().map_or(path.clone(), |old| format!("{old}  →  {path}"));
        egui::Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(title).font(medium(14.0)).color(pal().ink)).truncate());
        });
        ui.separator();
        let note = match result {
            Err(why) => Some(crate::language::tr_text(why)),
            Ok(_) if file.large => Some(words.text("This file is too large to show here.").into()),
            Ok(_) if file.binary => Some(words.text("This file is not text, so its content cannot be shown.").into()),
            Ok(diff) if diff.lines.is_empty() => Some(words.text("No lines have changed.").into()),
            Ok(diff) => { lines(ui, words, path, diff); None }
        };
        if let Some(note) = note {
            egui::Frame::new().inner_margin(Margin::same(12)).show(ui, |ui| ui.label(RichText::new(note).size(14.0).color(pal().ink2)));
        }
    });
}

pub(crate) fn file_row(ui: &mut egui::Ui, words: Words, file: &FileChange, chosen: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), FILE_ROW), Sense::click());
    let kind = match file.kind {
        Kind::New => Some((words.text("New file"), pal().green)),
        Kind::Deleted => Some((words.text("Deleted"), pal().red)),
        Kind::Renamed => Some((words.text("Renamed"), pal().blue)),
        Kind::Changed => None,
    };
    let label = format!("{}{}, +{} −{}", kind.map_or(String::new(), |k| format!("{}: ", k.0)), file.path, file.added, file.removed);
    theme::accessible(ui, &resp, egui::Role::Button, &label, rect.shrink2(vec2(2.0, 1.0)), R_SM);
    let p = ui.painter();
    if chosen || resp.hovered() {
        p.rect_filled(rect.shrink2(vec2(0.0, 1.0)), CornerRadius::same(R_SM), if chosen { pal().sunken } else { mix(pal().raised, pal().sunken, 0.5) });
    }
    let small = egui::FontId::proportional(12.0);
    let mut right = rect.right() - 14.0;
    for (n, sign, color) in [(file.removed, "−", pal().red), (file.added, "+", pal().green)] {
        if n == 0 { continue; }
        right = p.text(egui::pos2(right, rect.top() + 14.0), egui::Align2::RIGHT_CENTER, format!("{sign}{n}"), small.clone(), color).left() - 8.0;
    }
    let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
    let left = rect.left() + 12.0;
    p.text(egui::pos2(left, rect.top() + 14.0), egui::Align2::LEFT_CENTER, crate::home::trim_to(p, name, right - left, medium(14.0)), medium(14.0), pal().ink);
    let mut below = left;
    if let Some((word, color)) = kind {
        below = p.text(egui::pos2(left, rect.top() + 31.0), egui::Align2::LEFT_CENTER, word, small.clone(), color).right() + 8.0;
    }
    p.text(egui::pos2(below, rect.top() + 31.0), egui::Align2::LEFT_CENTER, crate::home::trim_to(p, folder, rect.right() - 14.0 - below, small.clone()), small, pal().ink3);
    resp.on_hover_text(&file.path).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Only the lines in view are laid out, so a long file costs as much as a short one.
pub(crate) fn lines(ui: &mut egui::Ui, words: Words, path: &str, diff: &Diff) {
    let font = egui::FontId::monospace(14.0);
    let letter = ui.painter().fonts_mut(|f| f.glyph_width(&font, 'm'));
    let rows = diff.lines.len() + diff.cut as usize;
    // Room for letters twice as wide, such as Chinese, only makes the area a little too wide.
    let width = (GUTTER + (diff.widest + 2) as f32 * letter).max(ui.available_width());
    egui::ScrollArea::both().id_salt(("diff", path)).auto_shrink([false, false]).show_rows(ui, ROW, rows, |ui, range| {
        for i in range {
            let (rect, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
            let Some(line) = diff.lines.get(i) else {
                let note = RichText::new(words.text("The rest is too long to show here.")).size(14.0).color(pal().ink2);
                ui.put(rect, egui::Label::new(note).halign(egui::Align::Min));
                continue;
            };
            let (sign, color) = match line.kind {
                LineKind::Added => ("+", Some(pal().green)),
                LineKind::Removed => ("−", Some(pal().red)),
                LineKind::Gap => ("", Some(pal().ink3)),
                LineKind::Same => ("", None),
            };
            let p = ui.painter();
            if let Some(color) = color {
                p.rect_filled(rect, CornerRadius::ZERO, if line.kind == LineKind::Gap { pal().sunken } else { wash(color) });
            }
            for (n, x) in [(line.old, 44.0), (line.new, 88.0)] {
                if let Some(n) = n { p.text(rect.left_center() + vec2(x, 0.0), egui::Align2::RIGHT_CENTER, n, egui::FontId::monospace(12.0), pal().ink3); }
            }
            p.text(rect.left_center() + vec2(100.0, 0.0), egui::Align2::CENTER_CENTER, sign, font.clone(), color.unwrap_or(pal().ink));
            let ink = if line.kind == LineKind::Gap { pal().ink3 } else { pal().ink };
            let at = Rect::from_min_max(rect.min + vec2(GUTTER, 0.0), rect.max);
            ui.scope_builder(egui::UiBuilder::new().max_rect(at).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                ui.add(egui::Label::new(RichText::new(&line.text).font(font.clone()).color(ink)).extend().selectable(!crate::rtl::has_rtl(&line.text)));
            });
        }
    });
}

/// Whether a merge, a discard or a step in time is going on.
pub(crate) fn running(app: &JarvisApp, id: &str) -> bool {
    app.services.changes.seen.get(id).is_some_and(|s| s.job.is_some())
}

/// The latest look, also one that is newer than what a window shows.
pub(crate) fn latest(app: &JarvisApp, id: &str) -> Option<Arc<Changes>> {
    match app.services.changes.seen.get(id)?.latest.as_ref()? { Ok(c) => c.clone(), Err(_) => None }
}
