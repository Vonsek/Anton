//! "Repris": a finished job as a short film, from the wish to the result. The pictures are the ones
//! that are shown while Anton works, so the film looks like the job did.
use crate::app::{Dialog, JarvisApp};
use crate::language::{tr, Words};
use crate::live::{phrase, span};
use crate::motion::{self, ease_in_out, ease_out, ease_out_back};
use crate::scene::{self, Scene};
use crate::theme::{self, *};
use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Id, Key, Modifiers, Painter, Pos2, Rect, RichText, Sense, Stroke, StrokeKind};
use egui_phosphor::regular as icon;
use jarvis_core::replay::{self, Film, Shot};
use std::sync::mpsc::{Receiver, TryRecvError};

pub const ICON: &str = icon::FILM_STRIP;
/// One picture leaves and the next one comes, in seconds.
const SWAP: f32 = 0.45;
const END: f32 = 5.0;

pub struct View {
    name: String,
    film: Option<Result<Option<Film>, String>>,
    reading: Option<Receiver<anyhow::Result<Option<Film>>>>,
    /// Where the film is, in seconds.
    at: f32,
    playing: bool,
}

/// How long each picture stays. The last one is the summary.
fn lengths(film: &Film) -> Vec<f32> {
    film.shots.iter().map(|s| match s {
        Shot::Ask { text, .. } => (2.2 + text.chars().count() as f32 / 45.0).min(5.0),
        Shot::Work { names, count, .. } => 1.6 + 0.25 * names.len() as f32 + if *count > 5 { 0.4 } else { 0.0 },
        Shot::Answer { text, .. } => (2.6 + text.chars().count() as f32 / 60.0).min(6.0),
    }).chain([END]).collect()
}

/// Which picture is shown at a time, and for how long it has been there.
fn place(lengths: &[f32], at: f32) -> (usize, f32) {
    let mut left = at.max(0.0);
    for (i, &long) in lengths.iter().enumerate() {
        if left < long || i + 1 == lengths.len() { return (i, left.min(long)); }
        left -= long;
    }
    (0, 0.0)
}

/// In the header of a thread whose latest work is done.
pub fn button(app: &mut JarvisApp, ui: &mut egui::Ui, id: &str) {
    let done = jarvis_core::threads::is_thread(id)
        && app.snap.team(id).is_some_and(|t| t.working() == 0 && t.turn.as_ref().is_some_and(|t| t.count > 0));
    if done && crate::conv::icon_button(ui, ICON, tr("Se repris")).clicked() { open(app, ui.ctx(), id); }
}

pub fn open(app: &mut JarvisApp, ctx: &egui::Context, id: &str) {
    let name = app.snap.team(id).map(|t| t.chat_name.clone()).unwrap_or_default();
    let (tell, reading) = std::sync::mpsc::channel();
    let (db, id, ctx) = (app.store.path().to_owned(), id.to_owned(), ctx.clone());
    app.sup.spawn_worker(move || {
        tell.send(jarvis_core::store::Store::open(&db).and_then(|s| replay::film(&s, &id))).ok();
        ctx.request_repaint();
    });
    app.dialog = Some(Dialog::Replay(Box::new(View { name, film: None, reading: Some(reading), at: 0.0, playing: true })));
}

pub fn show(app: &mut JarvisApp, ctx: &egui::Context, mut view: Box<View>) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    match view.reading.as_ref().map(Receiver::try_recv) {
        Some(Ok(film)) => {
            view.reading = None;
            view.film = Some(film.map_err(|e| format!("{e:#}")));
            // With reduced motion the owner turns the pages.
            view.playing = !motion::reduced();
        }
        Some(Err(TryRecvError::Disconnected)) => { view.reading = None; view.film = Some(Ok(None)); }
        _ => {}
    }
    let screen = ctx.content_rect().size();
    let width = (screen.x - 112.0).clamp(280.0, 1080.0);
    let height = (width * 0.54).min(screen.y - 280.0).max(180.0);
    let mut closed = false;
    let ((), outside) = crate::dialogs::modal(ctx, "replay", width, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(ICON).size(24.0).color(pal().accent_ink));
            ui.add(egui::Label::new(heading(if view.name.is_empty() { tr("Repris").to_owned() } else { view.name.clone() })).truncate());
        });
        ui.add_space(S2);
        let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let View { film, at, playing, .. } = &mut *view;
        if let Some(Ok(Some(film))) = film {
            let lengths = lengths(film);
            let total: f32 = lengths.iter().sum();
            keys(ui.ctx(), &lengths, at, playing);
            if *playing {
                *at += ui.input(|i| i.stable_dt).min(0.1);
                if *at >= total { (*at, *playing) = (total, false); }
                ui.ctx().request_repaint();
            }
            stage(ui, words, film, &lengths, *at, area);
            if ui.interact(area, Id::unique("replay-stage"), Sense::click()).clicked() { toggle(total, at, playing); }
            ui.add_space(S2);
            track(ui, film, &lengths, at, width);
            ui.add_space(S2);
            ui.horizontal(|ui| {
                let (glyph, text) = if *at >= total { (icon::ARROW_COUNTER_CLOCKWISE, tr("Spela igen")) } else if *playing { (icon::PAUSE, tr("Pausa")) } else { (icon::PLAY, tr("Spela")) };
                if ui.add(primary(&format!("{glyph}  {text}"))).clicked() { toggle(total, at, playing); }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| closed = ui.add(secondary(words.text("Close"))).clicked());
            });
        } else {
            ui.painter().rect_filled(area, CornerRadius::same(R_LG), pal().sunken);
            let text = match film {
                None => tr("Klipper ihop filmen…").to_owned(),
                Some(Err(why)) => crate::language::tr_text(why.as_str()),
                Some(Ok(_)) => tr("Det finns inget att visa än. En repris behöver ett svar från Anton.").to_owned(),
            };
            ui.painter().text(area.center(), Align2::CENTER_CENTER, text, FontId::proportional(16.0), pal().ink2);
        }
    });
    (!outside && !closed).then_some(Dialog::Replay(view))
}

fn toggle(total: f32, at: &mut f32, playing: &mut bool) {
    if *at >= total { (*at, *playing) = (0.0, true); } else { *playing = !*playing; }
}

fn keys(ctx: &egui::Context, lengths: &[f32], at: &mut f32, playing: &mut bool) {
    let (left, right, space) = ctx.input_mut(|i| (i.count_and_consume_key(Modifiers::NONE, Key::ArrowLeft),
        i.count_and_consume_key(Modifiers::NONE, Key::ArrowRight), i.consume_key(Modifiers::NONE, Key::Space)));
    if left + right > 0 {
        let now = place(lengths, *at).0;
        *at = settled(lengths, (now + right).saturating_sub(left).min(lengths.len() - 1));
        *playing = false;
    }
    if space { toggle(lengths.iter().sum(), at, playing); }
}

/// The time when a picture has all its parts, for the one who goes straight to it.
fn settled(lengths: &[f32], shot: usize) -> f32 {
    lengths[..shot].iter().sum::<f32>() + lengths[shot] * 0.9
}

/// The film itself.
fn stage(ui: &egui::Ui, words: Words, film: &Film, lengths: &[f32], at: f32, area: Rect) {
    let (now, t) = place(lengths, at);
    let still = motion::reduced();
    let come = if still { 1.0 } else { ease_in_out((t / SWAP).min(1.0)) };
    let p = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    p.rect_filled(area, CornerRadius::same(R_LG), pal().sunken);
    let tint = |i: usize| film.shots.get(i).map_or(Scene::Done.tint(), |s| scene_of(s).tint());
    let light = if now > 0 { theme::mix(tint(now - 1), tint(now), come) } else { tint(now) };
    scene::glow(&p, area.center() - vec2(0.0, area.height() * 0.08), area.height() * 0.8, light, 0.16);
    let a11y = ui.interact(area, Id::unique("replay-said"), Sense::hover());
    theme::accessible(ui, &a11y, egui::Role::Label, &said(words, film, now), area, R_LG);
    let slide = area.width() * 0.06;
    if now > 0 && come < 1.0 {
        // The one that leaves is drawn as it was when it was done.
        let mut old = p.clone();
        old.multiply_opacity(1.0 - come);
        shot(&old, words, film, now - 1, lengths[now - 1], lengths[now - 1], area.translate(vec2(-slide * come, 0.0)));
    }
    let mut new = p.clone();
    new.multiply_opacity(come);
    shot(&new, words, film, now, t, lengths[now], area.translate(vec2(slide * (1.0 - come), 0.0)));
    if let Some(shot) = film.shots.get(now) {
        p.text(area.right_top() + vec2(-20.0, 18.0), Align2::RIGHT_TOP, theme::clock(shot.at()).chars().take(5).collect::<String>(), FontId::proportional(14.0), pal().ink2);
    }
}

fn scene_of(shot: &Shot) -> Scene {
    match shot {
        Shot::Ask { .. } => Scene::Send,
        Shot::Work { failed: true, .. } => Scene::Fault,
        Shot::Work { what, .. } => Scene::of(what.id()),
        Shot::Answer { .. } => Scene::Write,
    }
}

fn said(words: Words, film: &Film, now: usize) -> String {
    match film.shots.get(now) {
        Some(Shot::Ask { text, .. }) => format!("{}: {text}", tr("Önskan")),
        Some(Shot::Work { what, names, .. }) => format!("{} {}", phrase(words, what.key(false), None), names.join(", ")),
        Some(Shot::Answer { text, .. }) => format!("{}: {text}", tr("Svaret")),
        None => tr("Jobbet är klart").into(),
    }
}

fn shot(p: &Painter, words: Words, film: &Film, i: usize, t: f32, long: f32, area: Rect) {
    match film.shots.get(i) {
        Some(Shot::Ask { text, .. }) => {
            // It is written while it is read, and is all there well before it leaves.
            let part = if motion::reduced() { 1.0 } else { ((t - 0.2) / (long * 0.55)).clamp(0.0, 1.0) };
            paper(p, area, tr("Önskan"), text, part, false);
        }
        Some(Shot::Answer { text, .. }) => paper(p, area, tr("Svaret"), text, 1.0, true),
        Some(Shot::Work { what, names, count, failed, .. }) => {
            let k = area.height() / 250.0;
            let at = area.center() - vec2(0.0, area.height() * 0.14);
            scene::draw(p, at, k, if *failed { Scene::Fault } else { Scene::of(what.id()) }, t);
            let line = at.y + 66.0 * k;
            p.text(pos2(at.x, line), Align2::CENTER_TOP, phrase(words, what.key(false), None), semibold(24.0), pal().ink);
            let mut detail = if *count > 1 { tr("{n} gånger").replace("{n}", &count.to_string()) } else { String::new() };
            if *failed {
                if !detail.is_empty() { detail.push_str(" · "); }
                detail.push_str(tr("gick fel"));
            }
            if !detail.is_empty() {
                p.text(pos2(at.x, line + 34.0), Align2::CENTER_TOP, detail, FontId::proportional(14.0), if *failed { pal().red } else { pal().ink2 });
            }
            chips(p, pos2(at.x, line + 66.0), names, t, area.width() - 48.0);
        }
        None => summary(p, film, t, area),
    }
}

/// The names of files, that land one after the other.
fn chips(p: &Painter, at: Pos2, names: &[String], t: f32, room: f32) {
    let each = (room / names.len().max(1) as f32 - 28.0).max(40.0);
    let texts: Vec<_> = names.iter().map(|n| {
        let mut job = egui::text::LayoutJob::simple_singleline(n.clone(), FontId::monospace(14.0), pal().ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(each);
        p.layout_job(job)
    }).collect();
    let all: f32 = texts.iter().map(|g| g.size().x + 20.0).sum::<f32>() + 8.0 * names.len().saturating_sub(1) as f32;
    let mut x = at.x - all / 2.0;
    for (i, text) in texts.into_iter().enumerate() {
        let come = if motion::reduced() { 1.0 } else { ((t - 0.35 - 0.22 * i as f32) / 0.4).clamp(0.0, 1.0) };
        let size = text.size() + vec2(20.0, 12.0);
        let rect = Rect::from_min_size(pos2(x, at.y + 26.0 * (1.0 - ease_out_back(come))), size);
        let mut p = p.clone();
        p.multiply_opacity(ease_out(come));
        p.rect(rect, CornerRadius::same(R_SM), pal().raised, Stroke::new(1.0, pal().rule), StrokeKind::Inside);
        p.galley(rect.min + vec2(10.0, 6.0), text, pal().ink);
        x += size.x + 8.0;
    }
}

/// What somebody said, on a sheet of paper. `part` of the letters are there.
fn paper(p: &Painter, area: Rect, who: &str, text: &str, part: f32, anton: bool) {
    let width = (area.width() * 0.72).min(720.0);
    let text = said_plainly(text);
    let mut job = egui::text::LayoutJob::simple(text.clone(), if anton { FontId::proportional(16.0) } else { FontId::proportional(20.0) }, pal().ink, width - 56.0);
    job.wrap.max_rows = (((area.height() - 150.0) / if anton { 24.0 } else { 28.0 }) as usize).max(2);
    let full = p.layout_job(job.clone());
    let rect = Rect::from_center_size(area.center(), vec2(width, full.size().y + 76.0));
    p.rect(rect, CornerRadius::same(R_LG), pal().raised, Stroke::new(1.0, pal().rule), StrokeKind::Inside);
    let head = rect.min + vec2(28.0, 20.0);
    p.circle_filled(head + vec2(4.0, 9.0), 4.0, if anton { pal().accent } else { pal().ink3 });
    p.text(head + vec2(18.0, 0.0), Align2::LEFT_TOP, who, semibold(14.0), pal().ink2);
    let letters = text.chars().count();
    let shown = (letters as f32 * part).round() as usize;
    let galley = if shown >= letters { full } else {
        // The rest is there but cannot be seen, so that no line moves while it is written.
        let cut = text.char_indices().nth(shown).map_or(text.len(), |(i, _)| i);
        if let Some(first) = job.sections.first().cloned() {
            let (mut a, mut b) = (first.clone(), first);
            let at = egui::text::ByteIndex(cut);
            a.byte_range.end = at;
            b.byte_range.start = at;
            b.format.color = Color32::TRANSPARENT;
            job.sections = vec![a, b];
        }
        p.layout_job(job)
    };
    p.galley(head + vec2(0.0, 34.0), galley, pal().ink);
}

/// Without the signs that make headings and lists. A film has no time for them.
fn said_plainly(text: &str) -> String {
    let short: String = text.chars().take(1_500).collect();
    let out = crate::answer::plainly(&short);
    out.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

fn summary(p: &Painter, film: &Film, t: f32, area: Rect) {
    let k = area.height() / 270.0;
    let at = area.center() - vec2(0.0, area.height() * 0.2);
    scene::draw(p, at, k, Scene::Done, t);
    p.text(pos2(at.x, at.y + 60.0 * k), Align2::CENTER_TOP, tr("Jobbet är klart"), semibold(24.0), pal().ink);
    // The numbers run up to where they end.
    let up = if motion::reduced() { 1.0 } else { ease_out(((t - 0.4) / 1.4).clamp(0.0, 1.0)) };
    let run = |n: usize| (n as f32 * up).round().to_string();
    let mut all = vec![(span((film.worked as f64 * f64::from(up)) as i64), tr("arbetstid")), (run(film.steps), tr("steg"))];
    if film.files > 0 { all.push((run(film.files), tr("ändrade filer"))); }
    if film.tests > 0 { all.push((run(film.tests), tr("testkörningar"))); }
    let each = ((area.width() - 48.0) / all.len() as f32).min(180.0);
    let left = area.center().x - each * (all.len() as f32 - 1.0) / 2.0;
    let y = at.y + 60.0 * k + 58.0;
    for (i, (number, name)) in all.into_iter().enumerate() {
        let x = left + each * i as f32;
        p.text(pos2(x, y), Align2::CENTER_TOP, number, semibold(28.0), pal().ink);
        p.text(pos2(x, y + 38.0), Align2::CENTER_TOP, name, FontId::proportional(14.0), pal().ink2);
    }
}

/// Play and pause, and a sign for each picture that can be clicked.
fn track(ui: &mut egui::Ui, film: &Film, lengths: &[f32], at: &mut f32, width: f32) {
    let (now, t) = place(lengths, *at);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 44.0), Sense::hover());
    let slot = rect.width() / lengths.len() as f32;
    let y = rect.center().y;
    let spot = |i: usize| pos2(rect.left() + slot * (i as f32 + 0.5), y);
    let p = ui.painter().clone();
    p.line_segment([spot(0), spot(lengths.len() - 1)], Stroke::new(2.0, pal().rule));
    let head = spot(now).x + if now + 1 < lengths.len() { slot * (t / lengths[now]).min(1.0) } else { 0.0 };
    p.line_segment([spot(0), pos2(head, y)], Stroke::new(2.0, pal().accent));
    for i in 0..lengths.len() {
        let scene = film.shots.get(i).map_or(Scene::Done, scene_of);
        let r = (slot * 0.42).min(15.0);
        let hit = ui.interact(Rect::from_center_size(spot(i), vec2(slot.min(44.0), 44.0)), Id::unique(("replay-shot", i)), Sense::click());
        theme::accessible(ui, &hit, egui::Role::Button, &tr("Bild {n} av {total}").replace("{n}", &(i + 1).to_string()).replace("{total}", &lengths.len().to_string()), hit.rect, R_SM);
        let over = motion::hover(ui.ctx(), hit.id, hit.hovered());
        let here = i == now;
        let fill = if here { scene.tint() } else if i < now { theme::mix(pal().raised, scene.tint(), 0.22) } else { pal().raised };
        p.circle(spot(i), r + 2.0 * over, fill, Stroke::new(1.0, if i <= now { scene.tint() } else { pal().rule }));
        if r > 7.0 { p.text(spot(i), Align2::CENTER_CENTER, scene.glyph(), FontId::proportional(r), if here { pal().raised } else { pal().ink2 }); }
        if hit.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() { *at = lengths[..i].iter().sum::<f32>() + if motion::reduced() { lengths[i] * 0.9 } else { 0.0 }; }
    }
}

#[cfg(test)]
pub(crate) fn pause_at(app: &mut JarvisApp, shot: usize) {
    if let Some(Dialog::Replay(view)) = &mut app.dialog {
        if let Some(Ok(Some(film))) = &view.film {
            let lengths = lengths(film);
            (view.at, view.playing) = (settled(&lengths, shot.min(lengths.len() - 1)), false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_finds_its_place_and_ends_on_the_summary() {
        let lengths = [2.0, 1.0, 5.0];
        assert_eq!(place(&lengths, 0.0), (0, 0.0));
        assert_eq!(place(&lengths, 2.5), (1, 0.5));
        assert_eq!(place(&lengths, 99.0), (2, 5.0));
        for i in 0..3 { assert_eq!(place(&lengths, settled(&lengths, i)).0, i); }
    }
}
