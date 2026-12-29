//! Bring in chats, projects and memory from Claude. Reading files happens off the interface thread.
use crate::app::{JarvisApp, Route};
use crate::language::Words;
use crate::theme::{self, *};
use egui::RichText;
use jarvis_core::claude_import::{self as import, Brought, Chat, Found, NoteFile, Places, Project};
use jarvis_core::store::Store;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

/// How many of the newest chats are ticked when a project is opened.
const NEWEST: usize = 3;
const PAGE: usize = 8;

enum Done {
    Found(anyhow::Result<Found>),
    Brought(String, anyhow::Result<Brought>),
    Shared(anyhow::Result<usize>),
    /// The project folder, the chat and how many messages were new.
    More(String, String, anyhow::Result<usize>),
}

#[derive(Default)]
pub struct State {
    /// Where to look. Tests set their own folders, and the app uses the ones on this computer.
    pub places: Option<Places>,
    pub found: Option<Found>,
    work: Option<Receiver<Done>>,
    /// The project that something is brought in from, and how to stop it.
    stop: Option<(String, Arc<AtomicBool>)>,
    query: String,
    all: bool,
    open: HashSet<String>,
    /// Projects that have been opened. What the owner unticked there stays unticked.
    ticked: HashSet<String>,
    chats: HashSet<String>,
    notes: HashSet<PathBuf>,
    read: Option<PathBuf>,
    pages: HashMap<String, usize>,
    /// What happened, by project folder. The empty name is Claude's instructions for all projects.
    said: HashMap<String, String>,
}

impl State {
    /// An import that never ends by itself.
    #[cfg(test)]
    pub fn pretend(&mut self, folder: &str) -> (Arc<AtomicBool>, Box<dyn std::any::Any>) {
        let (send, receive) = channel::<Done>();
        let stop = Arc::new(AtomicBool::new(false));
        (self.work, self.stop) = (Some(receive), Some((folder.to_owned(), stop.clone())));
        (stop, Box::new(send))
    }

    /// An import that was stopped before anything was saved.
    #[cfg(test)]
    pub fn pretend_stopped(&mut self, folder: &str) {
        let (send, receive) = channel();
        let _ = send.send(Done::Brought(folder.to_owned(), Ok(Brought { stopped: true, ..Brought::default() })));
        self.work = Some(receive);
    }

    /// The conversation is gone, so the chat can be brought in again.
    pub fn forget(&mut self, thread: &str) {
        for chat in self.found.iter_mut().flat_map(|f| &mut f.projects).flat_map(|p| &mut p.chats) {
            if chat.thread.as_deref() == Some(thread) { (chat.thread, chat.more) = (None, false); }
        }
    }

    fn start(&mut self, ctx: &egui::Context, work: impl FnOnce() -> Done + Send + 'static) {
        let (send, receive) = channel();
        self.work = Some(receive);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(work());
            ctx.request_repaint();
        });
    }
}

fn look(app: &mut JarvisApp, ctx: &egui::Context) {
    if app.migrate.claude.places.is_none() && app.run_provider_checks {
        app.migrate.claude.places = Some(Places::on_this_computer());
    }
    let Some(Places { claude, desktop }) = &app.migrate.claude.places else { return };
    let (places, db) = (Places { claude: claude.clone(), desktop: desktop.clone() }, app.store.path().to_owned());
    app.migrate.claude.start(ctx, move || Done::Found(Store::open(&db).map(|store| import::scan(&store, &places))));
}

fn poll(app: &mut JarvisApp, words: Words) {
    let state = &mut app.migrate.claude;
    let done = match state.work.as_ref().map(Receiver::try_recv) {
        Some(Ok(done)) => done,
        Some(Err(TryRecvError::Disconnected)) => {
            (state.work, state.stop) = (None, None);
            state.found.get_or_insert_with(Found::default);
            return;
        }
        _ => return,
    };
    (state.work, state.stop) = (None, None);
    let failed = |err: anyhow::Error| words.text("Could not bring it in: {error}").replace("{error}", &crate::language::tr_text(format!("{err:#}")));
    match done {
        Done::Found(Ok(found)) => state.found = Some(found),
        Done::Found(Err(err)) => {
            state.found = Some(Found::default());
            app.toast_err(failed(err));
        }
        Done::Shared(result) => {
            let text = match result {
                Ok(new) => words.text("New notes in memory: {count}").replace("{count}", &new.to_string()),
                Err(err) => failed(err),
            };
            state.said.insert(String::new(), text);
        }
        Done::More(folder, _, Err(err)) => { state.said.insert(folder, failed(err)); }
        Done::More(folder, chat, Ok(new)) => {
            state.said.insert(folder, words.text("New messages from Claude: {count}").replace("{count}", &new.to_string()));
            for c in state.found.iter_mut().flat_map(|f| &mut f.projects).flat_map(|p| &mut p.chats).filter(|c| c.id == chat) { c.more = false; }
            app.dirty = true;
        }
        Done::Brought(folder, Err(err)) => { state.said.insert(folder, failed(err)); }
        Done::Brought(folder, Ok(brought)) => {
            let mut text = words.text("Brought in {chats} chats and {notes} new notes.")
                .replace("{chats}", &brought.chats.len().to_string()).replace("{notes}", &brought.notes.to_string());
            if brought.stopped { text = format!("{} {text}", words.text("Stopped.")); }
            if brought.empty > 0 {
                text.push(' ');
                text.push_str(&words.text("Nothing was said in {count} of the chats.").replace("{count}", &brought.empty.to_string()));
            }
            for error in brought.failed { text.push('\n'); text.push_str(&failed(anyhow::anyhow!(error))); }
            if let Some(project) = state.found.iter_mut().flat_map(|f| &mut f.projects).find(|p| p.folder == folder) {
                for (chat, thread) in &brought.chats {
                    if let Some(c) = project.chats.iter_mut().find(|c| c.id == *chat) { c.thread = Some(thread.clone()); }
                    state.chats.remove(chat);
                }
                // Notes come last, so none was saved when it was stopped.
                if !brought.stopped { for note in &project.notes { state.notes.remove(&note.file); } }
            }
            state.said.insert(folder, text);
            app.dirty = true;
        }
    }
}

pub(super) fn show(app: &mut JarvisApp, ui: &mut egui::Ui, words: Words) {
    poll(app, words);
    if app.migrate.claude.found.is_none() && app.migrate.claude.work.is_none() { look(app, ui.ctx()); }
    ui.label(theme::title(words.text("From Claude")));
    ui.add_space(S1);
    super::intro(ui, words.text("Go on in Anton with your code chats from Claude. Open a project, tick what you want and bring it in. Nothing in Claude is changed."));
    super::intro(ui, words.text("Nothing leaves this computer when you bring it in. Once you write in the conversation, what you brought in is sent to the AI service it uses. Old approvals do not count in Anton."));
    ui.add_space(S2);
    let Some(found) = app.migrate.claude.found.take() else {
        if app.migrate.claude.work.is_some() {
            ui.horizontal(|ui| { ui.spinner(); ui.label(words.text("Looking for your chats…")); });
        }
        return;
    };
    let busy = app.migrate.claude.work.is_some();
    ui.horizontal(|ui| {
        let state = &mut app.migrate.claude;
        let hint = words.text("Search chats and projects");
        let field = ui.add(egui::TextEdit::singleline(&mut state.query).hint_text(hint).desired_width(360.0));
        field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, hint));
        crate::text_menu::attach(field, &mut state.query);
        if ui.add_enabled(!busy, secondary(words.text("Refresh"))).clicked() { look(app, ui.ctx()); }
    });
    let unsure = found.projects.iter().flat_map(|p| &p.chats).filter(|c| !c.owner).count();
    if unsure > 0 {
        ui.checkbox(&mut app.migrate.claude.all, words.text("Also show chats where no message from you was found ({count})").replace("{count}", &unsure.to_string()));
    }
    ui.add_space(S2);
    let query = app.migrate.claude.query.trim().to_lowercase();
    let all = app.migrate.claude.all;
    let mut any = false;
    for project in &found.projects {
        let whole = [&project.name, &project.folder].iter().any(|t| t.to_lowercase().contains(&query));
        let chats: Vec<&Chat> = project.chats.iter().filter(|c| all || c.owner)
            .filter(|c| whole || c.title.to_lowercase().contains(&query)).collect();
        if chats.is_empty() && (project.notes.is_empty() || !whole) { continue; }
        any = true;
        ui.push_id(&project.folder, |ui| card(app, ui, words, project, &chats, !query.is_empty(), busy));
        ui.add_space(S2);
    }
    if !any {
        ui.label(small(words.text(if query.is_empty() { "No chats from Claude were found on this computer." } else { "No matches" })));
    }
    if let Some(note) = found.shared.as_ref().filter(|_| query.is_empty()) {
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(theme::title(words.text("Claude's instructions for all projects")));
            note_row(app, ui, words, note);
            super::intro(ui, words.text("Anton removes passwords and keys he recognizes, but can miss some. Personal details are not removed. What you bring in is sent to the AI service once you write in a chat that uses it."));
            let picked = app.migrate.claude.notes.contains(&note.file);
            if ui.add_enabled(picked && !busy, secondary(words.text("Save in Anton's memory"))).clicked() {
                let (note, db) = (note.clone(), app.store.path().to_owned());
                app.migrate.claude.notes.remove(&note.file);
                app.migrate.claude.start(ui.ctx(), move || Done::Shared(Store::open(&db).and_then(|store| import::save_note(&store, &note, None))));
            }
            if let Some(text) = app.migrate.claude.said.get("") { ui.label(small(text)); }
        });
        ui.add_space(S2);
    }
    if found.programs + found.unreadable > 0 {
        ui.label(small(words.text("Not in the list: {programs} chats started by other programs, and {unreadable} that are empty or could not be read.")
            .replace("{programs}", &found.programs.to_string()).replace("{unreadable}", &found.unreadable.to_string())));
    }
    ui.label(small(words.text("Chats and projects on claude.ai are kept in your Claude account and cannot be brought in here yet.")));
    app.migrate.claude.found = Some(found);
}

fn card(app: &mut JarvisApp, ui: &mut egui::Ui, words: Words, project: &Project, chats: &[&Chat], searching: bool, busy: bool) {
    let name = if project.folder.is_empty() { words.text("Without a project") } else { &project.name };
    let count = words.text("Chats: {count}").replace("{count}", &chats.len().to_string());
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let open = app.migrate.claude.open.contains(&project.folder);
        let (rect, head) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
        theme::accessible(ui, &head, egui::Role::Button, &format!("{name}, {count}"), rect, R_SM);
        let p = ui.painter();
        p.text(rect.left_center(), egui::Align2::LEFT_CENTER, if open || searching { "\u{E136}" } else { "\u{E13A}" }, egui::FontId::proportional(14.0), pal().ink2);
        let latest = chats.first().map(|c| format!(" · {}", day(c.at))).unwrap_or_default();
        let side = p.text(rect.right_center(), egui::Align2::RIGHT_CENTER, format!("{count}{latest}"), egui::FontId::proportional(14.0), pal().ink2);
        let room = side.left() - rect.left() - 34.0;
        let line = |y: f32, text: &str, font: egui::FontId, ink| {
            let text = crate::home::trim_to(p, text, room, font.clone());
            p.text(egui::pos2(rect.left() + 22.0, y), egui::Align2::LEFT_CENTER, text, font, ink);
        };
        if project.folder.is_empty() {
            line(rect.center().y, name, medium(16.0), pal().ink);
        } else {
            line(rect.top() + 11.0, name, medium(16.0), pal().ink);
            line(rect.top() + 31.0, &project.folder, egui::FontId::proportional(12.0), pal().ink3);
        }
        if head.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !searching {
            let state = &mut app.migrate.claude;
            if !state.open.remove(&project.folder) {
                state.open.insert(project.folder.clone());
                if state.ticked.insert(project.folder.clone()) { state.chats.extend(project.chats.iter().filter(|c| c.owner && c.thread.is_none()).take(NEWEST).map(|c| c.id.clone())); }
            }
        }
        if !open && !searching {
            working(app, ui, words, project);
            return;
        }
        ui.add_space(S2);
        if project.network {
            super::intro(ui, words.text("The folder is on the network. Anton looks for it when you bring something in."));
        } else if !project.exists && !project.folder.is_empty() {
            super::intro(ui, words.text("The folder no longer exists. The chats become conversations without a project."));
        }
        let shown = app.migrate.claude.pages.get(&project.folder).copied().unwrap_or(PAGE);
        for chat in chats.iter().take(shown) { chat_row(app, ui, words, project, chat, busy); }
        if chats.len() > shown && ui.add(ghost(&words.text("Show more ({count})").replace("{count}", &(chats.len() - shown).to_string()))).clicked() {
            app.migrate.claude.pages.insert(project.folder.clone(), shown + 4 * PAGE);
        }
        if !project.notes.is_empty() {
            ui.add_space(S2);
            ui.label(RichText::new(words.text("What Claude remembers about this project")).font(medium(14.0)));
            for note in &project.notes { note_row(app, ui, words, note); }
        }
        ui.add_space(S2);
        let state = &app.migrate.claude;
        let picked: Vec<Chat> = project.chats.iter().filter(|c| state.chats.contains(&c.id)).cloned().collect();
        let notes: Vec<NoteFile> = project.notes.iter().filter(|n| state.notes.contains(&n.file)).cloned().collect();
        let reachable = project.exists || project.network;
        let label = if picked.is_empty() && notes.is_empty() && reachable {
            words.text("Bring in only the project").to_owned()
        } else {
            words.text("Bring in selected ({count})").replace("{count}", &(picked.len() + notes.len()).to_string())
        };
        super::intro(ui, words.text("Anton removes passwords and keys he recognizes, but can miss some. Personal details are not removed. What you bring in is sent to the AI service once you write in a chat that uses it."));
        // One main button at a time: with several projects open, none of them is it.
        let button = if state.open.len() == 1 && !searching { primary(&label) } else { secondary(&label) };
        if ui.add_enabled(!busy && (reachable || !picked.is_empty()), button).clicked() {
            let (project, db, data) = (Project { chats: vec![], notes: vec![], ..project.clone() }, app.store.path().to_owned(), app.data_dir.clone());
            app.migrate.claude.said.remove(&project.folder);
            let stop = Arc::new(AtomicBool::new(false));
            app.migrate.claude.stop = Some((project.folder.clone(), stop.clone()));
            app.migrate.claude.start(ui.ctx(), move || Done::Brought(project.folder.clone(),
                Store::open(&db).and_then(|mut store| import::bring_until(&mut store, &data, &project, &picked, &notes, &stop))));
        }
        working(app, ui, words, project);
        if let Some(text) = app.migrate.claude.said.get(&project.folder) { ui.label(small(text)); }
    });
}

/// Shown also when the project is closed, so that it can always be stopped.
fn working(app: &JarvisApp, ui: &mut egui::Ui, words: Words, project: &Project) {
    let Some((_, stop)) = app.migrate.claude.stop.as_ref().filter(|(folder, _)| *folder == project.folder) else { return };
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(words.text("Bringing it in…"));
        if ui.add_enabled(!stop.load(Ordering::Relaxed), secondary(words.text("Cancel"))).clicked() { stop.store(true, Ordering::Relaxed); }
    });
}

fn chat_row(app: &mut JarvisApp, ui: &mut egui::Ui, words: Words, project: &Project, chat: &Chat, busy: bool) {
    ui.horizontal(|ui| {
        ui.set_min_height(30.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(thread) = &chat.thread {
                if ui.add(ghost(words.text("Open"))).clicked() {
                    // It may have been archived since it was brought in.
                    if jarvis_core::threads::archived(&app.store, thread) {
                        app.restore_thread(thread);
                    } else {
                        app.refresh();
                        app.go(Route::Team(thread.clone()));
                    }
                }
                if ui.add_enabled(!busy, ghost(words.text("Remove from Anton"))).clicked() { app.ask_remove_imported(thread, &chat.title); }
                if chat.more {
                    if ui.add_enabled(!busy, ghost(words.text("Get new messages"))).clicked() {
                        let (project, chat, db) = (Project { chats: vec![], notes: vec![], ..project.clone() }, chat.clone(), app.store.path().to_owned());
                        app.migrate.claude.said.remove(&project.folder);
                        app.migrate.claude.start(ui.ctx(), move || Done::More(project.folder.clone(), chat.id.clone(),
                            Store::open(&db).and_then(|store| import::refresh(&store, &project, &chat))));
                    }
                    pill(ui, pal().ochre, words.text("More in Claude"));
                } else {
                    ui.label(small(words.text("In Anton")));
                }
            }
            ui.label(small(format!("{} · {}", day(chat.at), size(chat.bytes))));
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let title = crate::home::trim_to(ui.painter(), &chat.title, ui.available_width() - 40.0, egui::FontId::proportional(14.0));
                let state = &mut app.migrate.claude;
                let mut on = chat.thread.is_some() || state.chats.contains(&chat.id);
                if ui.add_enabled(chat.thread.is_none(), egui::Checkbox::new(&mut on, title)).on_hover_text(&chat.title).changed() {
                    if on { state.chats.insert(chat.id.clone()); } else { state.chats.remove(&chat.id); }
                }
            });
        });
    });
}

fn note_row(app: &mut JarvisApp, ui: &mut egui::Ui, words: Words, note: &NoteFile) {
    let state = &mut app.migrate.claude;
    let open = state.read.as_ref() == Some(&note.file);
    ui.horizontal(|ui| {
        let mut on = state.notes.contains(&note.file);
        if ui.checkbox(&mut on, &note.name).changed() {
            if on { state.notes.insert(note.file.clone()); } else { state.notes.remove(&note.file); }
        }
        if ui.push_id(&note.file, |ui| ui.add(ghost(words.text(if open { "Hide" } else { "Read" })))).inner.clicked() {
            state.read = (!open).then(|| note.file.clone());
        }
    });
    if open {
        egui::Frame::new().fill(pal().sunken).corner_radius(egui::CornerRadius::same(R_SM)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt(&note.file).max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(&note.text).size(14.0)).wrap());
            });
        });
    }
}

fn day(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()).unwrap_or_default()
}

fn size(bytes: u64) -> String {
    if bytes < 1024 * 1024 { format!("{} kB", bytes.div_ceil(1024)) } else { format!("{:.1} MB", bytes as f64 / 1_048_576.0) }
}
