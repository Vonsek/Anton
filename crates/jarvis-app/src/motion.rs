//! Motion system: a few named tempos and curves for the whole app (see docs/design/motion.md).
//!
//! Durations: FAST 100 ms (hover, press, toggles),
//! BASE 200 ms (things entering or changing, and pages).
//! Curves: `ease_out` for entering and changing, `ease_in` only for things leaving,
//! `ease_out_back` for small pops (badges, ✓), linear only for loops (pulse, spin).
//! Lists stagger 30 ms apart, at most 8 deep: a whole sequence is done within 500 ms.
//! Windows "Show animations" off: no sliding or popping, only short fades. Status loops
//! (working rings, approval pulse) stay, because they carry state.

use egui::emath::TSTransform;
use egui::{Context, Id, Ui};
use std::sync::atomic::{AtomicBool, Ordering};

pub const FAST: f32 = 0.10;
pub const BASE: f32 = 0.20;
const STAGGER: f32 = 0.03;
const MAX_STAGGER: usize = 8;
/// Entrance length for one list item; 8 × 30 ms stagger + 260 ms = 500 ms worst case.
const ENTER: f32 = 0.26;

static REDUCED: AtomicBool = AtomicBool::new(false);

/// Reads the Windows animation setting once at startup.
pub fn init() {
    REDUCED.store(!system_animations_enabled(), Ordering::Relaxed);
}

static FORCED: AtomicBool = AtomicBool::new(false);

/// The owner's own "less motion" setting, on top of Windows' setting.
pub fn set_forced(on: bool) {
    FORCED.store(on, Ordering::Relaxed);
}

pub fn reduced() -> bool {
    REDUCED.load(Ordering::Relaxed) || FORCED.load(Ordering::Relaxed)
}

#[cfg(windows)]
fn system_animations_enabled() -> bool {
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
fn system_animations_enabled() -> bool {
    true
}

/// Accelerating curve, for things leaving only (they get out of the way fast at the end).
pub fn ease_in(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t
}

/// Slow at both ends, for things moving between two resting places (rows closing a gap).
pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}

pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Ease-out with a small overshoot, for things that pop in (badges, checkmarks).
pub fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c1 = 1.4;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

/// 0 → 1 over `dur` seconds, starting the first frame `id` is drawn plus `delay`.
pub fn appear_with(ctx: &Context, id: Id, delay: f32, dur: f32) -> f32 {
    let now = ctx.input(|i| i.time);
    let pass = ctx.cumulative_pass_nr();
    // (start time, last pass drawn). Something that was off screen for a frame starts over,
    // so a reopened dialog or page animates in again.
    let start = ctx.data_mut(|d| {
        let slot = d.get_temp_mut_or_insert_with(id.with("appear"), || (now, pass));
        if pass > slot.1 + 1 {
            slot.0 = now;
        }
        slot.1 = pass;
        slot.0
    });
    // The app schedules the next animation frame for all visible views.
    (((now - start) as f32 - delay) / dur).clamp(0.0, 1.0)
}

/// Eased entrance progress for list item number `index`.
pub fn appear(ctx: &Context, id: Id, index: usize) -> f32 {
    if reduced() {
        // A plain short fade, all at once: no stagger.
        return appear_with(ctx, id, 0.0, FAST);
    }
    ease_out(appear_with(ctx, id, index.min(MAX_STAGGER) as f32 * STAGGER, ENTER))
}

/// 0 → 1 while hovered, at FAST tempo.
pub fn hover(ctx: &Context, id: Id, on: bool) -> f32 {
    if reduced() {
        return if on { 1.0 } else { 0.0 };
    }
    ctx.animate_bool_with_time(id.with("hover"), on, FAST)
}

/// Draws `add` fading in and rising `rise` points the first time `id` appears.
pub fn enter<R>(ui: &mut Ui, id: Id, index: usize, rise: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let t = appear(ui.ctx(), id, index);
    let rise = if reduced() { 0.0 } else { rise };
    shifted(ui, t, egui::vec2(0.0, rise * (1.0 - t)), add)
}

/// Draws `add` with opacity `t` and moved by `offset`. Snaps to exactly no transform at rest,
/// so settled text stays on the pixel grid and sharp.
pub fn shifted<R>(ui: &mut Ui, t: f32, offset: egui::Vec2, add: impl FnOnce(&mut Ui) -> R) -> R {
    if t >= 0.999 {
        return settled_fade(ui, add);
    }
    // Whole physical pixels only, so text never smears between pixels mid-animation.
    let ppp = ui.ctx().pixels_per_point();
    let snapped = (offset * ppp).round() / ppp;
    ui.scope(|ui| {
        ui.multiply_opacity(t);
        ui.with_visual_transform(TSTransform::from_translation(snapped), add).inner
    })
    .inner
}

/// Like `shifted`, but also scaled by `scale` around the centre of the available area.
/// Text is only scaled while moving; at rest there is no transform, so it stays sharp.
pub fn zoomed<R>(ui: &mut Ui, t: f32, scale: f32, offset: egui::Vec2, add: impl FnOnce(&mut Ui) -> R) -> R {
    if t >= 0.999 {
        return settled_fade(ui, add);
    }
    let c = ui.max_rect().center().to_vec2();
    let ppp = ui.ctx().pixels_per_point();
    let snapped = (offset * ppp).round() / ppp;
    let tf = TSTransform::from_translation(c + snapped) * TSTransform::from_scaling(scale) * TSTransform::from_translation(-c);
    ui.scope(|ui| {
        ui.multiply_opacity(t);
        ui.with_visual_transform(tf, add).inner
    })
    .inner
}

// Match the opacity scope and with_visual_transform so a press keeps its ID through release.
fn settled_fade<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| ui.scope(add).inner).inner
}

/// How high dot `i` of a "thinking" row is lifted at time `t` (0 = resting, 1 = top).
/// The dots take turns in a wave; under reduced motion they stay still.
pub fn think_lift(t: f32, i: usize, still: bool) -> f32 {
    if still {
        return 0.0;
    }
    let phase = (t / 1.2 - i as f32 * 0.15).rem_euclid(1.0);
    if phase < 0.5 {
        (phase * 2.0 * std::f32::consts::PI).sin().max(0.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_survives_page_transition_ending_on_release() {
        assert_click_survives(|ui, t| zoomed(ui, t, 1.0, egui::Vec2::ZERO, |ui| ui.button("Sparsam").clicked()));
    }

    #[test]
    fn click_survives_slide_ending_on_release() {
        assert_click_survives(|ui, t| shifted(ui, t, egui::vec2(0.0, 2.0), |ui| ui.button("Sparsam").clicked()));
    }

    fn assert_click_survives(button: fn(&mut Ui, f32) -> bool) {
        use egui_kittest::{kittest::Queryable, Harness};

        let mut h = Harness::builder().build_ui_state(
            move |ui, clicked: &mut bool| {
                let t = if ui.input(|i| i.pointer.primary_released()) { 1.0 } else { 0.9 };
                *clicked |= button(ui, t);
            },
            false,
        );
        h.get_by_label("Sparsam").click();
        h.step();
        assert!(*h.state());
    }

    #[test]
    fn thinking_dots_take_turns_and_hold_still_when_asked() {
        // At any moment the three dots are at different heights, so it reads as a wave.
        let t = 0.2;
        let lifts: Vec<f32> = (0..3).map(|i| think_lift(t, i, false)).collect();
        assert!(lifts[0] > lifts[1] && lifts[1] > lifts[2], "{lifts:?}");
        // Over one cycle every dot reaches the top.
        for i in 0..3 {
            let top = (0..120).map(|k| think_lift(k as f32 * 0.01, i, false)).fold(0.0, f32::max);
            assert!(top > 0.95, "dot {i} only got to {top}");
        }
        // Reduced motion: nothing moves.
        assert!((0..50).all(|k| (0..3).all(|i| think_lift(k as f32 * 0.05, i, true) == 0.0)));
    }

    #[test]
    fn curves_start_at_zero_and_land_on_one() {
        assert_eq!(ease_out(0.0), 0.0);
        assert!((ease_out(1.0) - 1.0).abs() < 1e-6);
        assert!((ease_out_back(1.0) - 1.0).abs() < 1e-6);
        assert!(ease_out_back(0.8) > 1.0, "back curve overshoots before settling");
        assert!(ease_out(0.5) > 0.5, "ease-out is fast first");
        assert!((ease_in_out(0.5) - 0.5).abs() < 1e-6 && ease_in_out(1.0) == 1.0);
        assert!(ease_in(0.5) < 0.5 && (ease_in(1.0) - 1.0).abs() < 1e-6, "ease-in is slow first");
        let worst = MAX_STAGGER as f32 * STAGGER + ENTER;
        assert!(worst <= 0.5 + 1e-6, "a staggered list must finish within 500 ms, got {worst}");
    }
}
