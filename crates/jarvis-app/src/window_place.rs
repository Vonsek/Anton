//! Where the window was. Windows gives a minimized window no size and places it far outside the
//! screen, and eframe saves that as if the owner had chosen it. Anton then opened as a small square
//! in the corner. This keeps the last real place instead.
use egui::{Pos2, Vec2, ViewportCommand};

/// The name eframe saves the window under.
const KEY: &str = "window";
pub const SIZE: Vec2 = Vec2::new(1500., 920.);
/// Well below the smallest window the owner can make, also with everything drawn twice as large.
const USABLE: Vec2 = Vec2::new(300., 200.);

/// The same fields as `egui_winit::WindowSettings`, which keeps them to itself.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Geometry {
    outer_position_pixels: Option<Pos2>,
    scale_factor: f32,
    inner_size_points: Vec2,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Saved {
    normal_geometry: Geometry,
    fullscreen: bool,
    maximized: bool,
}

impl Saved {
    fn usable(&self) -> bool {
        let size = self.normal_geometry.inner_size_points;
        size.is_finite() && size.x >= USABLE.x && size.y >= USABLE.y
    }
}

#[derive(Default)]
pub struct WindowPlace {
    good: Option<Saved>,
    /// This window was opened from a saved place that nobody can use.
    wrong: Option<Saved>,
}

impl WindowPlace {
    pub fn read(storage: Option<&dyn eframe::Storage>) -> Self {
        let saved: Option<Saved> = storage.and_then(|s| eframe::get_value(s, KEY));
        Self { good: saved.filter(Saved::usable), wrong: saved.filter(|s| !s.usable()) }
    }

    /// Runs after eframe has written what the window looks like now.
    pub fn keep(&mut self, storage: &mut dyn eframe::Storage) {
        let Some(now) = eframe::get_value::<Saved>(storage, KEY) else { return };
        if now.usable() {
            self.good = Some(now);
            return;
        }
        match self.good {
            Some(good) if now.maximized || now.fullscreen =>
                eframe::set_value(storage, KEY, &Saved { normal_geometry: good.normal_geometry, ..now }),
            Some(good) => eframe::set_value(storage, KEY, &good),
            // eframe keeps the wrong size for as long as the window is maximized.
            None if now.maximized || now.fullscreen => {
                let normal_geometry = Geometry { outer_position_pixels: None, inner_size_points: SIZE, ..now.normal_geometry };
                eframe::set_value(storage, KEY, &Saved { normal_geometry, ..now });
            }
            // The next start then opens with the ordinary size.
            None => storage.remove_string(KEY),
        }
    }

    /// Gives a window that opened too small its ordinary size, in the middle of the screen.
    pub fn repair(&mut self, ctx: &egui::Context) {
        let Some(wrong) = self.wrong.take() else { return };
        let screen = ctx.input(|i| i.viewport().monitor_size);
        let size = screen.map_or(SIZE, |screen| SIZE.min(screen * 0.9));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        if let Some(screen) = screen {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(((screen - size) / 2.).to_pos2()));
        }
        // Last, because both commands above make a maximized window an ordinary one.
        if wrong.maximized { ctx.send_viewport_cmd(ViewportCommand::Maximized(true)); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Disk(std::collections::HashMap<String, String>);
    impl eframe::Storage for Disk {
        fn get_string(&self, key: &str) -> Option<String> { self.0.get(key).cloned() }
        fn set_string(&mut self, key: &str, value: String) { self.0.insert(key.into(), value); }
        fn remove_string(&mut self, key: &str) { self.0.remove(key); }
        fn flush(&mut self) {}
    }

    fn window(at: f32, size: [f32; 2], maximized: bool) -> Saved {
        Saved {
            normal_geometry: Geometry { outer_position_pixels: Some(Pos2::new(at, at)), scale_factor: 1.75, inner_size_points: size.into() },
            fullscreen: false,
            maximized,
        }
    }
    fn on(disk: &Disk) -> Option<Saved> { eframe::get_value(disk, KEY) }

    #[test]
    fn a_minimized_window_does_not_replace_the_last_real_place() {
        let mut disk = Disk::default();
        let mut place = WindowPlace::default();
        let real = window(308., [1200., 800.], false);
        eframe::set_value(&mut disk, KEY, &real);
        place.keep(&mut disk);
        eframe::set_value(&mut disk, KEY, &window(-32000., [0., 0.], false));
        place.keep(&mut disk);
        assert_eq!(on(&disk), Some(real));
        // eframe remembers the empty size and saves it again once the window is maximized.
        eframe::set_value(&mut disk, KEY, &window(-32000., [0., 0.], true));
        place.keep(&mut disk);
        assert_eq!(on(&disk), Some(Saved { maximized: true, ..real }));
        // Also when Anton was minimized all the time since he started.
        let mut next = WindowPlace::read(Some(&disk));
        assert_eq!(next.wrong, None);
        eframe::set_value(&mut disk, KEY, &window(-32000., [0., 0.], false));
        next.keep(&mut disk);
        assert_eq!(on(&disk).unwrap().normal_geometry, real.normal_geometry);
    }

    #[test]
    fn a_place_that_was_saved_wrong_is_repaired_once() {
        // Word for word what the owner's ui.ron had on 2026-12-23. eframe must still read it like this.
        let mut disk = Disk::default();
        eframe::Storage::set_string(&mut disk, KEY, "(normal_geometry:(outer_position_pixels:Some((x:0.0,y:0.0)),scale_factor:1.75,inner_size_points:(x:64.21769,y:64.21769)),fullscreen:false,maximized:false)".into());
        assert!(on(&disk).is_some(), "the format has changed");
        let mut place = WindowPlace::read(Some(&disk));
        let ctx = egui::Context::default();
        let mut sent = || {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| place.repair(ui.ctx()));
            out.textures_delta.clear();
            out.viewport_output[&egui::ViewportId::ROOT].commands.clone()
        };
        assert!(sent().contains(&ViewportCommand::InnerSize(SIZE)));
        assert!(!sent().iter().any(|c| matches!(c, ViewportCommand::InnerSize(_))), "the owner could not make it smaller");
        place.keep(&mut disk);
        assert_eq!(on(&disk), None, "a wrong place must not be kept");
    }

    #[test]
    fn a_maximized_window_with_a_wrong_size_below_is_still_maximized() {
        let mut disk = Disk::default();
        eframe::set_value(&mut disk, KEY, &window(0., [64., 64.], true));
        let mut place = WindowPlace::read(Some(&disk));
        let mut out = egui::Context::default().run_ui(egui::RawInput::default(), |ui| place.repair(ui.ctx()));
        out.textures_delta.clear();
        let sent = &out.viewport_output[&egui::ViewportId::ROOT].commands;
        // egui adds commands of its own after these, such as the theme.
        let at = |command| sent.iter().position(|c| *c == command);
        let (size, maximized) = (at(ViewportCommand::InnerSize(SIZE)), at(ViewportCommand::Maximized(true)));
        assert!(size.is_some() && size < maximized, "{sent:?}");
        // It is still maximized at the start after this one.
        place.keep(&mut disk);
        let kept = on(&disk).expect("the place was removed");
        assert!(kept.maximized);
        assert_eq!(kept.normal_geometry.inner_size_points, SIZE);
        assert_eq!(kept.normal_geometry.outer_position_pixels, None);
    }
}
