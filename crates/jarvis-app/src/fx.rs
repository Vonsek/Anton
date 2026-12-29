//! The one effect left: three dots that say someone is thinking. No glows, no light, no
//! sparks; state is shown with words and quiet colour, and motion only where it means
//! "this is live". Under reduced motion the dots stand still.

use crate::motion;
use crate::theme::{alpha, pal};
use egui::{pos2, vec2, Color32};

/// Three dots that rise in a slow wave, then `text`: shown while a lead or Jarvis is thinking.
pub fn thinking(ui: &mut egui::Ui, color: Color32, text: &str, still: bool) -> egui::Response {
    dots(ui, color, still);
    ui.label(egui::RichText::new(text).size(14.0).color(pal().ink2))
}

/// The dots alone. They stand still when nothing moves, so they never pretend progress.
pub fn dots(ui: &mut egui::Ui, color: Color32, still: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(20.0, 16.0), egui::Sense::hover());
    let t = ui.input(|i| i.time) as f32;
    let still = still || motion::reduced();
    for i in 0..3 {
        let lift = motion::think_lift(t, i, still);
        let c = pos2(rect.left() + 3.0 + i as f32 * 6.5, rect.center().y + 1.0 - 2.0 * lift);
        ui.painter().circle_filled(c, 2.0, alpha(color, 0.45 + 0.55 * if still { 0.6 } else { lift }));
    }
    if !still {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
}
