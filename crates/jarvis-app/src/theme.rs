//! Glöd. Midnight surfaces, peach actions and matching daylight contrast.

use egui::{Color32, CornerRadius, FontFamily, FontId, Margin, RichText, Stroke, Visuals};
use jarvis_core::model::{RunStatus, TaskStatus};
use serde::{Deserialize, Serialize};
use std::cell::Cell;

/// Every colour the UI uses, for one mode.
#[derive(Clone, Copy, Debug)]
pub struct Pal {
    /// The page: the work area behind everything.
    pub page: Color32,
    /// Cards, the composer and dialogs: one step up from the page.
    pub raised: Color32,
    /// Wells, hover fills and quiet buttons: one step down.
    pub sunken: Color32,
    /// 1 px hairlines between rows and sections.
    pub rule: Color32,
    /// Edges of controls (fields, quiet buttons, checkboxes): 3:1 against the page.
    pub border: Color32,
    /// Text: main, secondary, metadata. All three pass 4.5:1 on page, raised and sunken.
    pub ink: Color32,
    pub ink2: Color32,
    pub ink3: Color32,
    /// The cover: the sidebar with the conversations.
    pub cover: Color32,
    pub cover_ink: Color32,
    pub cover_dim: Color32,
    pub cover_hover: Color32,
    /// The one action colour: primary buttons (fill) and focus rings, links (accent_ink).
    pub accent: Color32,
    pub on_accent: Color32,
    pub accent_ink: Color32,
    /// Meaning colours, also readable as text on the page.
    pub red: Color32,
    pub blue: Color32,
    pub green: Color32,
    pub ochre: Color32,
    /// Offline and unknown: dots and rings only.
    pub gray: Color32,
}

pub const LIGHT: Pal = Pal {
    page: Color32::from_rgb(248, 248, 251),
    raised: Color32::from_rgb(255, 255, 255),
    sunken: Color32::from_rgb(236, 236, 242),
    rule: Color32::from_rgb(224, 224, 233),
    border: Color32::from_rgb(129, 129, 140),
    ink: Color32::from_rgb(25, 25, 33),
    ink2: Color32::from_rgb(66, 66, 80),
    ink3: Color32::from_rgb(93, 93, 106),
    cover: Color32::from_rgb(241, 241, 246),
    cover_ink: Color32::from_rgb(25, 25, 33),
    cover_dim: Color32::from_rgb(87, 87, 101),
    cover_hover: Color32::from_rgb(228, 228, 238),
    accent: Color32::from_rgb(172, 68, 32),
    on_accent: Color32::from_rgb(255, 255, 255),
    accent_ink: Color32::from_rgb(154, 57, 20),
    red: Color32::from_rgb(162, 42, 48),
    blue: Color32::from_rgb(40, 79, 157),
    green: Color32::from_rgb(33, 96, 74),
    ochre: Color32::from_rgb(119, 80, 14),
    gray: Color32::from_rgb(131, 131, 141),
};

pub const DARK: Pal = Pal {
    page: Color32::from_rgb(9, 10, 15),
    raised: Color32::from_rgb(24, 25, 34),
    sunken: Color32::from_rgb(33, 34, 45),
    rule: Color32::from_rgb(41, 42, 53),
    border: Color32::from_rgb(117, 119, 134),
    ink: Color32::from_rgb(246, 245, 244),
    ink2: Color32::from_rgb(197, 197, 208),
    ink3: Color32::from_rgb(166, 167, 183),
    cover: Color32::from_rgb(16, 17, 23),
    cover_ink: Color32::from_rgb(246, 245, 244),
    cover_dim: Color32::from_rgb(178, 179, 193),
    cover_hover: Color32::from_rgb(36, 37, 49),
    accent: Color32::from_rgb(255, 173, 132),
    on_accent: Color32::from_rgb(36, 22, 15),
    accent_ink: Color32::from_rgb(255, 178, 140),
    red: Color32::from_rgb(255, 145, 135),
    blue: Color32::from_rgb(149, 186, 255),
    green: Color32::from_rgb(124, 217, 174),
    ochre: Color32::from_rgb(239, 194, 116),
    gray: Color32::from_rgb(130, 133, 147),
};

thread_local! {
    // Per thread, so UI tests that render light and dark in parallel do not mix colours.
    static DARK_MODE: Cell<bool> = const { Cell::new(false) };
}

/// The colours of the mode being drawn right now.
pub fn pal() -> &'static Pal {
    if DARK_MODE.with(|d| d.get()) {
        &DARK
    } else {
        &LIGHT
    }
}

pub fn is_dark() -> bool {
    DARK_MODE.with(|d| d.get())
}

/// Called at the top of every frame: follows egui's current theme (Windows or the owner's pick).
pub fn sync(ctx: &egui::Context) {
    DARK_MODE.with(|d| d.set(ctx.theme() == egui::Theme::Dark));
}

/// Ljust, mörkt or the same as Windows. Saved with the window layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 3] = [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark];

    pub fn label(self) -> &'static str {
        match self {
            ThemeChoice::System => "Som Windows",
            ThemeChoice::Light => "Ljust",
            ThemeChoice::Dark => "Mörkt",
        }
    }

    pub fn apply(self, ctx: &egui::Context) {
        let want = match self {
            ThemeChoice::System => egui::ThemePreference::System,
            ThemeChoice::Light => egui::ThemePreference::Light,
            ThemeChoice::Dark => egui::ThemePreference::Dark,
        };
        if ctx.options(|o| o.theme_preference) != want {
            ctx.set_theme(want);
        }
    }
}

/// Spacing scale (4 pt grid).
pub const S1: f32 = 4.0;
pub const S2: f32 = 8.0;
pub const S3: f32 = 16.0;
pub const S4: f32 = 24.0;
#[allow(dead_code)]
pub const S5: f32 = 32.0;

/// Width of the cover (the conversation list) and of the reading column.
pub const SIDEBAR_W: f32 = 256.0;
pub const COLUMN_W: f32 = 720.0;

pub fn status_color(s: RunStatus) -> Color32 {
    let c = pal();
    match s {
        RunStatus::Offline => c.gray,
        RunStatus::Idle => c.green,
        RunStatus::Starting | RunStatus::Working => c.blue,
        RunStatus::NeedsApproval => c.ochre,
        RunStatus::Paused => c.gray,
        RunStatus::Error => c.red,
    }
}

/// Keep the ochre badge readable on both sidebar backgrounds.
pub fn waiting_badge() -> (Color32, Color32) {
    (pal().ochre, pal().cover)
}

/// A word for a status, so colour is never the only signal.
pub fn task_color(s: TaskStatus) -> Color32 {
    let c = pal();
    match s {
        TaskStatus::Todo => c.ink3,
        TaskStatus::InProgress => c.blue,
        TaskStatus::Review => c.ochre,
        TaskStatus::Done => c.green,
    }
}

/// A stable, quiet tint per agent name: the "name plate" that tells agents apart in a list.
/// Muted inks that read as text on the page in both modes.
pub fn name_color(name: &str) -> Color32 {
    // Calm, non-reddish inks: deep spruce, slate blue, muted plum, warm olive,
    // charcoal teal and charcoal indigo. Red stays reserved for errors.
    const L: [Color32; 6] = [
        Color32::from_rgb(36, 84, 68),
        Color32::from_rgb(44, 89, 160),
        Color32::from_rgb(110, 72, 128),
        Color32::from_rgb(124, 88, 18),
        Color32::from_rgb(60, 92, 120),
        Color32::from_rgb(74, 80, 104),
    ];
    const D: [Color32; 6] = [
        Color32::from_rgb(140, 199, 174),
        Color32::from_rgb(147, 177, 242),
        Color32::from_rgb(196, 170, 218),
        Color32::from_rgb(221, 174, 82),
        Color32::from_rgb(150, 186, 214),
        Color32::from_rgb(170, 178, 206),
    ];
    let h = name.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    let set = if is_dark() { &D } else { &L };
    set[(h as usize) % set.len()]
}

pub fn alpha(c: Color32, a: f32) -> Color32 {
    let [r, g, b, _] = c.to_array();
    Color32::from_rgba_unmultiplied(r, g, b, (a.clamp(0.0, 1.0) * 255.0) as u8)
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// A quiet wash of a meaning colour, for selected rows and badges.
pub fn wash(c: Color32) -> Color32 {
    mix(pal().page, c, if is_dark() { 0.16 } else { 0.10 })
}

pub fn reading_font(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}

/// Corner radii: controls, cards and rows, dialogs. Nothing else, nothing rounder.
pub const R_SM: u8 = 11;
pub const R_MD: u8 = 15;
pub const R_LG: u8 = 20;

/// Page title.
pub fn heading(t: impl Into<String>) -> RichText {
    RichText::new(t).font(semibold(24.0)).color(pal().ink)
}

pub fn title(t: impl Into<String>) -> RichText {
    RichText::new(t).font(semibold(16.0)).color(pal().ink)
}

pub fn small(t: impl Into<String>) -> RichText {
    RichText::new(t).size(12.0).color(pal().ink2)
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(pal().raised)
        .stroke(Stroke::new(1.0, pal().rule))
        .corner_radius(CornerRadius::same(R_MD))
        .inner_margin(Margin::same(16))
}

#[allow(dead_code)]
pub fn panel_frame() -> egui::Frame {
    egui::Frame::new().fill(pal().page).inner_margin(Margin::same(10))
}

/// Primary action button: the one filled button on a screen.
pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(crate::language::tr_label(text)).color(pal().on_accent).font(medium(14.0)))
        .fill(pal().accent)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(R_SM))
        .min_size(egui::vec2(0.0, 34.0))
}

/// The main action of a form. While it can't be used yet it turns quiet and hovering says
/// what is missing.
pub fn primary_when(ui: &mut egui::Ui, enabled: bool, text: &str, missing: &str) -> egui::Response {
    if enabled {
        ui.add(primary(text))
    } else {
        let b = egui::Button::new(RichText::new(crate::language::tr_label(text)).color(pal().ink3))
            .fill(pal().sunken)
            .stroke(Stroke::new(1.0, pal().rule))
            .corner_radius(CornerRadius::same(R_SM))
            .min_size(egui::vec2(0.0, 34.0));
        ui.add_enabled(false, b).on_disabled_hover_text(missing.to_string())
    }
}

/// Destructive action: red ink on the page, not a filled alarm.
pub fn danger(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(crate::language::tr_label(text)).color(pal().red).font(medium(14.0)))
        .fill(pal().raised)
        .stroke(Stroke::new(1.0, alpha(pal().red, 0.55)))
        .corner_radius(CornerRadius::same(R_SM))
        .min_size(egui::vec2(0.0, 34.0))
}

pub fn secondary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(crate::language::tr_label(text)).color(pal().ink))
        .fill(pal().raised)
        .stroke(Stroke::new(1.0, pal().border))
        .corner_radius(CornerRadius::same(R_SM))
        .min_size(egui::vec2(0.0, 34.0))
}

pub fn ghost(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(crate::language::tr_label(text)).color(pal().ink2)).frame(false)
}

/// A small action that is not the main thing on the page: no frame until the pointer is over it.
#[allow(dead_code)]
pub fn quiet(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(crate::language::tr_label(text)).color(pal().ink2))
        .frame_when_inactive(false)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(R_SM))
        .min_size(egui::vec2(0.0, 30.0))
}

/// One of several choices next to each other (tabs, segments, filters): the chosen one has a soft
/// neutral fill and heavier text, in every view.
#[allow(dead_code)]
pub fn choice(ui: &mut egui::Ui, selected: bool, text: &str, role: egui::Role) -> egui::Response {
    let label = crate::language::tr_label(text);
    let ink = RichText::new(label.clone()).font(if selected { medium(14.0) } else { FontId::proportional(14.0) });
    let button = egui::Button::new(ink.color(if selected { pal().ink } else { pal().ink2 }))
        .frame_when_inactive(selected)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(R_SM))
        .min_size(egui::vec2(0.0, 32.0));
    let resp = ui.add(if selected { button.fill(chosen()) } else { button });
    resp.widget_info(|| egui::WidgetInfo::selected(role, ui.is_enabled(), selected, &label));
    resp
}

/// The fill of a chosen row, tab or segment.
#[allow(dead_code)]
pub fn chosen() -> Color32 {
    mix(pal().page, pal().ink, if is_dark() { 0.12 } else { 0.07 })
}

/// A heading that folds its contents, with the same arrow as the rows in the settings.
pub fn fold(heading: impl egui::IntoAtoms<'static>) -> egui::CollapsingHeader<'static> {
    egui::CollapsingHeader::new(heading).icon(|ui, open, resp| {
        let glyph = if open > 0.5 { "\u{E136}" } else { "\u{E13A}" };
        ui.painter().text(resp.rect.center(), egui::Align2::CENTER_CENTER, glyph, FontId::proportional(14.0), pal().ink2);
    })
}

/// Where the widget with keyboard focus is. `read_response` would take the focus from a field that
/// got it in this frame by a click somewhere else, such as Paste in its menu.
pub fn focus_rect(ctx: &egui::Context) -> Option<egui::Rect> {
    let id = ctx.memory(|m| m.focused())?;
    ctx.viewport(|v| v.this_pass.widgets.get(id).or_else(|| v.prev_pass.widgets.get(id)).map(|w| w.rect))
}

/// Actions that belong to a row or a message: always in place for the keyboard and for screen
/// readers, drawn only while `shown` (the pointer is over the row), one of them has focus, or
/// the screen is a touch screen.
#[allow(dead_code)]
pub fn reveal<R>(ui: &mut egui::Ui, id: egui::Id, shown: bool, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let ctx = ui.ctx().clone();
    let held = id.with("held");
    let focused = ctx.data(|d| d.get_temp::<bool>(held)).unwrap_or(false);
    let t = crate::motion::hover(&ctx, id, shown || focused || ctx.input(|i| i.has_touch_screen()));
    let drawn = ui.scope(|ui| {
        ui.multiply_opacity(t);
        add(ui)
    });
    let now = focus_rect(&ctx).is_some_and(|r| drawn.response.rect.contains(r.center()));
    if now != focused {
        ctx.data_mut(|d| d.insert_temp(held, now));
        ctx.request_repaint();
    }
    drawn.inner
}

/// Makes a hand-painted clickable area usable without a mouse and by screen readers:
/// gives it a role and a name (AccessKit), and draws a clear focus ring when it has
/// keyboard focus (Tab to move, Enter or Space to press, as for egui's own buttons).
pub fn accessible(ui: &egui::Ui, resp: &egui::Response, role: egui::Role, label: &str, rect: egui::Rect, radius: u8) {
    let label = label.to_string();
    resp.widget_info(|| egui::WidgetInfo::labeled(role, ui.is_enabled(), label.clone()));
    if resp.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.0), CornerRadius::same(radius.saturating_add(2)), Stroke::new(2.0, pal().blue), egui::StrokeKind::Outside);
    }
}

/// A status word with a small dot in front. No pill, no fill: ink on the page.
pub fn pill(ui: &mut egui::Ui, color: Color32, text: &str) -> egui::Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 14.0), egui::Sense::hover());
        ui.painter().circle_filled(r.center(), 3.5, color);
        ui.label(RichText::new(text).size(12.0).color(pal().ink2));
    })
    .response
}

fn visuals(c: &Pal, dark: bool) -> Visuals {
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = c.page;
    v.window_fill = c.raised;
    v.extreme_bg_color = c.raised; // text fields
    v.text_edit_bg_color = Some(c.raised);
    v.faint_bg_color = c.sunken;
    v.window_stroke = Stroke::new(1.0, c.rule);
    v.window_corner_radius = CornerRadius::same(R_LG);
    v.menu_corner_radius = CornerRadius::same(R_SM);
    v.selection.bg_fill = alpha(c.accent, if dark { 0.45 } else { 0.24 });
    v.selection.stroke = Stroke::new(1.0, c.ink);
    v.text_cursor.stroke = Stroke::new(2.0, c.ink);
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    v.hyperlink_color = c.accent_ink;
    v.warn_fg_color = c.ochre;
    v.error_fg_color = c.red;
    v.override_text_color = Some(c.ink);
    v.widgets.noninteractive.bg_fill = c.page;
    v.widgets.noninteractive.weak_bg_fill = c.page;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, c.rule);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, c.ink);
    // Slider rails and checkbox wells read clearly against raised cards in both light and dark.
    v.widgets.inactive.bg_fill = c.sunken;
    v.widgets.inactive.weak_bg_fill = c.raised;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, c.border);
    v.widgets.inactive.fg_stroke = Stroke::new(1.5, c.ink);
    v.widgets.inactive.corner_radius = CornerRadius::same(R_SM);
    v.widgets.hovered.bg_fill = c.sunken;
    v.widgets.hovered.weak_bg_fill = c.sunken;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, c.ink3);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, c.ink);
    v.widgets.hovered.corner_radius = CornerRadius::same(R_SM);
    v.widgets.hovered.expansion = 0.0;
    v.widgets.active.bg_fill = c.sunken;
    v.widgets.active.weak_bg_fill = c.sunken;
    v.widgets.active.bg_stroke = Stroke::new(1.0, c.ink);
    v.widgets.active.fg_stroke = Stroke::new(1.0, c.ink);
    v.widgets.active.corner_radius = CornerRadius::same(R_SM);
    v.widgets.active.expansion = 0.0;
    v.widgets.open.corner_radius = CornerRadius::same(R_SM);
    v.widgets.open.bg_fill = c.sunken;
    v.widgets.open.weak_bg_fill = c.sunken;
    // Shadows only where something floats above the page (menus, dialogs), and soft.
    let shade = if dark { 120 } else { 28 };
    v.popup_shadow = egui::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(shade) };
    v.window_shadow = egui::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(shade) };
    v
}

/// How far one notch on the mouse wheel scrolls, in points.
const WHEEL_NOTCH: f32 = 100.0;

pub fn install(ctx: &egui::Context) {
    // One notch on the wheel moves as far as in a browser. The default is less than half of that.
    ctx.options_mut(|o| o.input_options.line_scroll_speed = WHEEL_NOTCH);
    crate::fonts::install(ctx);
    ctx.add_plugin(crate::rtl::ReadingOrder::default());

    ctx.set_visuals_of(egui::Theme::Light, visuals(&LIGHT, false));
    ctx.set_visuals_of(egui::Theme::Dark, visuals(&DARK, true));
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.interact_size.y = 32.0;
        s.spacing.scroll.bar_width = 6.0;
        s.spacing.scroll.floating = true;
        s.spacing.scroll.active_handle_opacity = 0.3;
        s.spacing.scroll.interact_handle_opacity = 0.7;
        s.animation_time = crate::motion::FAST; // egui's own widgets (checkbox, collapsing) on the same tempo
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(14.0));
        s.text_styles.insert(egui::TextStyle::Button, FontId::new(14.0, FontFamily::Name("medium".into())));
        s.text_styles.insert(egui::TextStyle::Small, FontId::proportional(12.0));
        s.text_styles.insert(egui::TextStyle::Monospace, FontId::monospace(12.0));
        s.text_styles.insert(egui::TextStyle::Heading, FontId::new(20.0, FontFamily::Name("semibold".into())));
    });
    sync(ctx);
}

/// Crisp text at every Windows scaling (100–300 %).
///
/// Glyphs are hinted and placed on whole physical pixels (no sub-pixel binning), which is
/// what makes text look sharp rather than soft. At 150 % and up the spacing error from
/// whole-pixel placement is under a third of a point, so nothing is lost.
/// Re-applied if the scale changes, for example when the window moves to another monitor.
pub fn keep_sharp(ctx: &egui::Context) {
    let ok = ctx.global_style().visuals.text_options.font_hinting && !ctx.global_style().visuals.text_options.subpixel_binning;
    if !ok {
        ctx.all_styles_mut(|s| {
            s.visuals.text_options.font_hinting = true;
            s.visuals.text_options.subpixel_binning = false;
        });
    }
}

/// Human time like "nyss", "3 min", "14:05", "Igår 14:05", "21/12 14:05".
pub fn ago(ms: i64) -> String {
    ago_in(crate::language::current(), ms)
}

pub fn ago_in(words: crate::language::Words, ms: i64) -> String {
    let now = chrono::Utc::now().timestamp_millis();
    let d = (now - ms).max(0) / 1000;
    if d < 10 {
        if words == crate::language::Words::new("sv") { "nyss".into() } else { words.text("Just now").into() }
    } else if d < 60 {
        format!("{d} s")
    } else if d < 3600 {
        format!("{} min", d / 60)
    } else {
        moment(words, ms, chrono::Local::now().date_naive())
    }
}

/// A time of day, with its day when that is not `today`.
fn moment(words: crate::language::Words, ms: i64, today: chrono::NaiveDate) -> String {
    use chrono::Datelike;
    let Some(t) = chrono::DateTime::from_timestamp_millis(ms).map(|t| t.with_timezone(&chrono::Local)) else {
        return String::new();
    };
    let (day, time) = (t.date_naive(), t.format("%H:%M"));
    if day == today {
        time.to_string()
    } else if Some(day) == today.pred_opt() {
        format!("{} {time}", words.text("Yesterday"))
    } else if day.year() != today.year() || words != crate::language::Words::new("sv") {
        // "3/4" is April to some and March to others.
        format!("{} {time}", day.format("%Y-%m-%d"))
    } else {
        format!("{}/{} {time}", day.day(), day.month())
    }
}

#[test]
fn an_older_time_says_which_day_it_was() {
    use chrono::TimeZone;
    let at = |y, m, d, h| chrono::Local.with_ymd_and_hms(y, m, d, h, 5, 0).unwrap();
    let today = at(2026, 12, 22, 9).date_naive();
    let label = |language, t: chrono::DateTime<chrono::Local>| moment(crate::language::Words::new(language), t.timestamp_millis(), today);
    assert_eq!(label("sv", at(2026, 12, 22, 7)), "07:05");
    assert_eq!(label("sv", at(2026, 12, 21, 14)), "Igår 14:05");
    assert_eq!(label("sv", at(2026, 12, 3, 14)), "3/12 14:05");
    assert_eq!(label("sv", at(2025, 12, 21, 14)), "2025-12-21 14:05");
    assert_eq!(label("en", at(2026, 12, 21, 14)), "Yesterday 14:05");
    assert_eq!(label("en", at(2026, 12, 3, 14)), "2026-12-03 14:05");
}

pub fn clock(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.with_timezone(&chrono::Local).format("%H:%M:%S").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
thread_local! {
    pub(crate) static DAY_LABELS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The day rail above a conversation: "I dag · tisdag 16 december" and the week number.
pub fn day_rail(ms: i64) -> (String, String) {
    #[cfg(test)]
    DAY_LABELS.set(DAY_LABELS.get() + 1);
    use chrono::Datelike;
    let Some(t) = chrono::DateTime::from_timestamp_millis(ms).map(|t| t.with_timezone(&chrono::Local)) else {
        return (String::new(), String::new());
    };
    let today = chrono::Local::now().date_naive();
    let d = t.date_naive();
    let words = crate::language::current();
    let swedish = words == crate::language::Words::new("sv");
    let mut name = words.date(d);
    if d.year() != today.year() {
        name = format!("{name} · {}", d.year());
    }
    let label = if d == today {
        format!("{} · {name}", crate::language::tr("I dag"))
    } else if Some(d) == today.pred_opt() {
        format!("{} · {name}", crate::language::tr("Igår"))
    } else {
        name
    };
    (label, format!("{}{}", if swedish { "v. " } else { "W" }, d.iso_week().week()))
}

/// The type scale, in points. Even sizes only, so text lands on whole pixels at
/// 100, 150, 200 and 300 % scaling. 12 metadata, 14 body, 16 row titles and the
/// user message, 20 replies and section headings, 24 page titles, 28 the welcome greeting.
/// Reserve 32 and 40 for the wordmark and opening question.
#[cfg_attr(not(test), allow(dead_code))] // enforced by a test, see below
pub const TYPE_SCALE: [f32; 8] = [12.0, 14.0, 16.0, 20.0, 24.0, 28.0, 32.0, 40.0];

#[cfg(test)]
pub(crate) mod type_tests {
    use super::*;

    #[test]
    fn sidebar_tracks_page_and_actions_are_warm() {
        for c in [LIGHT, DARK] {
            assert!(contrast(c.cover, c.page) < 1.2);
            assert!(contrast(c.cover_dim, c.cover_hover) >= 4.5);
            assert!(c.accent.r() > c.accent.g() && c.accent.g() > c.accent.b());
        }
    }

    /// Every font size written anywhere in the app must come from TYPE_SCALE.
    #[test]
    fn all_font_sizes_are_on_the_scale() {
        let sources = [
            ("answer.rs", include_str!("answer.rs")),
            ("app.rs", include_str!("app.rs")),
            ("board.rs", include_str!("board.rs")),
            ("cards.rs", include_str!("cards.rs")),
            ("changes.rs", include_str!("changes.rs")),
            ("chat.rs", include_str!("chat.rs")),
            ("conv.rs", include_str!("conv.rs")),
            ("dialogs.rs", include_str!("dialogs.rs")),
            ("graph.rs", include_str!("graph.rs")),
            ("home.rs", include_str!("home.rs")),
            ("logs.rs", include_str!("logs.rs")),
            ("prefs_ui.rs", include_str!("prefs_ui.rs")),
            ("settings.rs", include_str!("settings.rs")),
            ("shell.rs", include_str!("shell.rs")),
            ("team.rs", include_str!("team.rs")),
            ("theme.rs", include_str!("theme.rs")),
            ("welcome.rs", include_str!("welcome.rs")),
        ];
        let calls = [".size(", "proportional(", "semibold(", "medium(", "monospace(", "FontId::new(", "reading_font(", "display_font("];
        let mut bad = Vec::new();
        for (file, src) in sources {
            for call in calls {
                for (i, _) in src.match_indices(call) {
                    let rest = &src[i + call.len()..];
                    let num: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
                    if let Ok(v) = num.parse::<f32>() {
                        if !super::TYPE_SCALE.contains(&v) {
                            bad.push(format!("{file}: {call}{num}"));
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "font sizes off the type scale: {bad:?}");
    }

    fn lum(c: Color32) -> f64 {
        let f = |v: u8| {
            let s = v as f64 / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    }

    pub(crate) fn contrast(a: Color32, b: Color32) -> f64 {
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Both modes: every text ink passes WCAG AA (4.5:1) on every surface it is used on,
    /// control edges and status dots pass 3:1 (WCAG 1.4.11), and the cover text passes on the cover.
    #[test]
    fn both_palettes_pass_contrast() {
        for (mode, c) in [("ljust", LIGHT), ("mörkt", DARK)] {
            let mut bad = vec![];
            let mut need = |what: &str, fg: Color32, bg: Color32, min: f64| {
                let r = contrast(fg, bg);
                if r < min {
                    bad.push(format!("{mode}: {what} {r:.2}:1 < {min}"));
                }
            };
            for (sname, s) in [("page", c.page), ("raised", c.raised), ("sunken", c.sunken)] {
                for (iname, i) in [("ink", c.ink), ("ink2", c.ink2), ("ink3", c.ink3), ("red", c.red), ("blue", c.blue), ("green", c.green), ("ochre", c.ochre), ("accent_ink", c.accent_ink)] {
                    need(&format!("{iname} on {sname}"), i, s, 4.5);
                }
                need(&format!("border on {sname}"), c.border, s, 3.0);
            }
            need("on_accent on accent", c.on_accent, c.accent, 4.5);
            need("cover_ink on cover", c.cover_ink, c.cover, 4.5);
            need("cover_dim on cover", c.cover_dim, c.cover, 4.5);
            need("cover_ink on cover_hover", c.cover_ink, c.cover_hover, 4.5);
            need("gray dot on page", c.gray, c.page, 2.0);
            need("red on wash", c.red, mix(c.page, c.red, 0.16), 4.5);
            assert!(bad.is_empty(), "{bad:?}");
        }
    }

    /// What the owner reads before he says yes, with the colours, washes and buttons as they are drawn.
    #[test]
    fn warnings_and_approvals_stay_readable() {
        assert!(TYPE_SCALE.iter().all(|size| *size >= 12.0), "text too small to read");
        fn painted(shape: &egui::Shape, fills: &mut Vec<Color32>, texts: &mut Vec<(Color32, f32)>) {
            match shape {
                egui::Shape::Vec(all) => all.iter().for_each(|s| painted(s, fills, texts)),
                egui::Shape::Rect(r) if r.fill.a() > 0 => fills.push(r.fill),
                egui::Shape::Text(t) => texts.extend(t.galley.job.sections.iter().map(|s| {
                    (t.override_text_color.unwrap_or(if s.format.color == Color32::PLACEHOLDER { t.fallback_color } else { s.format.color }), s.format.font_id.size)
                })),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        install(&ctx);
        for choice in [ThemeChoice::Light, ThemeChoice::Dark] {
            choice.apply(&ctx);
            sync(&ctx);
            let c = pal();
            let inks = [c.ink, c.ink2, c.ochre, c.red, status_color(RunStatus::NeedsApproval), status_color(RunStatus::Error), task_color(TaskStatus::Review)];
            for (i, ink) in inks.into_iter().enumerate() {
                for (n, under) in [c.page, c.raised, c.sunken, wash(c.ochre), wash(c.red)].into_iter().enumerate() {
                    assert!(contrast(ink, under) >= 4.5, "{choice:?}: ink {i} on {n} is {:.2}:1", contrast(ink, under));
                }
            }
            for (name, button) in [("primary", primary as fn(&str) -> egui::Button<'static>), ("danger", danger), ("secondary", secondary)] {
                let mut output = ctx.run_ui(Default::default(), |ui| { ui.add(button("Tillåt")); });
                output.textures_delta.clear();
                let (mut fills, mut texts) = (vec![], vec![]);
                for s in &output.shapes { painted(&s.shape, &mut fills, &mut texts); }
                let fill = *fills.last().expect("no button was drawn");
                assert!(!texts.is_empty(), "{name} has no text");
                for (ink, size) in texts {
                    assert!(contrast(ink, fill) >= 4.5 && size >= 12.0, "{choice:?}: {name} is {:.2}:1 at {size}", contrast(ink, fill));
                }
            }
        }
    }

    /// The old neon world is gone: no cyan or violet anywhere in either palette.
    #[test]
    fn no_neon_left() {
        for c in [LIGHT, DARK] {
            for col in [c.accent, c.accent_ink, c.blue, c.green, c.red, c.ochre] {
                let (r, g, b) = (col.r() as i32, col.g() as i32, col.b() as i32);
                let cyan = g > 180 && b > 200 && r < 120;
                let violet = b > 200 && r > 140 && g < 160;
                assert!(!cyan && !violet, "{col:?} looks neon");
            }
        }
    }

    /// The map key shows five states; each needs its own colour, or the key says nothing.
    /// (Waiting for you is ochre like the approval strip, not red like an error.)
    #[test]
    fn the_map_key_has_one_colour_per_state() {
        let ctx = egui::Context::default();
        install(&ctx);
        for choice in [ThemeChoice::Light, ThemeChoice::Dark] {
            choice.apply(&ctx);
            sync(&ctx);
            let keys = [RunStatus::Working, RunStatus::NeedsApproval, RunStatus::Idle, RunStatus::Error, RunStatus::Offline];
            for (i, a) in keys.iter().enumerate() {
                for b in &keys[i + 1..] {
                    assert_ne!(status_color(*a), status_color(*b), "{a:?} and {b:?} share a colour");
                }
            }
            assert_eq!(status_color(RunStatus::NeedsApproval), pal().ochre);
        }
    }

    /// The badge on the cover means "waiting for you", so it is ochre, not error red, and both
    /// the badge on the cover and its digits on the badge are readable.
    #[test]
    fn the_waiting_badge_is_ochre_and_readable() {
        let ctx = egui::Context::default();
        install(&ctx);
        for choice in [ThemeChoice::Light, ThemeChoice::Dark] {
            choice.apply(&ctx);
            sync(&ctx);
            let (fill, digits) = waiting_badge();
            assert_ne!(fill, pal().red);
            assert_ne!(fill, LIGHT.red);
            assert!(contrast(fill, pal().cover) >= 3.0, "badge on cover {:.2}", contrast(fill, pal().cover));
            assert!(contrast(digits, fill) >= 4.5, "digits on badge {:.2}", contrast(digits, fill));
        }
    }

    #[test]
    #[cfg(windows)]
    fn desktop_languages_use_installed_windows_script_fonts() {
        let ctx = egui::Context::default();
        install(&ctx);
        let system = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("Fonts");
        let samples = [
            ("segoeui.ttf", "العربية اردو"),
            ("Nirmala.ttc", "हिन्दी বাংলা"),
            ("msyh.ttc", "简体中文"),
            ("msgothic.ttc", "日本語 ひらがな"),
            ("malgun.ttf", "한국어"),
        ];
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let missing = ui.fonts_mut(|fonts| {
                let mut missing = Vec::new();
                for (file, sample) in samples {
                    if system.join(file).is_file() {
                        for font in [FontId::proportional(14.), medium(14.), semibold(14.), reading_font(28.)] {
                            if !fonts.has_glyphs(&font, sample) {
                                missing.push((file, font.family));
                            }
                        }
                    }
                }
                missing
            });
            assert!(missing.is_empty(), "installed writing systems missing from the UI: {missing:?}");
        });
        output.textures_delta.clear();
    }

    #[test]
    fn the_theme_follows_the_context() {
        let ctx = egui::Context::default();
        install(&ctx);
        ThemeChoice::Light.apply(&ctx);
        sync(&ctx);
        assert_eq!(pal().page, LIGHT.page);
        ThemeChoice::Dark.apply(&ctx);
        sync(&ctx);
        assert_eq!(pal().page, DARK.page);
        assert_eq!(ctx.style_of(egui::Theme::Dark).visuals.panel_fill, DARK.page);
        assert_eq!(ctx.style_of(egui::Theme::Light).visuals.panel_fill, LIGHT.page);
    }

    /// Agent name plates must never read as error red or rust, and every tint must be
    /// readable as text on page, cards and wells in both modes.
    #[test]
    fn name_colours_are_calm_and_readable() {
        let mut names: Vec<String> = ["lead", "engine", "netcode", "tester", "reviewer", "developer", "developer2", "developer3", "developer4", "qa", "agent-8", "jarvis"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        names.extend((0..100).map(|i| format!("agent-{i}")));
        let mut tints = Vec::new();
        for (dark, p) in [(false, LIGHT), (true, DARK)] {
            DARK_MODE.with(|d| d.set(dark));
            for n in &names {
                let c = name_color(n);
                let (r, g, b) = (c.r() as f32, c.g() as f32, c.b() as f32);
                let max = r.max(g).max(b);
                let min = r.min(g).min(b);
                let chroma = max - min;
                if max > 0.0 && chroma / max > 0.15 {
                    let hue = if max == r {
                        60.0 * (((g - b) / chroma) % 6.0)
                    } else if max == g {
                        60.0 * ((b - r) / chroma + 2.0)
                    } else {
                        60.0 * ((r - g) / chroma + 4.0)
                    };
                    let hue = if hue < 0.0 { hue + 360.0 } else { hue };
                    assert!(!(hue <= 25.0 || hue >= 335.0), "name colour for {n} is red/rust (hue {hue:.0}): {c:?}");
                }
                for (sname, bg) in [("page", p.page), ("raised", p.raised), ("sunken", p.sunken)] {
                    let ratio = contrast(c, bg);
                    assert!(ratio >= 4.5, "name colour for {n} on {sname} is only {ratio:.2}:1: {c:?}");
                }
                tints.push((dark, c.r(), c.g(), c.b()));
            }
        }
        DARK_MODE.with(|d| d.set(false));
        tints.sort();
        tints.dedup();
        assert!(tints.len() >= 12, "the palette gives agents distinct tints, got {}", tints.len());
    }

    #[test]
    fn sliders_stand_out_on_raised_cards() {
        for (p, dark) in [(LIGHT, false), (DARK, true)] {
            let v = visuals(&p, dark);
            assert!(v.slider_trailing_fill, "slider progress should be visibly filled");
            assert_ne!(v.widgets.inactive.bg_fill, p.raised, "slider track must not vanish into raised cards");
        }
    }
}

#[cfg(test)]
mod wheel_tests {
    #[test]
    fn one_notch_on_the_wheel_scrolls_as_far_as_in_a_browser() {
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(400.0, 300.0)).with_context_setup(super::install)
            .build_ui_state(|ui, offset: &mut f32| {
                *offset = egui::ScrollArea::vertical().auto_shrink([false, false])
                    .show(ui, |ui| ui.allocate_space(egui::vec2(100.0, 5000.0))).state.clamped_offset().y;
            }, 0.0);
        h.run_steps(2);
        h.hover_at(egui::pos2(200.0, 150.0));
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, -1.0), phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(90);
        assert!((h.state() - 100.0).abs() < 1.5, "one notch moved {} points", h.state());
    }
}
