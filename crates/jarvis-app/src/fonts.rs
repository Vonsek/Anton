//! The fonts, from the program itself and from Windows. A font can draw one word as another, so
//! they are kept apart from the colours and sizes in `theme`. So is the call for the animation setting.
use egui::FontFamily;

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
}

/// "Show animations" in Windows. It is read here because `motion` may be changed without a question,
/// and another number in this call could change a setting.
#[cfg(windows)]
pub fn system_animations_enabled() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, pv: *mut core::ffi::c_void, win_ini: u32) -> i32;
    }
    const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
    let mut on: i32 = 1;
    // SAFETY: the call writes one BOOL into `on`, which lives for the whole call.
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&mut on as *mut i32).cast(), 0) };
    ok == 0 || on != 0
}

#[cfg(not(windows))]
pub fn system_animations_enabled() -> bool {
    true
}
