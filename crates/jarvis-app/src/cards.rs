//! What stands under a message from Anton: the threads it is about, each one click away,
//! and the answers to a question as buttons. Under the owner's own message: what Anton saved from it.
use crate::language::Words;
use crate::motion;
use crate::state::Snapshot;
use crate::theme::{self, *};
use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind};
use jarvis_core::asks::{Ask, State};
use jarvis_core::memory::private::Saved;
use jarvis_core::model::RunStatus;
use std::collections::{HashMap, HashSet};

const ROW: f32 = 40.;
const WIDTH: f32 = 480.;

#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub thread: String,
    pub title: String,
    pub line: String,
    pub color: Color32,
    /// What happens there now, as a picture.
    scene: Option<crate::scene::Look>,
}

/// By the message they stand under.
#[derive(Default)]
pub struct Cards {
    pub threads: HashMap<String, Vec<Card>>,
    pub asks: HashMap<String, Ask>,
    pub saved: HashMap<String, Vec<Saved>>,
    /// Answers on their way to Anton.
    pub sending: HashSet<String>,
}

pub fn of(snap: &Snapshot, chat: &str, words: Words) -> Cards {
    Cards {
        threads: if chat == jarvis_core::assistant::ID { threads(snap, words) } else { HashMap::new() },
        asks: snap.team(chat).map(|t| t.asks.clone()).unwrap_or_default(),
        saved: snap.team(chat).map(|t| t.saved.clone()).unwrap_or_default(),
        sending: HashSet::new(),
    }
}

fn threads(snap: &Snapshot, words: Words) -> HashMap<String, Vec<Card>> {
    let mut made: HashMap<&str, Option<Card>> = HashMap::new();
    snap.handed.iter().map(|(message, threads)| {
        let cards = threads.iter().filter_map(|id| made.entry(id.as_str()).or_insert_with(|| card(snap, words, id)).clone()).collect();
        (message.clone(), cards)
    }).collect()
}

fn card(snap: &Snapshot, words: Words, id: &str) -> Option<Card> {
    let card = |title: &str, line: String, status, scene| Card {
        thread: id.to_owned(), title: crate::home::title(words, title), line, color: status_color(status), scene,
    };
    let Some(t) = snap.team(id) else {
        let (_, name) = snap.archived_threads.iter().find(|(old, _)| old == id)?;
        return Some(card(name, words.text("In the archive").into(), RunStatus::Offline, None));
    };
    let (status, line) = t.headline(words);
    let (status, line) = if !t.perms.is_empty() {
        (RunStatus::NeedsApproval, words.text("{count} waiting for your OK").replace("{count}", &t.perms.len().to_string()))
    } else if t.open_asks().next().is_some() {
        (RunStatus::NeedsApproval, words.text("Waiting for your answer").into())
    } else if status.is_busy() {
        (status, t.now_line(words))
    } else if matches!(status, RunStatus::Error | RunStatus::Paused) {
        (status, line)
    } else if let Some(Some(at)) = snap.answered.get(id) {
        return Some(Card { color: pal().green, ..card(&t.chat_name, words.text("Done · {time}").replace("{time}", &theme::ago_in(words, *at)), status, None) });
    } else if let Some(why) = t.held() {
        (RunStatus::Offline, words.message(why))
    } else if snap.cut_off.contains(id) {
        (RunStatus::Error, words.text("Stopped").into())
    } else {
        (RunStatus::Offline, words.text("Waiting").into())
    };
    let scene = t.scene(jarvis_core::model::now_ms()).filter(|_| status.is_busy());
    Some(card(&t.chat_name, line, status, scene))
}

/// How much room the cards under a message take.
pub fn height(cards: &[Card]) -> f32 {
    if cards.is_empty() { 0. } else { S2 + cards.len() as f32 * ROW + S3 }
}

/// The threads of a reply as quiet lines: the name, and at the end how it goes there. The reply
/// often names them too, so they have no box of their own. A click asks the window to open one,
/// like a link does.
pub fn show(ui: &mut egui::Ui, message: &str, cards: &[Card]) {
    if cards.is_empty() { return; }
    let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), height(cards)), Sense::hover());
    let list = Rect::from_min_max(space.min + vec2(0., S2), pos2(space.left() + space.width().min(WIDTH), space.bottom() - S3));
    for (n, card) in cards.iter().enumerate() {
        let row = Rect::from_min_size(list.min + vec2(0., n as f32 * ROW), vec2(list.width(), ROW));
        let resp = ui.interact(row, egui::Id::unique(("thread-card", message, &card.thread)), Sense::click());
        theme::accessible(ui, &resp, egui::Role::Link, &format!("{}, {}", card.title, card.line), row, R_SM);
        let over = motion::hover(ui.ctx(), resp.id, resp.hovered());
        let p = ui.painter();
        if n > 0 { p.hline(row.x_range(), row.top(), Stroke::new(1., pal().rule)); }
        p.rect_filled(row, CornerRadius::same(R_SM), theme::alpha(theme::chosen(), over));
        let y = row.center().y;
        let (left, right) = (row.left() + S2, row.right() - S2 - 20.);
        let font = FontId::proportional(14.0);
        // The name comes first. The state gets what is left, but never less than a third.
        let title = crate::home::trim_to(p, &card.title, (right - left) * 0.6, medium(14.0));
        let title = p.text(pos2(left, y), Align2::LEFT_CENTER, title, medium(14.0), pal().ink);
        let line = crate::home::trim_to(p, &card.line, right - title.right() - S3 - if card.scene.is_some() { 42. } else { 16. }, font.clone());
        let ink = if card.color == pal().ochre { pal().ochre } else { pal().ink2 };
        let line = p.text(pos2(right, y), Align2::RIGHT_CENTER, line, font.clone(), ink);
        if let Some(scene) = card.scene {
            crate::scene::mini(p, pos2(line.left() - 24., y), 0.3, scene, &card.thread);
        } else if card.color != pal().gray {
            // Rest is quiet: the word is enough.
            p.circle_filled(pos2(line.left() - 12., y), 3.5, card.color);
        }
        p.text(pos2(row.right() - S3, y), Align2::CENTER_CENTER, egui_phosphor::regular::CARET_RIGHT, font, theme::mix(pal().ink3, pal().ink, over));
        if resp.clicked() { ui.ctx().open_url(egui::OpenUrl::same_tab(format!("#{}", card.thread))); }
        resp.on_hover_text(format!("{}\n{}", card.title, card.line)).on_hover_cursor(egui::CursorIcon::PointingHand);
    }
}

fn unwanted() -> egui::Id { egui::Id::unique("unwanted-note") }

/// The saved fact the owner pressed Undo on in this frame.
pub fn take_undo(ctx: &egui::Context) -> Option<String> {
    ctx.data_mut(|d| d.remove_temp(unwanted()))
}

/// What Anton saved from the owner's message, one quiet line each, with a way to take it back.
pub fn show_saved(ui: &mut egui::Ui, words: Words, notes: &[Saved]) {
    for note in notes {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            ui.style_mut().interaction.selectable_labels = false;
            let undo = ui.add(ghost(words.text("Undo")));
            theme::accessible(ui, &undo, egui::Role::Button, &format!("{}: {}", words.text("Undo"), note.text), undo.rect, R_SM);
            // The second click of a double click would take back the first, or undo the next note.
            if undo.clicked() && !undo.double_clicked() && !undo.triple_clicked() { ui.ctx().data_mut(|d| d.insert_temp(unwanted(), note.id.clone())); }
            let room = (ui.available_width() * 0.8).max(120.);
            let line = format!("{}: {}", words.text(if note.removed { "The memory is forgotten" } else { "Saved" }), note.text);
            let line = crate::home::trim_to(ui.painter(), &line, room, FontId::proportional(12.0));
            let mut full = note.text.clone();
            if let Some(old) = &note.replaced { full.push_str(&format!("\n\n{}: {old}", words.text("Replaces"))); }
            ui.label(egui::RichText::new(line).size(12.0).color(pal().ink2)).on_hover_text(full);
            ui.label(egui::RichText::new(egui_phosphor::regular::BOOKMARK_SIMPLE).size(12.0).color(pal().ink3));
        });
    }
}

fn picked() -> egui::Id { egui::Id::unique("picked-answer") }

/// Where the transcript leaves the questions whose answers were in view when it was last drawn.
pub fn in_view() -> egui::Id { egui::Id::unique("asks-in-view") }

/// The answer the owner pressed in this frame: the message with the question, and which one.
pub fn take_pick(ctx: &egui::Context) -> Option<(String, usize)> {
    ctx.data_mut(|d| d.remove_temp(picked()))
}

/// The answers to a question, the recommended one first, as the rows of one list. Only the
/// chosen one stays afterwards, as a quiet line.
pub fn show_ask(ui: &mut egui::Ui, words: Words, message: &str, ask: &Ask, sending: bool) {
    ui.add_space(S2);
    match ask.state {
        State::Open => options(ui, words, message, ask, sending),
        State::Chosen(n) => if let Some(option) = ask.options.get(n) { answered(ui, words, &option.label) },
        State::Closed => {}
    }
    if sending {
        ui.spinner();
    } else if ask.state == State::Closed {
        ui.label(egui::RichText::new(words.text("This question is closed.")).size(12.0).color(pal().ink3));
    }
}

fn answered(ui: &mut egui::Ui, words: Words, label: &str) {
    let width = ui.available_width().min(WIDTH);
    let text = ui.painter().layout(label.to_owned(), medium(14.0), pal().ink, width - S4);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, text.size().y + S2), Sense::hover());
    theme::accessible(ui, &resp, egui::Role::Label, &format!("{}: {label}", words.text("Your answer")), rect, R_SM);
    let p = ui.painter();
    let first = text.rows.first().map_or(text.size().y, |row| row.height());
    p.text(pos2(rect.left() + 8., rect.top() + S1 + first / 2.), Align2::CENTER_CENTER, egui_phosphor::regular::CHECK, FontId::proportional(16.0), pal().green);
    p.galley(rect.min + vec2(S4, S1), text, pal().ink);
    ui.add_space(S1);
}

fn options(ui: &mut egui::Ui, words: Words, message: &str, ask: &Ask, sending: bool) {
    const PAD: f32 = 12.;
    let width = ui.available_width().min(WIDTH);
    let room = width - 2. * S3;
    let rows: Vec<_> = ask.options.iter().enumerate().map(|(n, option)| {
        let p = ui.painter();
        let tag = (n == 0 && ask.recommended)
            .then(|| p.layout_no_wrap(words.text("Recommended").into(), FontId::proportional(12.0), pal().ink2));
        let label = p.layout(option.label.clone(), medium(14.0), pal().ink, room - tag.as_ref().map_or(0., |t| t.size().x + S3));
        let detail = (!option.detail.is_empty()).then(|| p.layout(option.detail.clone(), FontId::proportional(14.0), pal().ink2, room));
        let height = 2. * PAD + label.size().y + detail.as_ref().map_or(0., |d| 2. + d.size().y);
        (tag, label, detail, height)
    }).collect();
    let (frame, _) = ui.allocate_exact_size(vec2(width, rows.iter().map(|row| row.3).sum()), Sense::hover());
    ui.painter().rect_filled(frame, CornerRadius::same(R_MD), pal().raised);
    let (count, mut top) = (rows.len(), frame.top());
    for (n, (tag, label, detail, height)) in rows.into_iter().enumerate() {
        let rect = Rect::from_min_size(pos2(frame.left(), top), vec2(width, height));
        top += height;
        let id = egui::Id::unique(("answer", message, n));
        let resp = ui.interact(rect, id, if sending { Sense::hover() } else { Sense::click() });
        let mut said = ask.options[n].label.clone();
        if tag.is_some() { said.push_str(&format!(", {}", words.text("Recommended"))); }
        theme::accessible(ui, &resp, egui::Role::Button, &said, rect, R_MD);
        let over = if sending { 0. } else { motion::hover(ui.ctx(), id, resp.hovered()) };
        let end = |on: bool| if on { R_MD } else { 0 };
        let (first, last) = (end(n == 0), end(n + 1 == count));
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius { nw: first, ne: first, sw: last, se: last }, theme::alpha(pal().sunken, over));
        if n > 0 { p.hline(rect.x_range(), rect.top(), Stroke::new(1., pal().rule)); }
        let at = rect.min + vec2(S3, PAD);
        if let Some(tag) = tag { p.galley(pos2(rect.right() - S3 - tag.size().x, at.y + 1.), tag, pal().ink2); }
        let below = at + vec2(0., label.size().y + 2.);
        p.galley(at, label, pal().ink);
        if let Some(detail) = detail { p.galley(below, detail, pal().ink2); }
        if resp.clicked() { ui.ctx().data_mut(|d| d.insert_temp(picked(), (message.to_owned(), n))); }
        if !sending { resp.on_hover_cursor(egui::CursorIcon::PointingHand); }
    }
    ui.painter().rect_stroke(frame, CornerRadius::same(R_MD), Stroke::new(1., pal().rule), StrokeKind::Inside);
    ui.add_space(S1);
}

#[test]
fn a_card_says_why_its_thread_stands_still() {
    let id = "anton-direct-1";
    let me = jarvis_core::model::Member::new(id, "Anton", true);
    let why = "Sparar resten av kvoten åt det du skriver själv: 25/12 15:00";
    let snap = |activity: &str, cut_off: bool, launched: bool| Snapshot {
        threads: vec![crate::state::TeamView {
            team: Some(jarvis_core::model::Team { id: id.into(), name: id.into(), description: String::new(), project_path: String::new(),
                permission_mode: jarvis_core::model::PermissionMode::Auto, isolate_plugins: false, created_at: 0 }),
            chat_name: "Kassan".into(), launched, members: vec![me.clone()],
            runtime: [(me.id.clone(), jarvis_core::model::MemberRuntime {
                status: if launched { RunStatus::Idle } else { RunStatus::Offline }, activity: activity.into(), ..Default::default()
            })].into(),
            ..Default::default()
        }],
        cut_off: cut_off.then(|| id.to_owned()).into_iter().collect(),
        ..Default::default()
    };
    let line = |s: Snapshot| card(&s, Words::new("sv"), id).unwrap().line;
    assert_eq!(line(snap(why, false, true)), why);
    assert_eq!(line(snap("", true, false)), "Stoppad", "Anton was closed during the work");
    assert_eq!(line(snap("Redo", false, true)), "Väntar");
}

/// The first click removes the first note, and the second would then hit the next one.
#[test]
fn a_double_click_on_undo_counts_once() {
    use egui_kittest::{kittest::Queryable, Harness};
    type Seen = (Vec<Saved>, Vec<String>);
    let note = |id: &str| Saved { id: id.into(), text: format!("Note {id}"), replaced: None, removed: false };
    let mut h = Harness::builder().with_size(vec2(500., 120.)).with_step_dt(0.02).with_context_setup(theme::install).build_ui_state(
        |ui, (notes, undone): &mut Seen| {
            show_saved(ui, Words::new("en"), notes);
            if let Some(id) = take_undo(ui.ctx()) {
                notes.retain(|n| n.id != id);
                undone.push(id);
            }
        }, (vec![note("one"), note("two"), note("three")], Vec::new()));
    h.run_steps(2);
    let pos = h.get_by_label("Undo: Note one").rect().center();
    let click = |h: &mut Harness<'_, Seen>, times: usize| for pressed in [true, false].repeat(times) {
        h.input_mut().events.extend([egui::Event::PointerMoved(pos),
            egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE }]);
        h.step();
    };
    click(&mut h, 3);
    assert_eq!(h.state().1, ["one"], "one double click undid more than one note");
    h.run_steps(100);
    click(&mut h, 1);
    assert_eq!(h.state().1, ["one", "two"], "a new click does nothing");
}
