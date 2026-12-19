//! Glöd. Midnight surfaces, peach actions and matching daylight contrast.

use egui::{Color32, CornerRadius, FontFamily, FontId, Margin, RichText, Stroke, Visuals};
use jarvis_core::model::{Provider, RunStatus, TaskStatus};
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

/// Providers get no colour of their own: colour is reserved for state. One quiet ink.
pub fn provider_color(_p: Provider) -> Color32 {
    pal().ink3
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
    egui::Button::new(RichText::new(text.to_string()).color(pal().on_accent).font(medium(14.0)))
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
        let b = egui::Button::new(RichText::new(text.to_string()).color(pal().ink3))
            .fill(pal().sunken)
            .stroke(Stroke::new(1.0, pal().rule))
            .corner_radius(CornerRadius::same(R_SM))
            .min_size(egui::vec2(0.0, 34.0));
        ui.add_enabled(false, b).on_disabled_hover_text(missing.to_string())
    }
}

/// Destructive action: red ink on the page, not a filled alarm.
pub fn danger(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(pal().red).font(medium(14.0)))
        .fill(pal().raised)
        .stroke(Stroke::new(1.0, alpha(pal().red, 0.55)))
        .corner_radius(CornerRadius::same(R_SM))
        .min_size(egui::vec2(0.0, 34.0))
}

pub fn secondary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(pal().ink))
        .fill(pal().raised)
        .stroke(Stroke::new(1.0, pal().border))
        .corner_radius(CornerRadius::same(R_SM))
        .min_size(egui::vec2(0.0, 34.0))
}

pub fn ghost(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(pal().ink2)).frame(false)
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

// Ask Windows for a script font only when a glyph is first needed.
// The font data stays on this computer and is shared by the UI families.
#[cfg(windows)]
fn windows_script_font(request: &egui::epaint::text::FallbackRequest<'_>)
    -> Option<egui::epaint::text::FontInsert>
{
    use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    use std::sync::OnceLock;
    type Bytes = OnceLock<Option<Vec<u8>>>;
    static ARABIC: Bytes = OnceLock::new();
    static INDIC: Bytes = OnceLock::new();
    static CHINESE: Bytes = OnceLock::new();
    static JAPANESE: Bytes = OnceLock::new();
    static KOREAN: Bytes = OnceLock::new();
    let (cache, choices): (&'static Bytes, &[&str]) = match request.cluster.chars().next()? as u32 {
        0x0600..=0x08ff | 0xfb50..=0xfdff | 0xfe70..=0xfeff => (&ARABIC, &["segoeui.ttf", "arial.ttf"]),
        0x0900..=0x09ff => (&INDIC, &["Nirmala.ttc", "Nirmala.ttf"]),
        0x3040..=0x30ff | 0xff61..=0xff9f => (&JAPANESE, &["msgothic.ttc", "YuGothM.ttc", "msyh.ttc"]),
        0x1100..=0x11ff | 0x3130..=0x318f | 0xac00..=0xd7af => (&KOREAN, &["malgun.ttf", "gulim.ttc"]),
        0x2e80..=0x303f | 0x3400..=0x9fff | 0xf900..=0xfaff | 0xff00..=0xff60 =>
            (&CHINESE, &["msyh.ttc", "simsun.ttc", "msgothic.ttc"]),
        _ => return None,
    };
    let bytes = cache.get_or_init(|| {
        let fonts = std::path::PathBuf::from(std::env::var_os("WINDIR")?).join("Fonts");
        choices.iter().find_map(|file| std::fs::read(fonts.join(file)).ok())
    }).as_deref()?;
    let families = [FontFamily::Proportional, FontFamily::Monospace,
        FontFamily::Name("medium".into()), FontFamily::Name("semibold".into()), FontFamily::Name("display".into())]
        .into_iter().map(|family| InsertFontFamily { family, priority: FontPriority::Lowest }).collect();
    Some(FontInsert::new(choices[0], egui::FontData::from_static(bytes), families))
}

pub fn install(ctx: &egui::Context) {
    // Manrope throughout, Instrument Serif Italic for names and Cascadia for logs.
    let mut fonts = egui::FontDefinitions::default();
    let add = |fonts: &mut egui::FontDefinitions, key: &str, bytes: &'static [u8]| {
        let data = egui::FontData::from_static(bytes).tweak(egui::epaint::text::FontTweak { hinting: Some(false), ..Default::default() });
        fonts.font_data.insert(key.into(), data.into());
    };
    // Static cuts: egui spaces variable-font instances wrongly, so no `wght` tweaks.
    add(&mut fonts, "text", include_bytes!("../../../assets/fonts/Manrope-400.ttf"));
    add(&mut fonts, "text-medium", include_bytes!("../../../assets/fonts/Manrope-500.ttf"));
    add(&mut fonts, "text-bold", include_bytes!("../../../assets/fonts/Manrope-650.ttf"));
    add(&mut fonts, "mono", include_bytes!("../../../assets/fonts/CascadiaMono.ttf"));
    let defaults = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let with = |first: &str| std::iter::once(first.to_string()).chain(defaults.iter().cloned()).collect::<Vec<_>>();
    fonts.families.insert(FontFamily::Proportional, with("text"));
    fonts.families.insert(FontFamily::Name("medium".into()), with("text-medium"));
    fonts.families.insert(FontFamily::Name("semibold".into()), with("text-bold"));
    let mono_defaults = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    fonts.families.insert(FontFamily::Monospace, std::iter::once("mono".to_string()).chain(mono_defaults).collect());
    let load = |p: &str| std::fs::read(p).ok();
    let windows_fonts = std::env::var("WINDIR").map(|w| format!("{w}\\Fonts")).unwrap_or_else(|_| "C:\\Windows\\Fonts".into());
    // Fallbacks so every symbol in user and agent text has a glyph.
    for (key, file) in [("segoe-symbol", "seguisym.ttf"), ("segoe-emoji", "seguiemj.ttf")] {
        if let Some(data) = load(&format!("{windows_fonts}\\{file}")) {
            fonts.font_data.insert(key.into(), egui::FontData::from_owned(data).into());
            for fam in [FontFamily::Proportional, FontFamily::Monospace, FontFamily::Name("semibold".into()), FontFamily::Name("medium".into())] {
                fonts.families.entry(fam).or_default().push(key.into());
            }
        }
    }
    // Phosphor icons (MIT): one line weight for every icon. They sit in Unicode's private
    // area, so in the source an icon is written as an escape such as "\u{E4A6}" (trash).
    // Names: https://phosphoricons.com, codepoints in egui-phosphor's codepoints.rs.
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    for fam in [FontFamily::Name("medium".into()), FontFamily::Name("semibold".into()), FontFamily::Monospace] {
        let list = fonts.families.entry(fam).or_default();
        let at = list.len().min(1);
        list.insert(at, "phosphor".into());
    }
    add(&mut fonts, "display", include_bytes!("../../../assets/fonts/instrumentserif.ttf"));
    fonts.families.insert(FontFamily::Name("display".into()), with("display"));
    ctx.set_fonts(fonts);
    #[cfg(windows)]
    ctx.add_font_provider(std::sync::Arc::new(windows_script_font));

    ctx.set_visuals_of(egui::Theme::Light, visuals(&LIGHT, false));
    ctx.set_visuals_of(egui::Theme::Dark, visuals(&DARK, true));
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.interact_size.y = 32.0;
        s.spacing.scroll.bar_width = 6.0;
        s.spacing.scroll.floating = true;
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

/// Human time like "nyss", "3 min", "14:05".
pub fn ago(ms: i64) -> String {
    let now = chrono::Utc::now().timestamp_millis();
    let d = (now - ms).max(0) / 1000;
    if d < 10 {
        "nyss".into()
    } else if d < 60 {
        format!("{d} s")
    } else if d < 3600 {
        format!("{} min", d / 60)
    } else {
        chrono::DateTime::from_timestamp_millis(ms)
            .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default()
    }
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

/// The day rail above a conversation: "Idag · tisdag 16 december" and the week number.
pub fn day_rail(ms: i64) -> (String, String) {
    #[cfg(test)]
    DAY_LABELS.set(DAY_LABELS.get() + 1);
    use chrono::Datelike;
    let Some(t) = chrono::DateTime::from_timestamp_millis(ms).map(|t| t.with_timezone(&chrono::Local)) else {
        return (String::new(), String::new());
    };
    let today = chrono::Local::now().date_naive();
    let d = t.date_naive();
    const DAYS: [&str; 7] = ["måndag", "tisdag", "onsdag", "torsdag", "fredag", "lördag", "söndag"];
    const MONTHS: [&str; 12] = ["januari", "februari", "mars", "april", "maj", "juni", "juli", "augusti", "september", "oktober", "november", "december"];
    let name = format!("{} {} {}", DAYS[d.weekday().num_days_from_monday() as usize], d.day(), MONTHS[d.month0() as usize]);
    let label = if d == today {
        format!("Idag · {name}")
    } else if Some(d) == today.pred_opt() {
        format!("Igår · {name}")
    } else {
        name
    };
    (label, format!("v. {}", d.iso_week().week()))
}

pub fn tokens(n: i64) -> String {
    if n >= 1_000_000 {
        format!("{:.1} M", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{:.1} k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

/// The type scale, in points. Even sizes only, so text lands on whole pixels at
/// 100, 150, 200 and 300 % scaling. 12 metadata, 14 body, 16 row titles and the
/// user message, 20 replies and section headings, 24 page titles, 28 the welcome greeting.
/// Reserve 32 and 40 for the wordmark and opening question.
#[cfg_attr(not(test), allow(dead_code))] // enforced by a test, see below
pub const TYPE_SCALE: [f32; 8] = [12.0, 14.0, 16.0, 20.0, 24.0, 28.0, 32.0, 40.0];

#[cfg(test)]
mod type_tests {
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
            ("app.rs", include_str!("app.rs")),
            ("board.rs", include_str!("board.rs")),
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

    fn contrast(a: Color32, b: Color32) -> f64 {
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
