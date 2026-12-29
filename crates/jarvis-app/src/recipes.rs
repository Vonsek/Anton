//! Recipes as buttons: in the list to the left, and as cards where a new conversation begins.
use crate::app::{Dialog, JarvisApp, Route};
use crate::language::{tr, Words};
use crate::motion;
use crate::theme::{self, *};
use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, Id, Layout, Rect, RichText, Sense, Stroke};
use egui_phosphor::regular as icon;
use jarvis_core::recipes::{self, Recipe};
use std::collections::BTreeMap;

/// How many the list to the left shows before the rest.
const SHORT: usize = 4;
const CARD: egui::Vec2 = vec2(212.0, 100.0);

const PICTURES: [(&str, &str); 10] = [
    (icon::COOKING_POT, "Gryta"), (icon::SPARKLE, "Stjärna"), (icon::BROOM, "Kvast"), (icon::NEWSPAPER, "Tidning"), (icon::BUG, "Insekt"),
    (icon::ROCKET_LAUNCH, "Raket"), (icon::CHART_BAR, "Diagram"), (icon::PAINT_BRUSH, "Pensel"), (icon::MAGNIFYING_GLASS, "Förstoringsglas"), (icon::BOOK_OPEN, "Bok"),
];

fn picture(n: i64) -> (&'static str, Color32) {
    let at = n.rem_euclid(PICTURES.len() as i64) as usize;
    (PICTURES[at].0, [pal().accent_ink, pal().blue, pal().green, pal().ochre, pal().red][at % 5])
}

/// A recipe that is made or changed.
pub struct Edit {
    pub recipe: Recipe,
}

/// The questions before a run.
pub struct Ask {
    recipe: Recipe,
    names: Vec<String>,
    values: BTreeMap<String, String>,
}

impl Ask {
    pub fn written(&self) -> String { format!("{:?}", self.values) }
}

pub fn from_chat(app: &mut JarvisApp, chat: &str) {
    let made = recipes::from_chat(&app.store, chat);
    if let Some(mut recipe) = app.act(made) {
        recipe.icon = app.snap.recipes.len() as i64;
        app.dialog = Some(Dialog::Recipe(Box::new(Edit { recipe })));
    }
}

/// The button was pressed. Anything to fill in is asked for first.
pub fn press(app: &mut JarvisApp, ctx: &egui::Context, recipe: &Recipe) {
    let names = recipes::asks(&recipe.text);
    if names.is_empty() {
        run(app, ctx, recipe, BTreeMap::new());
        return;
    }
    let values = names.iter().map(|n| (n.clone(), recipe.values.get(n).cloned().unwrap_or_default())).collect();
    app.dialog = Some(Dialog::RunRecipe(Box::new(Ask { recipe: recipe.clone(), names, values })));
}

/// Starts a conversation with the recipe as the owner's own message.
fn run(app: &mut JarvisApp, ctx: &egui::Context, recipe: &Recipe, values: BTreeMap<String, String>) {
    let text = recipes::fill(&recipe.text, &values);
    let project = Some(recipe.project.as_str()).filter(|p| !p.is_empty());
    let made = jarvis_core::threads::create(&mut app.store, &app.data_dir, &recipe.name, project);
    let Some(team) = app.act(made) else { return };
    let noted = recipes::ran(&app.store, &recipe.id, &values);
    app.act(noted);
    app.refresh();
    app.go(Route::Team(team.id.clone()));
    // Sent from the writing field, so that the text is still there if it cannot be delivered.
    app.ui_for(&team.id).draft = text.clone();
    let sent = crate::conv::Sent { text: text.clone(), files: vec![], crop: None };
    if app.submit_composer(ctx, &team.id, &text, sent, Some((&team.id, jarvis_core::assistant::NAME))) {
        app.ui_for(&team.id).draft.clear();
    }
}

fn used(words: Words, r: &Recipe) -> String {
    match r.last_run {
        Some(at) => tr("Senast {when}").replace("{when}", &ago_in(words, at)),
        None => tr("Inte kört än").to_owned(),
    }
}

fn menu(app: &mut JarvisApp, resp: &egui::Response, r: &Recipe) {
    resp.context_menu(|ui| {
        if ui.button(tr("Ändra")).clicked() {
            app.dialog = Some(Dialog::Recipe(Box::new(Edit { recipe: r.clone() })));
            ui.close();
        }
    });
}

/// The rows below the threads.
pub fn list(app: &mut JarvisApp, ui: &mut egui::Ui) {
    if app.snap.recipes.is_empty() { return; }
    let all = app.snap.recipes.clone();
    ui.add_space(S2);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(14.0);
        ui.label(RichText::new(format!("{}  {}", icon::COOKING_POT, tr("Recept"))).font(medium(12.0)).color(pal().cover_dim));
    });
    let open = Id::unique("all-recipes");
    let on = ui.data(|d| d.get_temp::<bool>(open).unwrap_or(false));
    for r in all.iter().take(if on { all.len() } else { SHORT }) {
        let (glyph, color) = picture(r.icon);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
        let label = format!("{}: {}", tr("Kör receptet"), r.name);
        theme::accessible(ui, &resp, egui::Role::Button, &label, rect, R_MD);
        if ui.is_rect_visible(rect) {
            let h = motion::hover(ui.ctx(), resp.id, resp.hovered());
            let p = ui.painter();
            p.rect_filled(rect, CornerRadius::same(R_MD), theme::alpha(pal().cover_hover, h));
            p.text(pos2(rect.left() + 14.0, rect.center().y), Align2::LEFT_CENTER, glyph, egui::FontId::proportional(16.0), color);
            let font = egui::FontId::proportional(14.0);
            let shown = crate::home::trim_to(p, &r.name, rect.width() - 76.0, font.clone());
            p.text(pos2(rect.left() + 38.0, rect.center().y), Align2::LEFT_CENTER, shown, font, theme::mix(pal().cover_dim, pal().cover_ink, h));
            p.text(pos2(rect.right() - 12.0, rect.center().y), Align2::RIGHT_CENTER, icon::PLAY, egui::FontId::proportional(14.0), theme::alpha(pal().accent_ink, h));
        }
        menu(app, &resp, r);
        if resp.on_hover_text(label).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            press(app, ui.ctx(), r);
        }
    }
    if all.len() > SHORT {
        let text = if on { tr("Visa färre").to_owned() } else { tr("Visa alla {count}").replace("{count}", &all.len().to_string()) };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(14.0);
            if ui.add(ghost(&text)).clicked() { ui.data_mut(|d| d.insert_temp(open, !on)); }
        });
    }
}

/// How high the cards are where a conversation begins, or nothing when there is no room.
pub fn cards(app: &mut JarvisApp, ui: &mut egui::Ui, room: f32) {
    if app.snap.recipes.is_empty() || room < CARD.y + 32.0 { return; }
    let gap = 12.0;
    let columns = (((ui.available_width() + gap) / (CARD.x + gap)) as usize).clamp(1, 3);
    let rows = if room > CARD.y * 2.0 + gap + 32.0 { 2 } else { 1 };
    let shown: Vec<Recipe> = app.snap.recipes.iter().take(columns * rows).cloned().collect();
    ui.add_space(S4);
    for (n, line) in shown.chunks(columns).enumerate() {
        let wide = line.len() as f32 * (CARD.x + gap) - gap;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.add_space(((ui.available_width() - wide) / 2.0).max(0.0));
            for (i, r) in line.iter().enumerate() {
                motion::enter(ui, Id::unique(("recipe-card", &r.id)), n * columns + i, 8.0, |ui| card(app, ui, r));
            }
        });
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
}

fn card(app: &mut JarvisApp, ui: &mut egui::Ui, r: &Recipe) {
    let words = Words::new(&app.prefs.ui_language);
    let (rect, resp) = ui.allocate_exact_size(CARD, Sense::click());
    let label = format!("{}: {}", tr("Kör receptet"), r.name);
    theme::accessible(ui, &resp, egui::Role::Button, &label, rect, R_LG);
    let (glyph, color) = picture(r.icon);
    let h = motion::hover(ui.ctx(), resp.id, resp.hovered());
    let rect = rect.translate(vec2(0.0, if motion::reduced() { 0.0 } else { -2.0 * h }));
    let p = ui.painter();
    p.rect(rect, CornerRadius::same(R_LG), theme::mix(pal().raised, theme::wash(color), 0.35 + 0.65 * h), Stroke::new(1.0, theme::mix(pal().rule, color, h)), egui::StrokeKind::Inside);
    let tile = Rect::from_min_size(rect.min + vec2(14.0, 14.0), vec2(34.0, 34.0));
    p.rect_filled(tile, CornerRadius::same(R_SM), theme::wash(color));
    p.text(tile.center(), Align2::CENTER_CENTER, glyph, egui::FontId::proportional(20.0), color);
    p.text(pos2(rect.right() - 16.0, tile.center().y), Align2::RIGHT_CENTER, icon::PLAY, egui::FontId::proportional(16.0), theme::mix(pal().ink3, color, h));
    let name = crate::home::trim_to(p, &r.name, CARD.x - 28.0, semibold(14.0));
    p.text(pos2(rect.left() + 14.0, rect.bottom() - 36.0), Align2::LEFT_CENTER, name, semibold(14.0), pal().ink);
    let under = crate::home::trim_to(p, &used(words, r), CARD.x - 28.0, egui::FontId::proportional(12.0));
    p.text(pos2(rect.left() + 14.0, rect.bottom() - 18.0), Align2::LEFT_CENTER, under, egui::FontId::proportional(12.0), pal().ink2);
    menu(app, &resp, r);
    if resp.on_hover_text(jarvis_core::supervisor::one_line(&r.text, 300)).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        press(app, ui.ctx(), r);
    }
}

pub fn edit(app: &mut JarvisApp, ctx: &egui::Context, mut e: Box<Edit>) -> Option<Dialog> {
    let new = e.recipe.id.is_empty();
    let (mut save, mut remove) = (false, false);
    let room = (ctx.content_rect().height() - 420.0).clamp(80.0, 300.0);
    let (cancel, close) = crate::dialogs::modal(ctx, "recipe", 620.0, |ui| {
        ui.label(heading(tr(if new { "Spara som recept" } else { "Ändra receptet" })));
        ui.label(RichText::new(tr("Ett recept är en knapp som gör samma jobb igen i en ny tråd. Anton frågar om lov precis som när du skriver själv.")).size(14.0).color(pal().ink2));
        ui.add_space(S3);
        let r = &mut e.recipe;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (n, (glyph, name)) in PICTURES.iter().enumerate() {
                let on = r.icon.rem_euclid(PICTURES.len() as i64) == n as i64;
                let color = picture(n as i64).1;
                let (rect, resp) = ui.allocate_exact_size(vec2(38.0, 38.0), Sense::click());
                theme::accessible(ui, &resp, egui::Role::RadioButton, tr(name), rect, R_SM);
                let h = motion::hover(ui.ctx(), resp.id, resp.hovered());
                ui.painter().rect_filled(rect, CornerRadius::same(R_SM), if on { theme::wash(color) } else { theme::alpha(pal().sunken, h) });
                if on { ui.painter().rect_stroke(rect, CornerRadius::same(R_SM), Stroke::new(1.5, color), egui::StrokeKind::Inside); }
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, *glyph, egui::FontId::proportional(20.0), if on { color } else { pal().ink2 });
                if resp.on_hover_text(tr(name)).clicked() { r.icon = n as i64; }
            }
        });
        ui.add_space(S3);
        ui.label(title(tr("Namn")));
        let name = ui.add(egui::TextEdit::singleline(&mut r.name).char_limit(60).desired_width(f32::INFINITY));
        crate::text_menu::attach(name, &mut r.name);
        ui.add_space(S2);
        ui.label(title(tr("Vad Anton ska göra")));
        egui::ScrollArea::vertical().id_salt("recipe-text").max_height(room).auto_shrink([false, true]).show(ui, |ui| {
            let text = ui.add(egui::TextEdit::multiline(&mut r.text).char_limit(8000).desired_rows(5).desired_width(f32::INFINITY));
            crate::text_menu::attach(text, &mut r.text);
        });
        let asks = recipes::asks(&r.text);
        ui.label(small(&if asks.is_empty() {
            tr("Skriv till exempel {version} där något ska vara nytt varje gång. Då frågar knappen om det först.").to_owned()
        } else {
            format!("{} {}", tr("Knappen frågar först om:"), asks.join(", "))
        }));
        if !r.project.is_empty() {
            ui.add_space(S1);
            ui.horizontal(|ui| {
                ui.label(small(format!("{}  {}", icon::FOLDER, r.project)));
                if ui.add(ghost(tr("Utan projekt"))).clicked() { r.project.clear(); }
            });
        }
        ui.add_space(S3);
        ui.horizontal(|ui| {
            if !new { remove = ui.add(danger(tr("Ta bort"))).clicked(); }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let ready = !r.name.trim().is_empty() && !r.text.trim().is_empty();
                save = primary_when(ui, ready, tr("Spara"), tr("Skriv ett namn och vad Anton ska göra.")).clicked();
                ui.add(ghost(tr("Avbryt"))).clicked()
            }).inner
        }).inner
    });
    if save {
        let saved = recipes::save(&app.store, &e.recipe);
        if app.act(saved).is_some() {
            if new { app.toast(tr("Receptet finns nu till vänster.")); }
            return None;
        }
    }
    if remove {
        let removed = recipes::remove(&app.store, &e.recipe.id);
        if app.act(removed).is_some() { return None; }
    }
    (!cancel && !close).then_some(Dialog::Recipe(e))
}

pub fn ask(app: &mut JarvisApp, ctx: &egui::Context, mut a: Box<Ask>) -> Option<Dialog> {
    let mut go = false;
    let (cancel, close) = crate::dialogs::modal(ctx, "run-recipe", 460.0, |ui| {
        let (glyph, color) = picture(a.recipe.icon);
        ui.horizontal(|ui| {
            ui.label(RichText::new(glyph).size(24.0).color(color));
            ui.label(heading(&a.recipe.name));
        });
        ui.add_space(S3);
        let enter = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        for (n, name) in a.names.iter().enumerate() {
            let label = ui.label(title(name));
            let value = a.values.entry(name.clone()).or_default();
            let field = ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY)).labelled_by(label.id);
            if n == 0 && ui.memory(|m| m.focused().is_none()) { field.request_focus(); }
            crate::text_menu::attach(field, value);
            ui.add_space(S2);
        }
        ui.add_space(S2);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let ready = a.values.values().all(|v| !v.trim().is_empty());
            go = primary_when(ui, ready, tr("Kör"), tr("Fyll i allt först.")).clicked() || (enter && ready);
            ui.add(ghost(tr("Avbryt"))).clicked()
        }).inner
    });
    if go {
        run(app, ctx, &a.recipe, a.values);
        return None;
    }
    (!cancel && !close).then_some(Dialog::RunRecipe(a))
}
