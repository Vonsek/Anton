//! "Prislapp": below the composer, about how long the wish takes and how much of a week it uses.
use crate::app::JarvisApp;
use crate::language::tr;
use crate::motion;
use crate::theme::*;
use egui::{Align2, FontId, Id, Rect, Sense};
use egui_phosphor::regular as icon;
use jarvis_core::price::{self, Answer, Basis, Price};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// Nothing is counted while the owner writes.
const REST: Duration = Duration::from_millis(600);

#[derive(Default)]
pub struct State {
    key: String,
    text: String,
    changed: Option<Instant>,
    counting: Option<Receiver<Answer>>,
    answer: Option<Answer>,
}

fn look(app: &mut JarvisApp, ctx: &egui::Context, key: &str, draft: &str) {
    let text = draft.trim();
    let state = &mut app.price;
    if state.key != key || state.text != text {
        // The old answer stays while the same wish grows. Another chat or an empty field starts over.
        if state.key != key || text.is_empty() { state.answer = None; }
        (state.key, state.text, state.counting) = (key.into(), text.into(), None);
        state.changed = (!text.is_empty()).then(Instant::now);
    }
    if let Some(answer) = state.counting.as_ref().and_then(|r| r.try_recv().ok()) { (state.counting, state.answer) = (None, Some(answer)); }
    let Some(since) = state.changed else { return };
    let left = REST.saturating_sub(since.elapsed());
    if !left.is_zero() { ctx.request_repaint_after(left); return; }
    state.changed = None;
    let (tell, counting) = std::sync::mpsc::channel();
    state.counting = Some(counting);
    let project = app.snap.team(key).map(|t| t.team().project_path.clone()).filter(|p| !p.is_empty());
    let (db, text, ctx) = (app.store.path().to_owned(), text.to_owned(), ctx.clone());
    app.sup.spawn_worker(move || {
        let answer = jarvis_core::store::Store::open(&db)
            .and_then(|s| price::estimate(&s, &text, project.as_deref(), jarvis_core::model::now_ms()));
        // A price is a help. Without it the message goes as usual.
        tell.send(answer.unwrap_or(Answer::TooShort)).ok();
        ctx.request_repaint();
    });
}

/// The line in the space below the composer. It takes no room of its own, so nothing moves.
pub fn line(app: &mut JarvisApp, ui: &mut egui::Ui, key: &str, draft: &str) {
    // The line belongs to the composer, and there is little room under it.
    ui.add_space(-ui.spacing().item_spacing.y);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), S3), Sense::hover());
    look(app, ui.ctx(), key, draft);
    let (text, why) = match &app.price.answer {
        Some(Answer::Price(p)) => (said(p), because(p)),
        Some(Answer::TooFew) => (tr("För få liknande jobb för att säga vad det tar").to_owned(), tr("Anton jämför med färdiga jobb. Efter några till vet han ungefär.").to_owned()),
        Some(Answer::TooShort) | None => return,
    };
    let known = matches!(app.price.answer, Some(Answer::Price(_)));
    let come = if motion::reduced() { 1.0 } else { ui.ctx().animate_bool_with_time(Id::unique(("price", key)), true, 0.2) };
    let ink = alpha(if known { pal().ink2 } else { pal().ink3 }, come);
    let text = if known { format!("{}  {text}", icon::TAG) } else { text };
    let place = ui.painter().text(rect.center_top() + egui::vec2(0.0, 3.0), Align2::CENTER_TOP, &text, FontId::proportional(12.0), ink);
    let hit = ui.interact(Rect::intersect(place, ui.clip_rect()), Id::unique(("price-why", key)), Sense::hover());
    accessible(ui, &hit, egui::Role::Label, &text, hit.rect, R_SM);
    hit.on_hover_text(why);
}

fn said(p: &Price) -> String {
    let time = tr("Ungefär {time}").replace("{time}", &time(p.time));
    match p.week {
        Some(week) => format!("{time} · {}", tr("{share} av en vecka").replace("{share}", &share(week))),
        None => time,
    }
}

fn because(p: &Price) -> String {
    let from = tr(match p.basis {
        Basis::Alike => "Räknat på {n} jobb som liknar det här:",
        Basis::Project => "Räknat på {n} jobb i samma projekt:",
    }).replace("{n}", &p.jobs.to_string());
    let mut out = format!("{from}\n{}", p.like.iter().map(|t| format!("•  {t}")).collect::<Vec<_>>().join("\n"));
    out.push_str("\n\n");
    out.push_str(tr("Intervallet bygger på den mittersta hälften av de registrerade arbetstiderna."));
    if p.week.is_some() {
        out.push(' ');
        out.push_str(tr("Veckan är gränsen på ett konto."));
    }
    out
}

/// "15–25 min", "1–2 h". No finer than anyone can know.
fn time((low, high): (i64, i64)) -> String {
    let minutes = |ms: i64| match (ms as f64 / 60_000.0).round() as i64 {
        m @ ..=1 => m.max(1),
        m @ 2..=10 => m,
        m => (m + 2) / 5 * 5,
    };
    let (a, b) = (minutes(low), minutes(high));
    let hours = |m: i64| {
        let half = (m + 15) / 30;
        if half % 2 == 0 { (half / 2).to_string() } else { format!("{},5", half / 2) }
    };
    if b < 90 { range(a.to_string(), b.to_string(), "min") }
    else if a < 60 { format!("{a} min–{} h", hours(b)) }
    else { range(hours(a), hours(b), "h") }
}

fn share((low, high): (f64, f64)) -> String {
    if high < 1.0 { return tr("under 1 %").into(); }
    range((low.round() as i64).max(1).to_string(), (high.round() as i64).max(1).to_string(), "%")
}

fn range(low: String, high: String, unit: &str) -> String {
    if low == high { format!("{low} {unit}") } else { format!("{low}–{high} {unit}") }
}

#[cfg(test)]
pub(crate) fn pretend(app: &mut JarvisApp, key: &str, text: &str, answer: Answer) {
    app.price = State { key: key.into(), text: text.into(), changed: None, counting: None, answer: Some(answer) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_describes_work_time_without_promising_corrections() {
        use crate::language::{current, set_current, Words};
        let price = Price {
            basis: Basis::Alike, jobs: 3, time: (900_000, 1_500_000), week: None, like: Vec::new(),
        };
        let previous = current();
        for (language, measure, promise) in [
            ("sv", "arbetstid", "rättningar efteråt är med"),
            ("en", "work time", "corrections afterwards are included"),
        ] {
            set_current(Words::new(language));
            let tooltip = because(&price).to_lowercase();
            set_current(previous);
            assert!(!tooltip.contains(promise), "{tooltip}");
            assert!(tooltip.contains(measure), "{tooltip}");
        }
    }

    #[test]
    fn price_is_told_no_finer_than_it_is_known() {
        let m = 60_000;
        for (from, wanted) in [((5_000, 20_000), "1 min"), ((3 * m, 8 * m), "3–8 min"), ((14 * m, 26 * m), "15–25 min"), ((40 * m, 125 * m), "40 min–2 h"), ((62 * m, 155 * m), "1–2,5 h")] {
            assert_eq!(time(from), wanted, "{from:?}");
        }
        for (from, wanted) in [((0.2, 0.6), "under 1 %"), ((0.4, 2.6), "1–3 %"), ((4.1, 4.4), "4 %")] { assert_eq!(share(from), wanted); }
    }
}
