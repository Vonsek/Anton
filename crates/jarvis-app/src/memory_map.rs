//! An owner's view of one conversation. Nothing in this dialog writes memory or triggers a turn.
mod browse;
mod canvas;
mod dock;
pub(crate) use dock::dock;
mod layout;
mod legend;
mod reader;
pub(crate) mod source;

use crate::app::{Dialog, JarvisApp, Route, TeamTab};
use crate::language::Words;
use crate::theme::{self, medium, pal, semibold, S1, S2, S3};
use browse::{Browse, Shown};
use egui::{vec2, Align, Align2, Color32, Layout, Rect, RichText, Sense, Ui};
use egui_phosphor::regular as icon;
use jarvis_core::{assistant, brain::map::{Chat, Graph, Kind, Node, Relation}};

pub struct View {
    chat: Chat,
    lead: String,
    explain: bool,
    reader: reader::Reader,
    browse: Browse,
    canvas: canvas::Canvas,
}

impl View {
    fn new(chat: Chat) -> Box<Self> {
        Box::new(Self { chat, lead: String::new(), explain: false, reader: Default::default(), browse: Default::default(), canvas: Default::default() })
    }

    fn open_message(&self, app: &mut JarvisApp, id: &str) {
        // The text field can change before the reader publishes its next result.
        if let Some(query) = self.reader.shown_query() {
            source::open(app, &self.chat, id, query);
        }
    }

    fn poll(&mut self, app: &JarvisApp, ctx: &egui::Context) -> Result<Option<std::sync::Arc<reader::Scene>>, ()> {
        let lead = app.snap.team(&self.chat.team).and_then(|team| team.lead()).map_or("lead", |m| m.name.as_str());
        if self.lead != lead { lead.clone_into(&mut self.lead); }
        let scene = self.reader.poll(app, ctx, &self.chat, &self.browse.query)?;
        if let Some(snapshot) = &scene {
            // Even an empty snapshot is an observation. The first message
            // after opening an empty chat should visibly arrive.
            if self.canvas.receive(snapshot, ctx.input(|i| i.time)) {
                self.browse.observe(&snapshot.graph);
            }
        }
        Ok(scene)
    }
}

/// A named, keyboard-accessible button in both kinds of chat header.
pub(crate) fn button(app: &mut JarvisApp, ui: &mut Ui, team: &str, conversation: Option<&str>) {
    let words = Words::new(&app.prefs.ui_language);
    if crate::conv::icon_button(ui, icon::GRAPH, words.text("Memory map")).clicked() {
        let chat = Chat { team: team.into(), conversation: conversation.map(str::to_owned) };
        let view = app.memory_panel.take().filter(|v| v.chat == chat).unwrap_or_else(|| View::new(chat));
        app.dialog = Some(Dialog::MemoryMap(view));
    }
}

fn current(app: &JarvisApp, chat: &Chat) -> bool {
    let route = match &app.route {
        Route::Home => assistant::ID,
        Route::Team(id) => id.as_str(),
        _ => return false,
    };
    if route != chat.team || !app.snap.team(route).is_some_and(|t| t.problem.is_none()) { return false; }
    match &chat.conversation {
        None => assistant::is_direct(route),
        Some(tab) => app.layout.tab == TeamTab::Conversation &&
            app.team_ui.get(route).is_some_and(|t| t.conversation == *tab),
    }
}

pub(crate) fn show(app: &mut JarvisApp, ctx: &egui::Context, mut view: Box<View>) -> Option<Dialog> {
    if !current(app, &view.chat) { return None; }
    let words = Words::new(&app.prefs.ui_language);
    let name = &app.snap.team(&view.chat.team)?.chat_name;
    let title = match view.chat.conversation.as_deref() {
        None if view.chat.team == assistant::ID => words.text("Main chat").to_owned(),
        None => crate::home::title(words, name),
        Some(jarvis_core::model::EVERYONE) => format!("{name} · {}", words.text("Group chat (read only)")),
        Some(tab) => format!("{name} · @{tab}"),
    };
    let scene = view.poll(app, ctx);
    let screen = ctx.content_rect().size();
    let width = (screen.x - 112.0).clamp(280.0, 1440.0);
    let height = (screen.y - 252.0).clamp(164.0, 900.0);
    let (mut close, mut pin, mut message) = (false, false, None);
    let (_, outside) = crate::dialogs::modal(ctx, "memory-map", width, |ui| {
        ui.spacing_mut().item_spacing.y = S2;
        ui.horizontal(|ui| {
            ui.label(RichText::new(words.text("Memory map")).font(semibold(20.0)).color(pal().ink));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = crate::conv::icon_button(ui, icon::X, words.text("Close")).clicked();
                if dock::can_pin(ui) {
                    pin = crate::conv::icon_button(ui, icon::SIDEBAR_SIMPLE, words.text("Show beside chat")).clicked();
                }
                if let Ok(Some(_)) = &scene {
                    let live = view.browse.live();
                    let color = if live { pal().green } else { pal().ink3 };
                    ui.label(RichText::new(words.text(if live { "Live" } else { "History" })).color(color).font(medium(14.0)));
                    let (r, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 3.5, color);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&title).color(pal().ink3)).truncate()).on_hover_text(&title);
                });
            });
        });
        match &scene {
            Ok(Some(scene)) if !scene.graph.nodes.is_empty() => {
                controls(ui, words, &mut view);
                let key = if view.explain {
                    legend::show(ui, words, &scene.graph, &mut view.browse)
                } else { 0.0 };
                let shown = view.browse.shown(&scene.graph);
                let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), (height - key).max(190.0)), Sense::hover());
                let sidebar = (area.width() * 0.30).clamp(254.0, 366.0).min(area.width() * 0.50);
                let canvas = Rect::from_min_max(area.min, area.max - vec2(sidebar + S3, 0.0));
                let side = Rect::from_min_max(area.right_top() - vec2(sidebar, 0.0), area.max);
                if let Some(i) = view.canvas.show(ui, canvas, scene, &shown, words) {
                    view.browse.select(&scene.graph, i);
                }
                // The whole area is already reserved. A short inspector (no matches)
                // must not move the timeline back into it and recenter the dialog.
                let mut inspector = ui.new_child(egui::UiBuilder::new().max_rect(side));
                inspector.set_clip_rect(side.intersect(ui.clip_rect()));
                message = inspect(&mut inspector, words, &mut view, &scene.graph, &shown);
                timeline(ui, words, &mut view, &scene.graph, &shown);
            }
            state => {
                let text = match state {
                    Ok(None) => words.text("Loading…"),
                    Err(()) => words.text("The map is unavailable. Anton will try again."),
                    Ok(Some(_)) => words.text("Recent messages and saved memories from this chat will appear here."),
                };
                ui.allocate_ui_with_layout(vec2(ui.available_width(), height + 84.0), Layout::centered_and_justified(egui::Direction::TopDown), |ui| {
                    ui.label(RichText::new(text).color(pal().ink2));
                });
            }
        }
    });
    if outside || close { return None; }
    if pin {
        app.memory_panel = Some(view);
        return None;
    }
    if let Some(id) = message {
        view.open_message(app, &id);
        return None;
    }
    Some(Dialog::MemoryMap(view))
}

fn controls(ui: &mut Ui, words: Words, view: &mut View) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = S1;
        let label = words.text("Search the map");
        let width = (ui.available_width() * 0.36).min(348.0);
        let field = ui.add(egui::TextEdit::singleline(&mut view.browse.query)
            .hint_text(label).desired_width(width).char_limit(180).margin(egui::Margin::symmetric(10, 7)));
        ui.ctx().accesskit_node_builder(field.id, |node| node.set_label(label));
        crate::text_menu::attach(field, &mut view.browse.query);
        if !view.browse.query.is_empty() && crate::conv::icon_button(ui, icon::X, words.text("Clear search")).clicked() {
            view.browse.query.clear();
        }
        ui.add_space(S2);
        ui.checkbox(&mut view.browse.memories_only, words.text("Only memories"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if crate::conv::icon_button(ui, icon::CORNERS_OUT, words.text("Reset zoom")).clicked() {
                view.canvas.reset();
            }
            if crate::conv::icon_button(ui, icon::CROSSHAIR, words.text("Center selection")).clicked() {
                view.canvas.center_selection();
            }
            for (glyph, name, factor) in [(icon::PLUS, "Zoom in", 1.25), (icon::MINUS, "Zoom out", 0.8)] {
                if crate::conv::icon_button(ui, glyph, words.text(name)).clicked() { view.canvas.zoom(factor); }
            }
            if crate::conv::icon_button(ui, icon::INFO, words.text("Connections")).clicked() {
                view.explain = !view.explain;
            }
        });
    });
}

fn new_memories(ui: &mut Ui, words: Words, view: &mut View, graph: &Graph, shown: &Shown) {
    if shown.new_memories == 0 { return; }
    let label = format!("{} · {}", words.text("New on the map"), shown.new_memories);
    if ui.add(theme::quiet(&label).truncate()).on_hover_text(&label).clicked() {
        view.browse.select_new(graph, shown);
        view.canvas.center_selection();
    }
}

fn timeline(ui: &mut Ui, words: Words, view: &mut View, graph: &Graph, shown: &Shown) {
    let n = graph.nodes.len();
    let mut count = n - view.browse.start(graph);
    ui.horizontal(|ui| {
        let label = words.text("Explore earlier entries");
        ui.label(RichText::new(icon::CLOCK_COUNTER_CLOCKWISE).size(20.0).color(pal().ink2)).on_hover_text(label);
        ui.spacing_mut().slider_width = (ui.available_width() * 0.34).min(400.0);
        let slider = ui.add_enabled(n > 1, egui::Slider::new(&mut count, 1..=n).show_value(false).clamping(egui::SliderClamping::Edits));
        ui.ctx().accesskit_node_builder(slider.id, |node| node.set_label(label));
        if slider.changed() { view.browse.seek(graph, count); }
        if !view.browse.live() {
            if let Some(node) = graph.nodes.get(n - count) {
                ui.label(RichText::new(theme::ago(node.at)).color(pal().ink2));
            }
            if ui.add(theme::quiet(words.text("Show latest"))).clicked() { view.browse.seek(graph, n); }
        }
        new_memories(ui, words, view, graph, shown);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = if view.browse.query.trim().is_empty() { "Recent messages" } else { "Messages" };
            let counts = format!("{} {}   ·   {} {}", words.text("Memories"), shown.memories, words.text(label), shown.messages);
            ui.add(egui::Label::new(RichText::new(&counts).size(14.0).color(pal().ink2)).truncate()).on_hover_text(counts);
        });
    });
}

fn category(kind: Kind) -> &'static str {
    match kind {
        Kind::Message => "Message", Kind::Private => "Private note", Kind::Shared => "Shared memory",
        Kind::Rule => "Rule", Kind::Correction => "Correction", Kind::Worked => "Worked", Kind::Failed => "Did not work",
    }
}

fn title(words: Words, view: &View, node: &Node) -> String {
    let kind = words.text(category(node.kind));
    if let Some(from) = &node.from {
        let speaker = crate::conv::speaker_name(from, &view.lead, words.text("You"));
        format!("{kind} · {speaker}")
    } else {
        kind.to_owned()
    }
}

fn tint(kind: Kind) -> Color32 {
    let p = pal();
    match kind {
        Kind::Message => p.ink3,
        Kind::Private | Kind::Shared => p.accent_ink,
        Kind::Rule | Kind::Correction => p.blue,
        Kind::Worked => p.green,
        Kind::Failed => p.red,
    }
}

fn short(text: &str, limit: usize) -> String {
    let mut letters = text.trim().chars();
    let mut label: String = letters.by_ref().take(limit).map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
    if letters.next().is_some() { label.push('…'); }
    label
}

fn inspect(ui: &mut Ui, words: Words, view: &mut View, graph: &Graph, shown: &Shown) -> Option<String> {
    let Some(i) = shown.selected else {
        ui.label(RichText::new(words.text("No matches")).color(pal().ink2));
        if ui.add(theme::quiet(words.text("Show all"))).clicked() {
            view.browse.query.clear();
            view.browse.memories_only = false;
            view.browse.seek(graph, graph.nodes.len());
        }
        return None;
    };
    let node = &graph.nodes[i];
    let mut open = None;
    let panel = (ui.available_height() * 0.45).clamp(128.0, 310.0);
    ui.spacing_mut().item_spacing.y = S1;
    ui.horizontal(|ui| {
        let label = title(words, view, node);
        ui.add(egui::Label::new(RichText::new(&label).color(tint(node.kind)).font(semibold(14.0))).truncate()).on_hover_text(label);
        if node.pinned {
            ui.label(RichText::new(icon::PUSH_PIN).color(pal().ink2)).on_hover_text(words.text("Pinned"));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(theme::ago(node.at)).size(12.0).color(pal().ink3)).truncate());
        });
    });
    egui::ScrollArea::vertical().id_salt(("map-detail", &node.id)).max_height(panel - 64.0).auto_shrink([false,true]).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(&node.text).size(16.0).color(pal().ink)).wrap());
    });
    if let Some(id) = &node.source {
        if ui.add(theme::quiet(words.text("Open message"))).clicked() {
            open = Some(id.clone());
        }
    }
    ui.add_space(S1);
    ui.separator();
    ui.add_space(S1);
    let mut related = Vec::new();
    for edge in &graph.edges {
        let j = if edge.a == i { edge.b } else if edge.b == i { edge.a } else { continue };
        if !shown.connects(edge) { continue; }
        let label = match &edge.relation {
            Relation::Source => words.text(if edge.a == i { "Source" } else { "Saved" }).to_owned(),
            Relation::Used => words.text("Selected for this request").to_owned(),
            Relation::Feedback => words.text(if edge.a == i { "Applies to this reply" } else { "Feedback" }).to_owned(),
            Relation::Related(why) => format!("{} · {why}", words.text("Shared words")),
        };
        related.push((j, label));
    }
    let remaining = ui.available_height().max(48.0);
    egui::ScrollArea::vertical().max_height(remaining).auto_shrink([false, false])
        .id_salt(("map-list", &view.chat.team, &view.chat.conversation, &view.browse.query, view.browse.memories_only))
        .show(ui, |ui| {
            if !related.is_empty() {
                ui.label(RichText::new(words.text("Related")).font(semibold(14.0)).color(pal().ink2));
                for (j, label) in &related {
                    ui.add(egui::Label::new(RichText::new(label).size(12.0).color(pal().ink3)).truncate()).on_hover_text(label);
                    list_item(ui, words, view, graph, *j, false);
                }
                ui.add_space(S2);
            }
            ui.label(RichText::new(words.text("History")).font(semibold(14.0)).color(pal().ink2));
            for &j in &shown.list {
                if related.iter().any(|(index, _)| *index == j) { continue; }
                list_item(ui, words, view, graph, j, j == i);
            }
        });
    open
}

fn list_item(ui: &mut Ui, words: Words, view: &mut View, graph: &Graph, index: usize, active: bool) {
    let Node { kind, id, text, at, .. } = &graph.nodes[index];
    let label = short(text, 58);
    let description = format!("{} · {} · {}", title(words, view, &graph.nodes[index]), label, theme::ago(*at));
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 31.0), Sense::hover());
    let row = ui.interact(r, ui.scope_id().with(("map-row", id)), Sense::click());
    if row.gained_focus() { row.scroll_to_me(None); }
    if row.clicked() {
        view.browse.select(graph, index);
        view.canvas.center_selection();
    }
    if ui.is_rect_visible(r) && (active || row.hovered()) {
        ui.painter().rect_filled(r, theme::R_SM, if active { theme::chosen() } else { pal().cover_hover });
    }
    theme::accessible(ui, &row, egui::Role::Button, &description, r, theme::R_SM);
    if !ui.is_rect_visible(r) { return; }
    let x = r.left() + 10.0;
    ui.painter().circle_filled(egui::pos2(x, r.center().y), if *kind == Kind::Message { 2.5 } else { 4.0 }, tint(*kind));
    let line = Rect::from_min_max(r.min + vec2(22.0, 0.0), r.max - vec2(6.0, 0.0));
    let font = if active { medium(14.0) } else { egui::FontId::proportional(14.0) };
    let label = crate::home::trim_to(ui.painter(), &label, line.width(), font.clone());
    ui.painter_at(line).text(line.left_center(), Align2::LEFT_CENTER, label, font, pal().ink);
    row.on_hover_text(short(text, 260)).on_hover_cursor(egui::CursorIcon::PointingHand);
}
