//! Two proposals: the owner writes once, two threads solve it, and he sees them side by side
//! while they work and when they are done. Choosing one archives the other, which can be undone.

use crate::app::{Dialog, JarvisApp, Route};
use crate::changes as code;
use crate::language::{tr, tr_activity, tr_text, Words};
use crate::theme::{self, *};
use crate::time_machine::{self, Shown};
use egui::{pos2, vec2, Align, Align2, CornerRadius, Layout, Margin, Rect, RichText, Sense, Stroke};
use egui_phosphor::regular as icon;
use jarvis_core::assistant::NAME;
use jarvis_core::model::{RunStatus, USER};
use jarvis_core::pairs::{self, LETTERS};
use jarvis_core::threads::changes::{Changes, FileChange};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

pub const ICON: &str = icon::COLUMNS;

/// Before it begins: the job, where, and what each of the two aims for.
pub struct Start {
    /// The conversation it was written in.
    from: String,
    written: String,
    text: String,
    project: Option<String>,
    ideas: [String; 2],
}

impl Start {
    pub fn written(&self) -> String { format!("{}{:?}", self.text, self.ideas) }
}

/// The version and the file.
type Key = (String, String);

#[derive(Default)]
struct Side {
    shown: Option<(Key, Result<Shown, String>)>,
    reading: Option<(Key, Receiver<anyhow::Result<time_machine::Read>>)>,
}

/// The two side by side.
pub struct View {
    ids: [String; 2],
    files: bool,
    file: Option<String>,
    sides: [Side; 2],
}

/// Whether the button belongs here: in the main chat, or in a conversation that has not begun.
pub fn can_start(app: &JarvisApp, ctx: &egui::Context, key: &str) -> bool {
    !crate::conv::has_crop(ctx, key)
        && (key == "home" || jarvis_core::threads::is_thread(key) && app.snap.team(key).is_some_and(|t| t.messages.is_empty() && t.pair.is_none()))
}

pub fn ask(app: &mut JarvisApp, key: &str, draft: &str) {
    // A thread that is empty already has its project. The main chat takes the one used last.
    let project = match app.snap.team(key).filter(|_| key != "home") {
        Some(t) => t.project_path().map(str::to_owned),
        None => app.snap.projects.first().map(|p| p.path.clone()),
    };
    app.dialog = Some(Dialog::StartTwo(Box::new(Start {
        from: key.into(), written: draft.into(), text: draft.trim().into(), project,
        ideas: [tr("Så enkelt som möjligt").into(), tr("Något jag inte hade tänkt på själv").into()],
    })));
}

fn letter(ui: &mut egui::Ui, n: usize, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let color = color(n);
    ui.painter().rect_filled(rect, CornerRadius::same((size * 0.3) as u8), wash(color));
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, LETTERS[n], semibold(if size > 30.0 { 20.0 } else { 14.0 }), color);
}

fn color(n: usize) -> egui::Color32 {
    [pal().accent_ink, pal().blue][n]
}

pub fn start(app: &mut JarvisApp, ctx: &egui::Context, mut s: Box<Start>) -> Option<Dialog> {
    let mut go = false;
    let room = (ctx.content_rect().height() - 460.0).clamp(80.0, 260.0);
    let (cancel, close) = crate::dialogs::modal(ctx, "start-two", 620.0, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(ICON).size(24.0).color(pal().accent_ink));
            ui.label(heading(tr("Två förslag")));
        });
        ui.add(egui::Label::new(RichText::new(tr("Två Anton löser samma sak var för sig. Du ser dem sida vid sida och väljer.")).size(14.0).color(pal().ink2)).wrap());
        ui.add_space(S3);
        let label = ui.label(title(tr("Vad ska de göra?")));
        egui::ScrollArea::vertical().id_salt("two-text").max_height(room).auto_shrink([false, true]).show(ui, |ui| {
            let field = ui.add(egui::TextEdit::multiline(&mut s.text).desired_rows(4).desired_width(f32::INFINITY)).labelled_by(label.id);
            if s.text.is_empty() && ui.memory(|m| m.focused().is_none()) { field.request_focus(); }
            crate::text_menu::attach(field, &mut s.text);
        });
        ui.add_space(S3);
        ui.label(title(tr("Vad ska var och en sikta på?")));
        for n in 0..2 {
            ui.horizontal(|ui| {
                letter(ui, n, 28.0);
                let field = ui.add(egui::TextEdit::singleline(&mut s.ideas[n]).char_limit(200).desired_width(f32::INFINITY));
                field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, format!("{} {}", tr("Förslag"), LETTERS[n])));
                crate::text_menu::attach(field, &mut s.ideas[n]);
            });
            ui.add_space(S1);
        }
        ui.add_space(S2);
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon::FOLDER).size(16.0).color(pal().ink2));
            let selected = s.project.as_deref().map_or(tr("Utan projekt"), |path| app.snap.project_label(path));
            egui::ComboBox::from_id_salt("two-project").selected_text(selected).width(300.0).show_ui(ui, |ui| {
                ui.selectable_value(&mut s.project, None, tr("Utan projekt"));
                for p in &app.snap.projects { ui.selectable_value(&mut s.project, Some(p.path.clone()), app.snap.project_label(&p.path)); }
            });
        });
        ui.add_space(S3);
        ui.horizontal(|ui| {
            ui.label(small(tr("Tar ungefär dubbelt så mycket av kvoten.")));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                go = primary_when(ui, !s.text.trim().is_empty(), tr("Starta båda"), tr("Skriv vad de ska göra.")).clicked();
                ui.add(ghost(tr("Avbryt"))).clicked()
            }).inner
        }).inner
    });
    if go {
        if let Some(ids) = begin(app, ctx, &s) { return Some(Dialog::Two(Box::new(View::new(ids)))); }
    }
    (!cancel && !close).then_some(Dialog::StartTwo(s))
}

/// Starts two ordinary conversations with the job as the owner's own message in both.
fn begin(app: &mut JarvisApp, ctx: &egui::Context, s: &Start) -> Option<[String; 2]> {
    let text = s.text.trim().to_owned();
    let line: String = text.lines().next().unwrap_or("").chars().take(48).collect();
    let mut ids = Vec::new();
    for letter in LETTERS {
        let made = jarvis_core::threads::create(&mut app.store, &app.data_dir, &format!("{} · {letter}", line.trim()), s.project.as_deref());
        ids.push(app.act(made)?.id);
    }
    let ids: [String; 2] = ids.try_into().ok()?;
    // Before the first message, so that both know from the start what they are.
    let linked = pairs::link(&app.store, [&ids[0], &ids[1]], [&s.ideas[0], &s.ideas[1]]);
    app.act(linked)?;
    app.refresh();
    let files = app.attachments.get(&s.from).cloned().unwrap_or_default();
    for id in &ids {
        // Sent from the writing field, so that the text is still there if it cannot be delivered.
        app.ui_for(id).draft = text.clone();
        app.attachments.insert(id.clone(), files.clone());
        let sent = crate::conv::Sent { text: text.clone(), files: files.clone(), crop: None };
        if app.submit_composer(ctx, id, &text, sent, Some((id, NAME))) {
            app.ui_for(id).draft.clear();
            app.attachments.remove(id);
        }
    }
    // What was written meanwhile stays.
    let draft = if s.from == "home" { &mut app.idea } else { &mut app.ui_for(&s.from).draft };
    if *draft == s.written {
        draft.clear();
        app.attachments.remove(&s.from);
    }
    if s.from != "home" {
        // It was only opened to write in, and nothing was said there.
        let hidden = jarvis_core::threads::set_archived(&app.store, &s.from, true);
        app.act(hidden);
        app.dirty = true;
    }
    app.go(Route::Team(ids[0].clone()));
    Some(ids)
}

/// The line under the header of a thread that is one of two.
pub fn line(app: &mut JarvisApp, ui: &mut egui::Ui, id: &str) {
    let Some(pair) = app.snap.team(id).and_then(|t| t.pair.clone()).filter(|p| app.snap.team(&p.other).is_some()) else { return };
    let n = usize::from(pair.letter == LETTERS[1]);
    let mut open = false;
    egui::Frame::new().inner_margin(Margin { left: 28, right: 28, top: 0, bottom: 8 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            letter(ui, n, 24.0);
            ui.label(RichText::new(tr("Ett av två förslag")).font(medium(14.0)).color(pal().ink));
            if !pair.idea.is_empty() { ui.add(egui::Label::new(RichText::new(&pair.idea).size(14.0).color(pal().ink2)).truncate()); }
            open = ui.add(secondary(&format!("{ICON}  {}", tr("Jämför sida vid sida")))).clicked();
        });
    });
    if open {
        let ids = if n == 0 { [id.to_owned(), pair.other] } else { [pair.other, id.to_owned()] };
        app.dialog = Some(Dialog::Two(Box::new(View::new(ids))));
    }
}

impl View {
    pub fn new(ids: [String; 2]) -> Self {
        View { ids, files: false, file: None, sides: Default::default() }
    }
}

pub fn show(app: &mut JarvisApp, ctx: &egui::Context, mut view: Box<View>) -> Option<Dialog> {
    // One of them was archived or removed somewhere else.
    if view.ids.iter().any(|id| app.snap.team(id).is_none_or(|t| t.pair.is_none())) { return None; }
    let words = Words::new(&app.prefs.ui_language);
    for id in &view.ids {
        if app.snap.team(id).is_some_and(|t| t.members.first().is_some_and(|m| m.worktree)) { code::look(app, id); }
    }
    let changes: [Option<Arc<Changes>>; 2] = [0, 1].map(|n| code::latest(app, &view.ids[n]));
    let files = both(&changes);
    if view.file.as_ref().is_none_or(|f| !files.iter().any(|(path, _)| path == f)) {
        view.file = files.iter().find(|(path, _)| time_machine::is_picture(path)).or(files.first()).map(|(path, _)| path.clone());
    }
    if view.files { load(app, ctx, &mut view, &changes); }
    let screen = ctx.content_rect().size();
    let (width, height) = ((screen.x - 112.0).clamp(280.0, 1320.0), (screen.y - 190.0).max(160.0));
    let (mut chosen, mut opened, mut closed) = (None, None, false);
    let (_, outside) = crate::dialogs::modal(ctx, "two", width, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(ICON).size(24.0).color(pal().accent_ink));
            ui.label(heading(tr("Två förslag")));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                closed = ui.add(secondary(words.text("Close"))).clicked();
                ui.add_space(S2);
                if !files.is_empty() {
                    ui.selectable_value(&mut view.files, true, tr("Filerna"));
                    ui.selectable_value(&mut view.files, false, tr("Svaren"));
                }
            });
        });
        ui.add_space(S2);
        let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let mut left = area.left();
        if view.files && !files.is_empty() && width >= 900.0 {
            left += 224.0 + S3;
            file_list(ui, Rect::from_min_max(area.min, pos2(left - S3, area.bottom())), &files, &mut view.file);
        }
        let each = (area.right() - left - S3) / 2.0;
        for n in 0..2 {
            let rect = Rect::from_min_size(pos2(left + (each + S3) * n as f32, area.top()), vec2(each, height));
            match column(app, ui, words, &view, n, changes[n].as_deref(), rect) {
                Some(Press::Choose) => chosen = Some(n),
                Some(Press::Open) => opened = Some(n),
                None => {}
            }
        }
        ui.advance_cursor_after_rect(area);
    });
    if let Some(n) = opened {
        app.go(Route::Team(view.ids[n].clone()));
        return None;
    }
    if let Some(n) = chosen {
        let other = pairs::choose(&app.store, &view.ids[n]);
        if let Some(Some(other)) = app.act(other) {
            app.archive_thread(&other);
            app.go(Route::Team(view.ids[n].clone()));
            app.refresh();
            return None;
        }
    }
    (!closed && !outside).then_some(Dialog::Two(view))
}

enum Press {
    Choose,
    Open,
}

/// Every file that either has changed, and by which.
fn both(changes: &[Option<Arc<Changes>>; 2]) -> Vec<(String, [bool; 2])> {
    let mut all = std::collections::BTreeMap::<String, [bool; 2]>::new();
    for (n, c) in changes.iter().enumerate() {
        for f in c.iter().flat_map(|c| &c.files) { all.entry(f.path.clone()).or_default()[n] = true; }
    }
    all.into_iter().collect()
}

fn load(app: &JarvisApp, ctx: &egui::Context, view: &mut View, changes: &[Option<Arc<Changes>>; 2]) {
    let Some(path) = view.file.clone() else { return };
    for (n, side) in view.sides.iter_mut().enumerate() {
        if let Some(result) = side.reading.as_ref().and_then(|(_, rx)| code::receive(rx)) {
            let shown = result.map(|read| read.only_after().upload(ctx, &format!("two-{n}"))).map_err(|e| format!("{e:#}"));
            side.shown = side.reading.take().map(|(key, _)| (key, shown));
        }
        let Some((c, file)) = changes[n].as_ref().and_then(|c| Some((c.clone(), find(c, &path)?.clone()))) else { continue };
        let key = (c.tree.clone(), path.clone());
        if side.shown.as_ref().is_some_and(|s| s.0 == key) || side.reading.as_ref().is_some_and(|r| r.0 == key) { continue; }
        let base = c.looked().base;
        side.reading = Some((key, code::work(app, move || time_machine::read(&c, Some(&base), &c.tree, &file))));
    }
}

fn find<'a>(c: &'a Changes, path: &str) -> Option<&'a FileChange> {
    c.files.iter().find(|f| f.path == path)
}

fn file_list(ui: &mut egui::Ui, area: Rect, files: &[(String, [bool; 2])], chosen: &mut Option<String>) {
    ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
        ui.set_clip_rect(area.intersect(ui.clip_rect()));
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("two-files").auto_shrink([false, false]).show_rows(ui, 36.0, files.len(), |ui, range| {
            for (path, by) in &files[range] {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
                let who: Vec<&str> = (0..2).filter(|n| by[*n]).map(|n| LETTERS[n]).collect();
                theme::accessible(ui, &resp, egui::Role::Button, &format!("{path}, {}", who.join(" + ")), rect.shrink(1.0), R_SM);
                let on = chosen.as_ref() == Some(path);
                let p = ui.painter();
                if on || resp.hovered() {
                    p.rect_filled(rect.shrink2(vec2(0.0, 1.0)), CornerRadius::same(R_SM), if on { pal().sunken } else { mix(pal().raised, pal().sunken, 0.5) });
                }
                for n in 0..2 {
                    let at = pos2(rect.right() - 34.0 + 20.0 * n as f32, rect.center().y);
                    if by[n] { p.text(at, Align2::CENTER_CENTER, LETTERS[n], medium(12.0), color(n)); }
                }
                let name = path.rsplit('/').next().unwrap_or(path);
                p.text(pos2(rect.left() + 12.0, rect.center().y), Align2::LEFT_CENTER, crate::home::trim_to(p, name, rect.width() - 64.0, medium(14.0)), medium(14.0), pal().ink);
                if resp.on_hover_text(path).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() { *chosen = Some(path.clone()); }
            }
        });
    });
}

fn column(app: &JarvisApp, ui: &mut egui::Ui, words: Words, view: &View, n: usize, changes: Option<&Changes>, rect: Rect) -> Option<Press> {
    let t = app.snap.team(&view.ids[n])?;
    let rt = t.members.first().map(|m| t.rt(&m.id));
    let status = rt.as_ref().map_or(RunStatus::Offline, |rt| rt.status);
    let answer = t.messages.iter().rev().find(|m| m.from != USER);
    ui.painter().rect(rect, CornerRadius::same(R_MD), pal().page, Stroke::new(1.0, pal().rule), egui::StrokeKind::Inside);
    // A thin edge in the letter's own colour ties the column to the letters in the list.
    ui.painter().rect_filled(Rect::from_min_size(rect.min + vec2(R_MD as f32, 0.0), vec2(rect.width() - 2.0 * R_MD as f32, 3.0)), CornerRadius::same(2), color(n));
    let inner = rect.shrink(S3);
    let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 36.0), inner.max);
    let mut press = None;
    let top = ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_max(inner.min, pos2(inner.right(), foot.top() - S2))), |ui| {
        ui.horizontal(|ui| {
            letter(ui, n, 40.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let idea = t.pair.as_ref().map(|p| p.idea.as_str()).filter(|i| !i.is_empty());
                let name = idea.map_or_else(|| format!("{} {}", tr("Förslag"), LETTERS[n]), str::to_owned);
                ui.add(egui::Label::new(RichText::new(name).font(medium(16.0)).color(pal().ink)).truncate());
                ui.horizontal(|ui| {
                    let (color, text) = match status {
                        s if s.is_busy() => (status_color(s), rt.as_ref().map(|rt| tr_activity(&rt.activity)).filter(|a| !a.is_empty()).unwrap_or_else(|| tr("Arbetar").into())),
                        RunStatus::Error => (pal().red, tr("Stannade med ett fel").into()),
                        _ if answer.is_some() => (pal().green, tr("Klart").into()),
                        s => (status_color(s), tr("Väntar på att börja").into()),
                    };
                    pill(ui, color, &crate::home::trim_to(ui.painter(), &text, (ui.available_width() - 150.0).max(60.0), egui::FontId::proportional(12.0)));
                    if let Some(c) = changes.filter(|c| !c.files.is_empty()) {
                        let mut job = egui::text::LayoutJob::default();
                        job.append(&code::count(words, c.files.len()), 0.0, egui::TextFormat::simple(egui::FontId::proportional(12.0), pal().ink2));
                        code::plus_minus(&mut job, c.added, c.removed);
                        ui.label(job);
                    }
                });
            });
        });
        ui.add_space(S2);
        ui.cursor().top()
    }).inner;
    let body = Rect::from_min_max(pos2(inner.left(), top), pos2(inner.right(), foot.top() - S2));
    ui.scope_builder(egui::UiBuilder::new().max_rect(body).id_salt(("two-body", n)), |ui| {
        ui.set_clip_rect(body.intersect(ui.clip_rect()));
        if view.files { return file(ui, words, view, n, changes); }
        egui::ScrollArea::vertical().id_salt(("two-answer", n)).auto_shrink([false, false]).stick_to_bottom(status.is_busy()).show(ui, |ui| match answer {
            Some(m) => crate::answer::show(ui, &format!("two-{}", m.id), &m.text, true),
            None => { ui.label(RichText::new(tr("Svaret kommer hit.")).size(14.0).color(pal().ink3)); }
        });
    });
    ui.scope_builder(egui::UiBuilder::new().max_rect(foot).layout(Layout::left_to_right(Align::Center)), |ui| {
        let label = format!("{} {}", tr("Välj"), LETTERS[n]);
        // An unfinished one can be chosen too: the owner may have seen enough.
        if ui.add_enabled(answer.is_some() || changes.is_some_and(|c| !c.files.is_empty()), secondary(&label))
            .on_hover_text(tr("Fortsätt med det här. Det andra arkiveras och kan hämtas tillbaka.")).clicked() { press = Some(Press::Choose); }
        ui.add_space(S2);
        let open = ui.add(ghost(tr("Öppna tråden")));
        open.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{} {}", tr("Öppna tråden"), LETTERS[n])));
        if open.clicked() { press = Some(Press::Open); }
    });
    press
}

fn file(ui: &mut egui::Ui, words: Words, view: &View, n: usize, changes: Option<&Changes>) {
    let Some(path) = &view.file else { return };
    let say = |ui: &mut egui::Ui, text: &str| { ui.label(RichText::new(text).size(14.0).color(pal().ink2)); };
    ui.add(egui::Label::new(RichText::new(path).font(medium(12.0)).color(pal().ink2)).truncate());
    ui.add_space(S1);
    let Some(c) = changes.filter(|c| find(c, path).is_some()) else {
        return say(ui, tr("Det här förslaget har inte ändrat filen."));
    };
    ui.spacing_mut().item_spacing.y = 0.0;
    // The selection can change after load() in this frame.
    let shown = view.sides[n].shown.as_ref().filter(|((tree, file), _)| tree == &c.tree && file == path);
    match shown.map(|(_, result)| result) {
        None => { ui.add(egui::Spinner::new().size(20.0)); }
        Some(Err(why)) => say(ui, &tr_text(why)),
        Some(Ok(Shown::Picture(all))) => time_machine::pictures(ui, all),
        Some(Ok(Shown::Diff(diff))) if diff.lines.is_empty() => say(ui, words.text("No lines have changed.")),
        Some(Ok(Shown::Diff(diff))) => { ui.push_id(("two-diff", n), |ui| code::lines(ui, words, path, diff)); }
    }
}
