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
use std::cell::Cell;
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
    REDUCED.store(!crate::fonts::system_animations_enabled(), Ordering::Relaxed);
}

thread_local! {
    // Belongs to the thread that draws the window, so two windows never change each other.
    static FORCED: Cell<bool> = const { Cell::new(false) };
}

/// The owner's own "less motion" setting, on top of Windows' setting.
pub fn set_forced(on: bool) {
    FORCED.set(on);
}

pub fn reduced() -> bool {
    REDUCED.load(Ordering::Relaxed) || FORCED.get()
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

#[derive(Clone, Default)]
struct Entrances {
    pass: u64,
    visible: std::collections::HashMap<Id, (f64, u64)>,
}

impl Entrances {
    fn start(&mut self, id: Id, now: f64, pass: u64) -> f64 {
        // A notification or milestone that left the view has no active
        // animation. Sweep once per pass so IDs can follow changing messages.
        if self.pass != pass {
            self.visible.retain(|_, (_, last)| pass.saturating_sub(*last) <= 1);
            self.pass = pass;
        }
        let entry = self.visible.entry(id).or_insert((now, pass));
        entry.1 = pass;
        entry.0
    }
}

/// 0 → 1 over `dur` seconds, starting the first frame `id` is drawn plus `delay`.
pub fn appear_with(ctx: &Context, id: Id, delay: f32, dur: f32) -> f32 {
    let now = ctx.input(|i| i.time);
    let pass = ctx.cumulative_pass_nr();
    let start = ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Entrances>(Id::unique("entrances")).start(id, now, pass)
    });
    let t = (((now - start) as f32 - delay) / dur).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    t
}

/// Eased entrance progress for list item number `index`.
pub fn appear(ctx: &Context, id: Id, index: usize) -> f32 {
    if reduced() {
        // A plain short fade, all at once: no stagger.
        return appear_with(ctx, id, 0.0, FAST);
    }
    ease_out(appear_with(ctx, id, index.min(MAX_STAGGER) as f32 * STAGGER, ENTER))
}

#[derive(Clone, Copy)]
struct Place {
    rank: usize,
    drawn: f32,
    from: f32,
    started: f64,
    pass: u64,
}

#[derive(Clone, Default)]
struct Places {
    pass: u64,
    rows: std::collections::HashMap<Id, Place>,
}

/// How far from its place `y` to draw list row `id`, so that a row that changes rank
/// moves there instead of jumping. `y` is measured from the top of the list.
pub fn settle(ctx: &Context, id: Id, rank: usize, y: f32) -> f32 {
    let still = reduced();
    let now = ctx.input(|i| i.time);
    let pass = ctx.cumulative_pass_nr();
    let offset = ctx.data_mut(|d| {
        let places = d.get_temp_mut_or_default::<Places>(Id::unique("places"));
        if places.pass != pass {
            places.rows.retain(|_, row| pass.saturating_sub(row.pass) <= 1);
            places.pass = pass;
        }
        let row = places.rows.entry(id).or_insert(Place { rank, drawn: y, from: 0.0, started: now, pass });
        if row.rank != rank {
            (row.rank, row.from, row.started) = (rank, row.drawn - y, now);
        }
        let left = 1.0 - ease_in_out((now - row.started) as f32 / BASE);
        let offset = if still { 0.0 } else { row.from * left };
        (row.drawn, row.pass) = (y + offset, pass);
        offset
    });
    if offset != 0.0 {
        ctx.request_repaint();
    }
    offset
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
    fn changing_home_notifications_release_departed_animation_keys() {
        use egui_kittest::Harness;
        #[derive(Default)]
        struct View {
            update: usize,
            hidden: bool,
            progress: f32,
        }
        let mut h = Harness::builder().build_ui_state(|ui, state: &mut View| {
            if !state.hidden {
                state.progress = appear_with(ui.ctx(), Id::unique("unchanged"), 0., 0.1);
            }
            for team in 0..4 {
                let key = format!("reply:{team}:lead:{}", state.update);
                enter(ui, Id::unique(("todo", key)), team, 6., |ui| {
                    ui.label("Needs a reply");
                });
            }
        }, View::default());
        h.run_steps(45);
        assert_eq!(h.state().progress, 1.);
        let initial = h.ctx.data(|d| d.len());
        for update in 1..=512 {
            h.state_mut().update = update;
            h.step();
            assert_eq!(h.state().progress, 1., "a stable row started over");
        }
        let retained = h.ctx.data(|d| d.len());
        eprintln!("512 updates across four teams, UI entries {initial} to {retained}");
        assert!(retained <= initial + 8, "one-shot notifications left permanent keys");
        let rows = h.ctx.data(|d| d.get_temp::<Entrances>(Id::unique("entrances"))).unwrap();
        assert!(rows.visible.len() <= 9, "expired rows moved to another unbounded cache");
        h.state_mut().hidden = true;
        h.run_steps(2);
        h.state_mut().hidden = false;
        h.step();
        assert_eq!(h.state().progress, 0., "reopened notification did not animate");
    }

    #[test]
    fn a_row_that_changes_place_moves_there_and_then_rests() {
        use egui_kittest::Harness;
        #[derive(Default)]
        struct View { swapped: bool, y: [f32; 2] }
        let mut h = Harness::builder().build_ui_state(|ui, view: &mut View| {
            for row in 0..2 {
                let rank = if view.swapped { 1 - row } else { row };
                let y = rank as f32 * 34.0;
                view.y[row] = y + settle(ui.ctx(), Id::unique(("row", row)), rank, y);
            }
        }, View::default());
        let step = |h: &mut Harness<'_, View>, time: f64| {
            h.input_mut().time = Some(time);
            h.step();
            h.state().y
        };
        assert_eq!(step(&mut h, 1.0), [0.0, 34.0], "the first draw must not move");
        h.state_mut().swapped = true;
        assert_eq!(step(&mut h, 2.0), [0.0, 34.0], "the new order must start where the rows were");
        let half = step(&mut h, 2.1);
        assert!((half[0] - 17.0).abs() < 0.5 && (half[1] - 17.0).abs() < 0.5, "{half:?}");
        assert_eq!(step(&mut h, 2.25), [34.0, 0.0]);
        // Changing back halfway continues from what is on screen.
        h.state_mut().swapped = false;
        step(&mut h, 3.0);
        let half = step(&mut h, 3.1);
        h.state_mut().swapped = true;
        let next = step(&mut h, 3.1);
        assert!((next[0] - half[0]).abs() < 0.01 && (next[1] - half[1]).abs() < 0.01, "{next:?} {half:?}");
    }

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
