//! Anton installer: one small window, a folder, two shortcuts, done.
//!
//! `jarvis-setup.exe`                         installs (window)
//! `jarvis-setup.exe --uninstall [--silent]`  removes it again (used by Windows "Installed apps")

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod install;

use egui::{vec2, Color32, CornerRadius, FontId, RichText, Stroke};
use install::{say, Options, Payload};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const BG: Color32 = Color32::from_rgb(10, 13, 18);
const CARD: Color32 = Color32::from_rgb(21, 26, 35);
const CARD_HI: Color32 = Color32::from_rgb(29, 35, 46);
const TEXT: Color32 = Color32::from_rgb(230, 234, 240);
const DIM: Color32 = Color32::from_rgb(150, 160, 174);
const FAINT: Color32 = Color32::from_rgb(92, 102, 117);
const ACCENT: Color32 = Color32::from_rgb(92, 214, 242);
const RED: Color32 = Color32::from_rgb(238, 106, 118);
const GREEN: Color32 = Color32::from_rgb(76, 214, 150);

fn semibold(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("semibold".into()))
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    let uninstall = args.iter().any(|a| a == "--uninstall");
    if uninstall && args.iter().any(|a| a == "--silent") {
        let removed = install::installed_dir().or_else(exe_dir).is_some_and(|dir| {
            let ok = install::uninstall(&dir, true).is_ok();
            if ok {
                close_uninstaller(&dir);
            }
            ok
        });
        // Windows and scripts read the exit code, because nothing is shown.
        std::process::exit(if removed { 0 } else { 1 });
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/jarvis-256.png")).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(if uninstall { say("Avinstallera Anton", "Uninstall Anton") } else { say("Installera Anton", "Install Anton") })
            .with_inner_size([560.0, 590.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_icon(icon),
        ..Default::default()
    };
    let setup = Setup::new(uninstall);
    let (phase, dir) = (setup.phase.clone(), PathBuf::from(&setup.dir));
    let result = eframe::run_native(
        "jarvis-setup",
        options,
        Box::new(move |cc| {
            style(&cc.egui_ctx);
            Ok(Box::new(setup))
        }),
    );
    if uninstall && matches!(*phase.lock().unwrap(), Phase::Done) {
        close_uninstaller(&dir);
    }
    result
}

/// The last thing the uninstaller does, because its own file is in use until it has closed.
fn close_uninstaller(dir: &std::path::Path) {
    #[cfg(windows)]
    let _ = install::remove_uninstaller(dir);
    #[cfg(not(windows))]
    let _ = dir;
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from))
}

#[derive(Clone)]
enum Phase {
    Choose,
    Working { progress: f32, step: String },
    Done,
    Failed(String),
}

struct Setup {
    uninstall: bool,
    dir: String,
    desktop: bool,
    start_menu: bool,
    bring_data: bool,
    keep_data: bool,
    phase: Arc<Mutex<Phase>>,
    started: f64,
}

impl Setup {
    fn new(uninstall: bool) -> Setup {
        let dir = if uninstall { install::installed_dir().or_else(exe_dir).unwrap_or_default() } else { install::default_dir() };
        Setup {
            uninstall,
            dir: dir.display().to_string(),
            desktop: true,
            start_menu: true,
            bring_data: true,
            keep_data: true,
            phase: Arc::new(Mutex::new(Phase::Choose)),
            started: -1.0,
        }
    }

    fn run(&mut self, ctx: &egui::Context) {
        let phase = self.phase.clone();
        *phase.lock().unwrap() = Phase::Working { progress: 0.0, step: say("Förbereder", "Preparing").into() };
        let ctx = ctx.clone();
        let dir = PathBuf::from(self.dir.trim());
        if self.uninstall {
            let keep = self.keep_data;
            std::thread::spawn(move || {
                let r = install::uninstall(&dir, keep);
                *phase.lock().unwrap() = match r {
                    Ok(()) => Phase::Done,
                    Err(e) => Phase::Failed(e.to_string()),
                };
                ctx.request_repaint();
            });
            return;
        }
        let dir = install::typed_dir(dir);
        self.dir = dir.display().to_string();
        let opts = Options {
            bring_data: if self.bring_data { install::old_data_dir(&dir) } else { None },
            dir,
            desktop: self.desktop,
            start_menu: self.start_menu,
            register: true,
        };
        std::thread::spawn(move || {
            let p2 = phase.clone();
            let c2 = ctx.clone();
            let r = install::install(&opts, &Payload::embedded(), move |progress, step| {
                *p2.lock().unwrap() = Phase::Working { progress, step: step.to_string() };
                c2.request_repaint();
                // Long enough to read each step, short enough not to annoy.
                std::thread::sleep(std::time::Duration::from_millis(120));
            });
            *phase.lock().unwrap() = match r {
                Ok(()) => Phase::Done,
                Err(e) => Phase::Failed(e.to_string()),
            };
            ctx.request_repaint();
        });
    }

    fn choose(&mut self, ui: &mut egui::Ui) {
        if self.uninstall {
            card(ui, |ui| {
                ui.label(RichText::new(say("Programmapp", "Program folder")).size(12.0).color(FAINT));
                ui.label(RichText::new(&self.dir).color(TEXT));
                ui.add_space(8.0);
                ui.checkbox(&mut self.keep_data, say("Behåll mina team, inställningar och projekt", "Keep my teams, settings and projects"));
            });
            ui.add_space(22.0);
            ui.vertical_centered(|ui| {
                if ui.add(button(say("Avinstallera", "Uninstall"), Color32::from_rgb(190, 72, 86), Color32::WHITE)).clicked() {
                    self.run(&ui.ctx().clone());
                }
            });
            return;
        }
        card(ui, |ui| {
            ui.label(RichText::new(say("Installera i", "Install in")).size(12.0).color(FAINT));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.dir).desired_width(ui.available_width() - 84.0));
                if ui.button(say("Ändra…", "Change…")).clicked() {
                    if let Some(p) = rfd::FileDialog::new().set_directory(&self.dir).pick_folder() {
                        let p = install::selected_dir(p);
                        self.dir = p.display().to_string();
                    }
                }
            });
            ui.add_space(10.0);
            ui.checkbox(&mut self.start_menu, say("Lägg till i Start-menyn", "Add to the Start menu"));
            ui.checkbox(&mut self.desktop, say("Genväg på skrivbordet", "Desktop shortcut"));
            if install::old_data_dir(&PathBuf::from(self.dir.trim())).is_some() {
                ui.checkbox(&mut self.bring_data, say("Ta med team och inställningar från den valda datamappen", "Bring teams and settings from the selected data folder"));
            }
        });
        ui.add_space(22.0);
        ui.vertical_centered(|ui| {
            let ok = !self.dir.trim().is_empty();
            if ui.add_enabled(ok, button(say("Installera", "Install"), ACCENT, BG)).clicked() {
                self.run(&ui.ctx().clone());
            }
            ui.add_space(6.0);
            ui.label(RichText::new(say("Ingen administratör behövs. Tas bort under Installerade appar.", "No administrator needed. Remove it under Installed apps.")).size(12.0).color(FAINT));
        });
    }
}

impl eframe::App for Setup {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let time = ctx.input(|i| i.time);
        if self.started < 0.0 {
            self.started = time;
        }
        let t = (time - self.started) as f32;
        let phase = self.phase.lock().unwrap().clone();
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, BG);
        egui::Frame::new().inner_margin(egui::Margin::symmetric(40, 32)).show(ui, |ui| {
            ui.set_width(full.width() - 80.0);
            ui.vertical_centered(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(100.0, 100.0), egui::Sense::hover());
                let reveal = if matches!(phase, Phase::Done) { 1.0 } else { (t / 1.1).clamp(0.0, 1.0) };
                logo(ui.painter(), r.center(), 96.0, time as f32, reveal);
                ui.add_space(14.0);
                let (title, sub) = match (&phase, self.uninstall) {
                    (Phase::Done, false) => (say("Anton är installerat", "Anton is installed"), say("Du hittar det i Start-menyn och på skrivbordet.", "Find it in the Start menu and on the desktop.")),
                    (Phase::Done, true) => (say("Anton är borttaget", "Anton is removed"), say("Programmet och genvägarna är borta.", "The program and shortcuts are gone.")),
                    (Phase::Failed(_), _) => (say("Något gick fel", "Something went wrong"), say("Rätta till felet nedan och försök igen.", "Fix the problem below and try again.")),
                    (_, false) => (say("Installera Anton", "Install Anton"), say("Din kommandocentral för agentteam.", "Your command center for agent teams.")),
                    (_, true) => (say("Avinstallera Anton", "Uninstall Anton"), say("Tar bort programmet och genvägarna.", "Removes the program and shortcuts.")),
                };
                ui.label(RichText::new(title).font(semibold(26.0)).color(TEXT));
                ui.add_space(2.0);
                ui.label(RichText::new(sub).size(14.0).color(DIM));
            });
            ui.add_space(26.0);
            match phase {
                Phase::Choose => self.choose(ui),
                Phase::Working { progress, step } => {
                    ui.add_space(20.0);
                    bar(ui, progress);
                    ui.add_space(10.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new(step).size(13.0).color(DIM)));
                    ctx.request_repaint();
                }
                Phase::Done => {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        if !self.uninstall && ui.add(button(say("Starta Anton", "Start Anton"), ACCENT, BG)).clicked() {
                            let dir = PathBuf::from(self.dir.trim());
                            let _ = std::process::Command::new(dir.join("jarvis.exe")).current_dir(&dir).spawn();
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        ui.add_space(6.0);
                        if ui.add(egui::Button::new(RichText::new(say("Stäng", "Close")).color(DIM)).frame(false)).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                }
                Phase::Failed(msg) => {
                    card(ui, |ui| {
                        ui.label(RichText::new(msg).color(RED));
                    });
                    ui.add_space(16.0);
                    ui.vertical_centered(|ui| {
                        if ui.add(button(say("Försök igen", "Try again"), ACCENT, BG)).clicked() {
                            *self.phase.lock().unwrap() = Phase::Choose;
                        }
                    });
                }
            }
        });
        // The logo keeps turning slowly, like in the app.
        ctx.request_repaint_after(std::time::Duration::from_millis(if t < 1.2 { 0 } else { 33 }));
    }
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(CARD).corner_radius(CornerRadius::same(14)).inner_margin(egui::Margin::same(18)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui)
    });
}

fn button(text: &str, fill: Color32, fg: Color32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(fg).font(semibold(15.0)))
        .fill(fill)
        .corner_radius(CornerRadius::same(12))
        .min_size(vec2(200.0, 42.0))
}

fn bar(ui: &mut egui::Ui, progress: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, CornerRadius::same(3), CARD_HI);
    let mut f = r;
    f.set_width(r.width() * progress.clamp(0.0, 1.0));
    p.rect_filled(f, CornerRadius::same(3), if progress >= 1.0 { GREEN } else { ACCENT });
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// The Anton mark, drawn live (same shape as assets/jarvis.svg).
fn logo(painter: &egui::Painter, c: egui::Pos2, size: f32, time: f32, reveal: f32) {
    let s = size / 256.0;
    let r = 68.0 * s;
    let spin = time * 0.35;
    let reveal = ease(reveal);
    painter.circle_filled(c, 92.0 * s, alpha(ACCENT, 0.10 * reveal));
    let start = -std::f32::consts::FRAC_PI_2 + spin;
    let sweep = std::f32::consts::TAU * 0.875 * reveal;
    let pts: Vec<egui::Pos2> = (0..=64)
        .map(|i| {
            let a = start + sweep * i as f32 / 64.0;
            c + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    let nodes = [0.0f32, 1.0 / 3.0, 2.0 / 3.0].map(|k| {
        let a = -std::f32::consts::FRAC_PI_2 + spin + std::f32::consts::TAU * k;
        c + vec2(a.cos(), a.sin()) * r
    });
    for (i, n) in nodes.iter().enumerate() {
        let t = ((reveal - 0.3 - i as f32 * 0.15) / 0.3).clamp(0.0, 1.0);
        painter.line_segment([c, c + (*n - c) * t], Stroke::new(5.0 * s, alpha(ACCENT, 0.45)));
    }
    painter.add(egui::Shape::line(pts, Stroke::new(11.0 * s, ACCENT)));
    for (i, n) in nodes.iter().enumerate() {
        let t = ease(((reveal - 0.45 - i as f32 * 0.15) / 0.3).clamp(0.0, 1.0));
        if t > 0.0 {
            painter.circle_filled(*n, 13.0 * s * t, Color32::from_rgb(11, 17, 24));
            painter.circle_stroke(*n, 13.0 * s * t, Stroke::new(7.0 * s, Color32::from_rgb(139, 230, 250)));
        }
    }
    let breathe = 1.0 + (time * 2.2).sin() * 0.04;
    painter.circle_filled(c, 27.0 * s * reveal * breathe, ACCENT);
    painter.circle_filled(c - vec2(6.0, 7.0) * s, 11.0 * s * reveal, alpha(Color32::WHITE, 0.55));
}

fn style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    // Same fonts as the app: Plus Jakarta Sans at solid weights, Outfit for titles.
    fonts.font_data.insert("inter".into(), Arc::new(egui::FontData::from_static(include_bytes!("../../../assets/fonts/SchibstedGrotesk-Medium.ttf"))));
    fonts.font_data.insert("inter-semibold".into(), Arc::new(egui::FontData::from_static(include_bytes!("../../../assets/fonts/SchibstedGrotesk-SemiBold.ttf"))));
    fonts.families.get_mut(&egui::FontFamily::Proportional).unwrap().insert(0, "inter".into());
    fonts.families.insert(egui::FontFamily::Name("semibold".into()), vec!["inter-semibold".into(), "inter".into()]);
    ctx.set_fonts(fonts);
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = BG;
    v.extreme_bg_color = Color32::from_rgb(15, 19, 26);
    v.selection.bg_fill = alpha(ACCENT, 0.35);
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
        w.corner_radius = CornerRadius::same(8);
        w.bg_stroke = Stroke::NONE;
    }
    v.widgets.inactive.weak_bg_fill = CARD_HI;
    v.widgets.inactive.bg_fill = CARD_HI;
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(38, 45, 58);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = 30.0;
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(14.0));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(14.0));
    });
}
