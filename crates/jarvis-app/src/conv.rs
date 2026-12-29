//! The conversation: a transcript under a day rail, and the composer at the bottom.
//! Used for the talk with Anton on the home page and for each team's conversation.

use crate::app::JarvisApp;
use crate::language::Words;
use crate::motion;
use crate::reviewed_png::Selection as Crop;
use crate::theme::{self, *};
use egui::{vec2, CornerRadius, Margin, RichText, Sense, Stroke};
use jarvis_core::model::*;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

/// Runs `add` in a centred reading column (at most `COLUMN_W` wide) over the full height left.
pub fn column<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    let w = COLUMN_W.min((full.width() - 2.0 * S4).max(200.0));
    let left = full.center().x - w / 2.0;
    let rect = egui::Rect::from_min_max(egui::pos2(left.round(), full.top()), egui::pos2((left + w).round(), full.bottom()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        ui.set_max_width(rect.width());
        add(ui)
    })
    .inner
}

/// A distinct scroll area per jump keeps old scroll positions out of the live chat.
pub fn history_page(app: &mut JarvisApp, ui: &mut egui::Ui, team: &str) -> Option<std::sync::Arc<Vec<Message>>> {
    crate::memory_map::source::poll(app, team);
    let page = app.reading.page(team)?;
    let words = crate::language::Words::new(&app.prefs.ui_language);
    if ui.vertical_centered(|ui| ui.add(quiet(words.text("Latest message")))).inner.clicked() {
        app.reading.latest();
        return None;
    }
    Some(page)
}

fn older_id() -> egui::Id {
    egui::Id::unique("older-messages")
}

/// Tells the transcript that the database can hold messages before the ones it gets.
pub(crate) fn offer_older(ctx: &egui::Context, more: bool) {
    ctx.data_mut(|d| d.insert_temp(older_id(), more));
}

/// Whether the owner asked for them.
pub(crate) fn take_older(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(older_id().with("asked"))).is_some()
}

/// How tall the composer under a transcript was last frame, so the transcript can leave it room.
pub fn reserved(ui: &egui::Ui, key: &str) -> f32 {
    ui.ctx().data(|d| d.get_temp::<f32>(egui::Id::unique(("composer-h", key)))).unwrap_or(132.0)
}

/// Draws the composer area and remembers its height for `reserved`.
pub fn reserve<R>(ui: &mut egui::Ui, key: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let top = ui.cursor().top();
    let r = add(ui);
    let h = ui.min_rect().bottom() - top;
    let id = egui::Id::unique(("composer-h", key));
    let old = ui.ctx().data(|d| d.get_temp::<f32>(id)).unwrap_or(132.0);
    if (old - h).abs() > 0.5 {
        ui.ctx().data_mut(|d| d.insert_temp(id, h));
        ui.ctx().request_repaint();
    }
    r
}

/// "Idag · tisdag 16 december" with a hairline and the week number in the margin.
pub fn day_rail(ui: &mut egui::Ui, ms: i64) {
    let (label, week) = theme::day_rail(ms);
    ui.add_space(S3);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    let p = ui.painter();
    let g = p.layout_no_wrap(label, egui::FontId::proportional(12.0), pal().ink3);
    let wk = p.layout_no_wrap(week, egui::FontId::proportional(12.0), pal().ink3);
    let y = rect.center().y;
    let lw = g.size().x;
    let ww = wk.size().x;
    p.galley(egui::pos2(rect.left(), y - g.size().y / 2.0), g, pal().ink3);
    p.galley(egui::pos2(rect.right() - ww, y - wk.size().y / 2.0), wk, pal().ink3);
    let a = rect.left() + lw + 12.0;
    let b = rect.right() - ww - 12.0;
    if b > a {
        p.hline(a..=b, y, Stroke::new(1.0, pal().rule));
    }
    ui.add_space(S2);
}

/// Who wrote a message, as the owner should read it.
pub fn speaker(m: &Message, lead_name: &str) -> String {
    speaker_name(&m.from, lead_name, "Du").to_owned()
}

pub(crate) fn speaker_name<'a>(from: &'a str, lead: &'a str, you: &'a str) -> &'a str {
    match from {
        USER => you,
        "lead" => lead,
        jarvis_core::level0::SENDER => "Anton",
        jarvis_core::assistant::DISCORD => "Discord",
        jarvis_core::delegation::REQUEST => crate::language::tr("Huvudchatt"),
        name => name,
    }
}

fn names_id() -> egui::Id {
    egui::Id::unique("agent-names")
}

/// The agents that exist now, for the answers drawn in this frame.
pub(crate) fn set_agent_names(ctx: &egui::Context, names: &Arc<HashSet<String>>) {
    ctx.data_mut(|d| d.insert_temp(names_id(), names.clone()));
}

fn agent_names(ctx: &egui::Context) -> Arc<HashSet<String>> {
    ctx.data(|d| d.get_temp(names_id())).unwrap_or_default()
}

/// Makes "team/member" paths in an instant answer read like Swedish:
/// "demoatlas/tester: Bygger" becomes "tester i demoatlas: Bygger".
/// Only for agents that exist, so "CI/CD" and "och/eller" stay as written.
pub fn humanize_answer(text: &str, agents: &HashSet<String>) -> String {
    let mut out = String::with_capacity(text.len());
    for part in text.split_inclusive(|c: char| c.is_whitespace()) {
        let word = part.trim_end();
        out.push_str(&humanize_word(word, agents));
        out.push_str(&part[word.len()..]);
    }
    out
}

fn humanize_word(word: &str, agents: &HashSet<String>) -> String {
    if word.is_empty() {
        return String::new();
    }
    let lead_len: usize = word.chars().take_while(|c| !c.is_alphanumeric()).map(char::len_utf8).sum();
    let tail_len: usize = word.chars().rev().take_while(|c| !c.is_alphanumeric()).map(char::len_utf8).sum();
    if lead_len + tail_len >= word.len() {
        return word.to_string();
    }
    let lead = &word[..lead_len];
    let core = &word[lead_len..word.len() - tail_len];
    let tail = &word[word.len() - tail_len..];
    match core.split_once('/') {
        Some((team, member)) if agents.contains(&core.to_lowercase()) => format!("{lead}{member} i {team}{tail}"),
        _ => word.to_string(),
    }
}

#[derive(Clone)]
struct Selection {
    message: Message,
    quote: String,
    saved: Option<String>,
}

pub(crate) fn set_delivery_pending(ctx: &egui::Context, key: &str, pending: bool) {
    let id = egui::Id::unique(("composer", key)).with("sending");
    ctx.data_mut(|d| {
        if pending { d.insert_temp(id, true); } else { d.remove::<bool>(id); }
    });
}

pub(crate) fn clear_selection(ctx: &egui::Context, key: &str) {
    let id = egui::Id::unique(("composer", key)).with("selection");
    ctx.data_mut(|d| {
        d.remove::<Selection>(id);
        d.remove::<bool>(id.with("new"));
    });
}

/// The unsent draft that waits while an earlier message is edited.
pub(crate) fn draft_behind_edit(ctx: &egui::Context, key: &str) -> Option<String> {
    let id = egui::Id::unique(("composer", key)).with("selection");
    ctx.data(|d| d.get_temp::<Selection>(id)).and_then(|selection| selection.saved)
}

/// Changes the draft that waits while an earlier message is edited. False when none is.
pub(crate) fn change_behind_edit(ctx: &egui::Context, key: &str, change: impl FnOnce(&mut String)) -> bool {
    let id = egui::Id::unique(("composer", key)).with("selection");
    ctx.data_mut(|d| {
        let Some(mut selection) = d.get_temp::<Selection>(id) else { return false };
        let Some(saved) = &mut selection.saved else { return false };
        change(saved);
        d.insert_temp(id, selection);
        true
    })
}

/// What the reply being written answers.
pub(crate) fn reply_quote(ctx: &egui::Context, key: &str) -> Option<String> {
    let id = egui::Id::unique(("composer", key)).with("selection");
    ctx.data(|d| d.get_temp::<Selection>(id)).filter(|selection| selection.message.from != USER).map(|selection| selection.quote)
}

/// The quote is all that a reply needs. The message itself can be gone after a restart.
pub(crate) fn restore_reply(ctx: &egui::Context, key: &str, quote: String) {
    let message = Message {
        id: String::new(), team_id: String::new(), from: String::new(), to: USER.into(), text: String::new(), created_at: 0,
    };
    let id = egui::Id::unique(("composer", key)).with("selection");
    ctx.data_mut(|d| d.insert_temp(id, Selection { message, quote, saved: None }));
}

/// An acknowledgement belongs to one edit, even if the user has left the chat.
pub(crate) fn confirm_edit(
    ctx: &egui::Context,
    key: &str,
    message_id: &str,
    submitted: &str,
    draft: &mut String,
) {
    let id = egui::Id::unique(("composer", key)).with("selection");
    ctx.data_mut(|d| {
        let Some(mut selection) = d.get_temp::<Selection>(id) else { return };
        if selection.message.id != message_id || selection.saved.is_none() {
            return;
        }
        if draft.as_str() == submitted {
            if let Some(saved) = selection.saved {
                *draft = saved;
            }
            d.remove::<Selection>(id);
        } else {
            // More typing belongs to the same edit. The next optimistic write
            // must compare against the text just confirmed by the store.
            selection.message.text = submitted.trim().to_owned();
            d.insert_temp(id, selection);
        }
    });
}

fn select_message(ui: &mut egui::Ui, key: &str, m: &Message, name: &str, words: Words) {
    let edit = m.from == USER;
    let label = if edit { words.text("Edit") } else { words.text("Reply") };
    let button = egui::Button::new(RichText::new(label).size(12.).color(pal().ink2)).frame(false);
    let sending = ui.data(|d| d.get_temp::<bool>(egui::Id::unique(("composer", key)).with("sending")).unwrap_or(false));
    // An unfinished answer can be copied, but there is no message to reply to.
    let finished = crate::stream::mark(ui, &m.id).is_none();
    if finished && ui.add_enabled(!sending, button).clicked() {
        let id = egui::Id::unique(("composer",key)).with("selection");
        let body = jarvis_core::quick::strip_marker(&m.text).unwrap_or(&m.text);
        let sample: String = jarvis_core::threads::links::plain(body).split_whitespace().collect::<Vec<_>>().join(" ").chars().take(140).collect();
        ui.data_mut(|d| {
            let saved = d.get_temp::<Selection>(id).and_then(|s| s.saved);
            d.insert_temp(id, Selection { message:m.clone(),quote:format!("{name}: {sample}"),saved });
            d.insert_temp(id.with("new"),true);
        });
    }
    crate::answer::copy_button(ui, words.text("Copy"), || jarvis_core::quick::strip_marker(&m.text).unwrap_or(&m.text).to_owned());
}

const PAGE: usize = 32;
const ARRIVAL_SECONDS: f64 = 0.38;

#[derive(Clone, Default)]
struct Arrivals {
    tail: Option<String>,
    active: std::collections::HashMap<String, f64>,
}

impl Arrivals {
    // All animation times belong to the conversation. Older history and
    // expired messages should never occupy a permanent slot in egui.
    fn progress(&mut self, messages: &[&Message], now: f64, still: bool) -> Vec<f32> {
        let Some(last) = messages.last() else { return Vec::new() };
        let recent = &messages[messages.len().saturating_sub(PAGE)..];
        if still {
            self.active.clear();
        } else {
            self.active.retain(|_, start| now - *start < ARRIVAL_SECONDS);
        }
        if self.tail.as_ref() != Some(&last.id) {
            if !still {
                // A text that never became a message can have been the last one. Then nothing is known to be new.
                let first = self.tail.as_ref().map_or(messages.len() - 1, |id|
                    messages.iter().rposition(|msg| msg.id == *id).map_or(messages.len(), |i| i + 1));
                for (i, msg) in messages[first..].iter().enumerate().rev().take(PAGE) {
                    self.active.insert(msg.id.clone(), now + i.min(3) as f64 * 0.045);
                }
                if self.active.len() > PAGE {
                    self.active.retain(|id, _| recent.iter().any(|m| &m.id == id));
                }
            }
            self.tail = Some(last.id.clone());
        }
        if self.active.is_empty() {
            return Vec::new();
        }
        recent.iter().map(|m| {
            self.active.get(&m.id).map_or(1., |start| {
                motion::ease_out(((now - start) / ARRIVAL_SECONDS).clamp(0., 1.) as f32)
            })
        }).collect()
    }
}

/// Where the previous reply started within the rolling history window.
#[derive(Clone, Default)]
struct LiveTail {
    message: String,
    bytes: usize,
    top: f32,
}

#[derive(Clone, Default)]
struct FollowMotion {
    end: f32,
    distance: f32,
    started: f64,
}

/// Give search results, channels and the live conversation separate scroll and
/// layout state. Only programmatic offsets need an instant correction. Manual
/// wheel and touch input still use egui's normal scrolling physics.
/// Returns whether the viewport is following the end, including during an arrival.
pub(crate) fn transcript_scroll(
    ui: &mut egui::Ui,
    scope: impl egui::AsIdSalt,
    scroll: egui::ScrollArea,
    show: impl FnOnce(&mut egui::Ui),
) -> bool {
    ui.push_id(scope, |ui| {
        let id = ui.scope_id().with("live-follow");
        let mut follow = ui.data_mut(|d| d.remove_temp::<FollowMotion>(id)).unwrap_or_default();
        let now = ui.input(|i| i.time);
        let reduced = motion::reduced();
        let elapsed = (now - follow.started) as f32 / motion::BASE;
        let mut remaining = if reduced { 0. } else { follow.distance * (1. - motion::ease_out(elapsed)) };
        let scroll = if remaining > 0.5 {
            scroll.vertical_scroll_offset((follow.end - remaining).max(0.))
        } else {
            scroll
        };
        let out = scroll
            .animated(false)
            // Long answers are read by scrolling, so a chat moves further than other pages.
            .wheel_scroll_multiplier(vec2(1., 1.6))
            .show_viewport(ui, |ui, viewport| {
                show(ui);
                (ui.scope_id().with("live-tail"), viewport.top())
            });
        let (tail_id, offset) = out.inner;
        let end = (out.content_size.y - out.inner_rect.height()).max(0.);
        let shift = ui.data_mut(|d| d.remove_temp::<f32>(tail_id.with("shift")));
        // Native sticky scrolling still owns the destination. A wheel, drag or
        // explicit scroll-away cancels our interpolation immediately.
        if out.state.clamped_offset().y < end - 0.5 {
            ui.data_mut(|d| d.remove::<LiveTail>(tail_id));
            return false;
        }
        if let Some(delta) = shift.filter(|dy| dy.abs() > 0.5 || (end - follow.end).abs() > 0.5) {
            // Restore the old row's screen position first. A retired row can
            // be much taller than the incoming one. Never show that bad pass.
            let start = if reduced { end } else { (offset + delta).clamp(0., end) };
            remaining = end - start;
            follow.started = now;
            follow.distance = remaining;
            if (start - offset).abs() > 0.5 {
                ui.ctx().request_discard("Keep the previous reply still at arrival");
            }
        }
        if remaining > 0.5 {
            follow.end = end;
            ui.data_mut(|d| d.insert_temp(id, follow));
        }
        true
    }).inner
}

#[derive(Clone, Default)]
struct ReadingAnchor {
    message: String,
    // Relative to the content, so actual scrolling never counts as a layout change.
    top: f32,
}

#[cfg(test)]
mod reading_position {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};

    pub(super) fn row(index: usize) -> Message {
        Message {
            id: format!("row-{index}"),
            team_id: jarvis_core::assistant::ID.into(),
            from: "lead".into(),
            to: USER.into(),
            text: format!("Reading {index}"),
            created_at: 1_700_000_000_000,
        }
    }

    pub(super) fn history() -> Harness<'static, Vec<Message>> {
        fn show(ui: &mut egui::Ui, rows: &mut Vec<Message>) {
            let scroll = egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .stick_to_bottom(true);
            transcript_scroll(ui, "home", scroll, |ui| {
                let messages = rows.iter().collect::<Vec<_>>();
                transcript(ui, &messages, "Anton", "home", Words::new("en"), &Default::default());
                ui.add_space(S3);
            });
        }
        let mut h = Harness::builder()
            .with_size(vec2(720., 480.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(show, (0..96).map(row).collect());
        h.run_steps(45);
        h
    }

    fn check_position(h: &mut Harness<'static, Vec<Message>>, label: &str, before: f32) {
        let mut peak = 0.0_f32;
        for _ in 0..40 {
            h.step();
            peak = peak.max((h.get_by_label(label).rect().top() - before).abs());
        }
        let after = h.get_by_label(label).rect().top();
        eprintln!("{label} y: {before} -> {after}, largest movement over 40 steps: {peak}");
        assert!(peak <= 1.0, "jumped to a different part of the chat");
    }

    #[test]
    fn loading_earlier_keeps_the_first_visible_row_in_place() {
        let mut h = history();
        h.get_by_label("Show earlier messages").scroll_to_me();
        h.run_steps(40);
        let before = h.get_by_label("Reading 64").rect().top();
        assert!((0.0..450.0).contains(&before), "expected a visible boundary, y={before}");
        h.get_by_label("Show earlier messages").click();
        check_position(&mut h, "Reading 64", before);
        assert!(h.query_by_label("Reading 32").is_some());

        h.get_by_label("Show earlier messages").scroll_to_me();
        h.run_steps(40);
        let before = h.get_by_label("Reading 32").rect().top();
        h.get_by_label("Show earlier messages").click();
        check_position(&mut h, "Reading 32", before);
        assert!(h.query_by_label("Reading 0").is_some());
        assert!(h.query_by_label("Show earlier messages").is_none());
    }

    /// All 96 rows loaded, with rows of different heights.
    fn whole_history() -> Harness<'static, Vec<Message>> {
        let mut h = history();
        for (n, row) in h.state_mut().iter_mut().enumerate() {
            row.text.push_str(&"\nOne more line".repeat(n % 5));
        }
        for _ in 0..2 {
            h.get_by_label("Show earlier messages").scroll_to_me();
            h.run_steps(40);
            h.get_by_label("Show earlier messages").click();
            h.run_steps(4);
        }
        h
    }

    #[test]
    fn a_long_history_only_lays_out_the_rows_in_view() {
        let mut h = whole_history();
        assert!(h.query_by_label("Reading 0").is_some());
        assert!(h.query_by_label("Reading 95").is_some(), "a screen reader lost the latest message");
        LAID_OUT.set(0);
        h.step();
        let drawn = LAID_OUT.get();
        eprintln!("96 rows loaded, {drawn} laid out in one frame");
        assert!(drawn > 0 && drawn < 32, "laid out {drawn} rows for a view with room for a few");
    }

    /// Answers of 100 KB, with words at the beginning and the end that show where they are.
    fn long_answers(count: usize) -> Vec<Message> {
        (0..count).map(|n| {
            let part = format!("Some words about step {n}. ").repeat(20) + "\n\n- A point\n\n";
            Message { text: format!("Start {n}\n\n{}End {n}", part.repeat(99_900 / part.len())), ..row(n) }
        }).collect()
    }

    /// Uses up almost all of what one frame may lay out, and is only a few lines high.
    fn costly() -> String {
        format!("```\n{}\n```\n", "x".repeat(BUDGET - 5_000))
    }

    fn chat(ui: &mut egui::Ui, rows: &mut Vec<Message>) {
        let scroll = egui::ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(true);
        transcript_scroll(ui, "home", scroll, |ui| {
            transcript(ui, &rows.iter().collect::<Vec<_>>(), "Anton", "home", Words::new("en"), &Default::default());
            ui.add_space(S3);
        });
    }

    fn open(rows: Vec<Message>) -> Harness<'static, Vec<Message>> {
        Harness::builder().with_size(vec2(720., 480.)).with_context_setup(crate::theme::install).build_ui_state(chat, rows)
    }

    /// Where this text is painted now.
    fn painted<S>(h: &Harness<'static, S>, text: &str) -> Option<f32> {
        h.output().shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == text => Some(t.pos.y),
            _ => None,
        })
    }

    #[test]
    fn a_chat_with_very_long_answers_opens_without_laying_out_all_of_them() {
        use crate::answer::LETTERS;
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut rows = long_answers(32);
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(720., 480.))), ..Default::default() };
        LETTERS.set(0);
        ctx.run_ui(input, |ui| chat(ui, &mut rows)).textures_delta.clear();
        let first = LETTERS.get();
        assert!(first > 0 && first <= BUDGET, "{first} letters were laid out in the first frame");

        let mut h = open(rows);
        h.run_steps(20);
        let end = painted(&h, "End 31").expect("the end of the chat is not shown");
        assert!((0. ..480.).contains(&end), "the chat did not open at its end: {end}");
        LETTERS.set(0);
        h.step();
        assert!(LETTERS.get() < 20_000, "a chat at rest laid out {} letters", LETTERS.get());
    }

    #[test]
    fn scrolling_up_into_a_guessed_answer_does_not_move_what_is_being_read() {
        let mut rows = long_answers(6);
        let lines: String = (0..30).map(|n| format!("Line {n}\n\n")).collect();
        rows.push(Message { text: format!("Start 6\n\n{}{lines}", costly()), ..row(6) });
        let mut h = open(rows);
        h.run_steps(20);
        let (mut last, mut reached) = (None::<f32>, false);
        for _ in 0..60 {
            h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(360., 240.)));
            h.input_mut().events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point, delta: vec2(0., 40.), phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE,
            });
            for _ in 0..12 {
                h.step();
                let now = painted(&h, "Start 6");
                if let (Some(last), Some(now)) = (last, now) {
                    // The wheel moves the text down a little in each frame. A wrong guess moves it by thousands.
                    assert!(now >= last - 1. && now - last <= 120., "the text jumped from {last} to {now}");
                }
                last = now;
                reached |= painted(&h, "End 5").zip(now).is_some_and(|(end, now)| end > 0. && end < now);
            }
            if reached { break; }
        }
        assert!(reached, "never came to the answer above");
    }

    #[test]
    fn a_message_that_was_searched_for_stays_where_it_is_shown_first() {
        let mut rows = long_answers(6);
        rows.push(Message { text: costly(), ..row(6) });
        rows.push(Message { text: "The answer that was searched for".into(), ..row(7) });
        // The answer above is in view, but too long for the first frame.
        let mut h = open(rows);
        h.run_steps(2);
        let found = painted(&h, "The answer that was searched for").expect("the message is not shown");
        assert!((0. ..480.).contains(&found), "jumped past the message: {found}");
        for _ in 0..40 {
            h.step();
            let now = painted(&h, "The answer that was searched for").expect("the message went away");
            assert!((now - found).abs() <= 1., "the message moved from {found} to {now}");
        }
        assert!(painted(&h, "End 5").is_some_and(|y| y > -NEAR && y < found), "the answer above it is not shown");
    }

    #[test]
    fn earlier_long_answers_open_above_what_is_being_read() {
        let mut rows = long_answers(8);
        rows.extend((8..8 + PAGE).map(row));
        let mut h = open(rows);
        h.run_steps(45);
        h.get_by_label("Show earlier messages").scroll_to_me();
        h.run_steps(40);
        let before = h.get_by_label("Reading 8").rect().top();
        crate::answer::LETTERS.set(0);
        h.get_by_label("Show earlier messages").click();
        check_position(&mut h, "Reading 8", before);
        assert!(crate::answer::LETTERS.get() <= 3 * BUDGET, "{} letters were laid out", crate::answer::LETTERS.get());
    }

    #[test]
    fn what_is_in_view_stays_there_while_the_window_changes_its_width() {
        let words = ("Some words that are read. ".repeat(20) + "\n\n").repeat(24);
        // The short ones have the same height at every width, so what comes after them can stay.
        let mut h = open((0..PAGE).map(|n| match n {
            20..=24 => row(n),
            _ => Message { text: format!("Start {n}\n\n{words}"), ..row(n) },
        }).collect());
        h.run_steps(45);
        for _ in 0..3 {
            h.get_by_label_contains("Start 25").scroll_to_me();
            h.run_steps(40);
        }
        assert!(painted(&h, "Start 25").is_some_and(|y| (100. ..400.).contains(&y)), "scrolled to the wrong place");
        // There is more text above than one frame lays out, and no height is right any more.
        for width in [700., 680., 660.] {
            h.set_size(vec2(width, 480.));
            h.step();
            assert!(painted(&h, "Start 25").is_some_and(|y| (0. ..480.).contains(&y)), "blank at the width {width}");
        }
    }

    #[test]
    fn an_empty_space_that_gets_its_text_does_not_move_what_is_being_read() {
        struct Chat {
            rows: Vec<Message>,
            /// How far down the view is, and where it goes in the next frame.
            at: f32,
            to: Option<f32>,
            passes: Vec<String>,
        }
        /// What is needed to understand a failure: the last passes, and what is painted where.
        fn told(h: &Harness<'static, Chat>) -> String {
            let passes = &h.state().passes;
            let texts: Vec<_> = h.output().shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(format!("{:.0} {:?}", t.pos.y, t.galley.text().chars().take(24).collect::<String>())),
                _ => None,
            }).collect();
            format!("\n{}\npainted: {}", passes[passes.len().saturating_sub(6)..].join("\n"), texts.join(", "))
        }
        let mut rows = long_answers(3);
        // Its guess is far too high. When it is measured, the answer above it comes into view.
        rows[1].text = costly();
        let mut h = Harness::builder().with_size(vec2(720., 480.)).with_context_setup(crate::theme::install).build_ui_state(|ui, chat: &mut Chat| {
            let to = chat.to.take();
            // A chat that sticks to its end goes back there when only the offset is set. The wheel
            // lets go of the end, so this has to do that too.
            let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(to.is_none());
            if let Some(to) = to { scroll = scroll.vertical_scroll_offset(to); }
            transcript_scroll(ui, "home", scroll, |ui| {
                chat.at = ui.clip_rect().top() - ui.cursor().top();
                let id = ui.scope_id().with(("history", &chat.rows[0].team_id, "Anton")).with("heights");
                transcript(ui, &chat.rows.iter().collect::<Vec<_>>(), "Anton", "home", Words::new("en"), &Default::default());
                let mut heights: Vec<_> = ui.data(|d| d.get_temp::<Heights>(id)).unwrap_or_default().values()
                    .map(|height| format!("{:.0} {}", height.points, if height.known { "known" } else { "guess" })).collect();
                heights.sort();
                chat.passes.push(format!("pass {} at {:.0}, asked for {to:?}, heights: {}", ui.ctx().current_pass_index(), chat.at, heights.join(", ")));
            });
        }, Chat { rows, at: 0., to: None, passes: Vec::new() });
        h.run_steps(20);
        // First into the last answer, and then to its beginning with a piece of what is above.
        let end = h.state().at;
        h.state_mut().to = Some(end - 5_000.);
        h.run_steps(5);
        assert!((h.state().at - end + 5_000.).abs() < 5., "did not stay in the last answer, the end is {end}: {}", told(&h));
        let start = h.state().at + h.get_by_label("Start 2").rect().top() - 420.;
        h.state_mut().to = Some(start);
        h.step();
        let before = painted(&h, "Start 2").unwrap_or_else(|| panic!("the beginning of the answer is not shown: {}", told(&h)));
        assert!((0. ..480.).contains(&before), "scrolled to the wrong place, {before}: {}", told(&h));
        assert!(painted(&h, "End 0").is_none(), "the first answer has its text already, so this shows nothing: {}", told(&h));
        for _ in 0..10 {
            h.step();
            let now = painted(&h, "Start 2").unwrap_or_else(|| panic!("the answer went away from {before}: {}", told(&h)));
            assert!((now - before).abs() <= 1., "the answer moved from {before} to {now}: {}", told(&h));
        }
        assert!(painted(&h, "End 0").is_some_and(|y| y > 0. && y < before), "the first answer never was in view: {}", told(&h));
    }

    #[test]
    fn a_long_answer_is_shown_also_while_another_one_is_written() {
        let text = |n: usize, length: usize| {
            let part = format!("Words in answer {n}. ").repeat(20) + "\n\n";
            part.repeat(length / part.len())
        };
        let rows = vec![Message { text: text(0, 150_000), ..row(0) }, Message { text: text(1, 60_000), ..row(1) }];
        let mut h = Harness::builder().with_size(vec2(720., 480.)).with_context_setup(crate::theme::install).build_ui_state(|ui, rows: &mut Vec<Message>| {
            crate::stream::mark_as(ui, "row-1", jarvis_core::stream::State::Writing);
            chat(ui, rows);
        }, rows);
        h.run_steps(20);
        h.get_by_label_contains("Words in answer 0.").scroll_to_me();
        h.run_steps(40);
        let shown = h.output().shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().starts_with("Words in answer 0.")));
        assert!(shown, "the older answer is an empty space");
    }

    #[test]
    fn rows_keep_their_place_when_they_are_drawn_again() {
        let mut h = whole_history();
        let place = |h: &Harness<'static, Vec<Message>>, n: usize| {
            let label = h.state()[n].text.clone();
            h.get_by_label(&label).rect().top() - h.get_by_label("Reading 0").rect().top()
        };
        let apart = place(&h, 90) - place(&h, 50);
        let label = h.state()[70].text.clone();
        h.get_by_label(&label).scroll_to_me();
        h.run_steps(40);
        assert!((h.get_by_label(&label).rect().center().y - 240.).abs() < 120., "scrolled to the wrong place");
        assert!((place(&h, 90) - place(&h, 50) - apart).abs() <= 1., "the history changed its length");
    }

    #[test]
    fn oldest_on_screen_is_still_available_after_three_new_replies() {
        let mut h = history();
        h.get_by_label("Show earlier messages").scroll_to_me();
        h.run_steps(40);
        let before = h.get_by_label("Reading 64").rect().top();
        h.state_mut().extend((96..99).map(row));
        check_position(&mut h, "Reading 64", before);
    }

    #[test]
    fn transcript_formats_only_local_day_boundaries() {
        let mut h = history();
        // The first two dates are both Sunday 15 January, six years apart.
        let dates = [1_484_481_600_000, 1_673_784_000_000, 1_673_956_800_000];
        assert_ne!(theme::day_rail(dates[0]), theme::day_rail(dates[1]));
        for (page, ms) in h.state_mut().chunks_mut(PAGE).zip(dates) {
            for row in page {
                row.created_at = ms;
            }
        }
        for _ in 0..2 {
            h.get_by_label("Show earlier messages").scroll_to_me();
            h.run_steps(40);
            h.get_by_label("Show earlier messages").click();
            h.run_steps(4);
        }
        assert!(h.query_by_label("Reading 0").is_some());
        let mut timings = Vec::new();
        let mut formats = 0;
        for _ in 0..40 {
            theme::DAY_LABELS.set(0);
            let started = std::time::Instant::now();
            h.step();
            timings.push(started.elapsed().as_micros());
            formats = formats.max(theme::DAY_LABELS.get());
        }
        timings.sort_unstable();
        let top = |n: usize| h.get_by_label(&format!("Reading {n}")).rect().top();
        let ordinary = top(31) - top(30);
        let repeated = top(32) - top(31);
        let distinct = top(64) - top(63);
        eprintln!(
            "96 rows across three dates: {formats} date labels/frame, row gaps {ordinary}/{repeated}/{distinct} pt, p50 {} µs, p95 {} µs",
            timings[19], timings[37]
        );
        assert!(repeated > ordinary && (repeated - distinct).abs() <= 1.,
            "separate dates with matching labels still need a rail");
        assert_eq!(formats, 3, "format only the local day boundaries");
    }

    #[test]
    fn editing_above_the_viewport_preserves_the_visible_position() {
        let mut h = history();
        h.get_by_label("Reading 74").scroll_to_me();
        h.run_steps(40);
        let before = h.get_by_label("Reading 74").rect().top();
        h.state_mut()[65].text = "An edited message with\nseveral additional\nlines".into();
        check_position(&mut h, "Reading 74", before);
    }

    #[test]
    fn incoming_rows_do_not_move_a_reader_or_disable_live_following() {
        let mut h = history();
        h.get_by_label("Reading 74").scroll_to_me();
        h.run_steps(40);
        let before = h.get_by_label("Reading 74").rect().top();
        assert!((0.0..450.0).contains(&before), "expected a visible row, y={before}");
        h.state_mut().extend((96..99).map(row));
        check_position(&mut h, "Reading 74", before);
        assert!(h.get_by_label("Reading 98").rect().top() > 480.);

        let mut live = history();
        live.state_mut().extend((96..99).map(row));
        live.run_steps(40);
        let latest = live.get_by_label("Reading 98").rect();
        assert!(latest.top() > 0. && latest.bottom() <= 480., "lost live following: {latest:?}");
    }
}

#[cfg(test)]
#[test]
fn wheel_interrupts_live_follow_before_the_next_batch() {
    use egui_kittest::{kittest::Queryable, Harness};
    use reading_position::{history, row};

    let mut h = history();
    let step = |h: &mut Harness<'_, Vec<Message>>, frame: u32| {
        h.input_mut().time = Some(10. + f64::from(frame) / 120.);
        h.step();
    };
    h.state_mut().push(row(96));
    for frame in 0..5 {
        step(&mut h, frame);
    }
    let before = h.get_by_label("Reading 93").rect();
    h.input_mut().events.push(egui::Event::PointerMoved(before.center()));
    step(&mut h, 5);
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0., 64.),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    for frame in 6..80 {
        step(&mut h, frame);
    }
    let reading = h.get_by_label("Reading 93").rect().top();
    assert!(reading > before.top() + 70., "live follow swallowed the wheel movement");
    h.state_mut().extend((97..100).map(row));
    let mut peak = 0_f32;
    for frame in 80..144 {
        step(&mut h, frame);
        peak = peak.max((h.get_by_label("Reading 93").rect().top() - reading).abs());
    }
    eprintln!("Wheel during arrival: travel {}, next batch peak {peak}", reading - before.top());
    assert!(peak <= 1., "the next burst pulled the reader back to the bottom");
    assert!(h.get_by_label("Reading 99").rect().top() > 480.);
}

#[cfg(test)]
thread_local! {
    static LAID_OUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Rows this close to the view are drawn, so the keyboard can move into them.
pub(crate) const NEAR: f32 = 200.;
/// The most text that rows without a known height may add to one frame. Laying out all of the
/// latest answers at once can stop the window for a moment when they are very long.
const BUDGET: usize = 200_000;

/// How high a row is. Until it has been laid out, that is only a guess.
#[derive(Clone, Copy)]
struct Height { points: f32, known: bool }

type Heights = std::collections::HashMap<u64, Height>;

/// Reading text is 16 points high and has lines of 26. The name above it and the air take the rest.
fn guess(text: &str, width: f32) -> f32 {
    let line = (width / 7.2).max(1.);
    40. + 26. * text.split('\n').map(|part| (part.len() as f32 / line).ceil()).sum::<f32>()
}

/// Decides which rows without a height are laid out now although they can be out of view: first
/// those that fill the view from the row `from`, which begins `hidden` points above it, then
/// those over them, and then the rest. The others get a guess until they come near the view.
/// Returns how much text is laid out, and whether a row got a guess.
fn plan(msgs: &[&Message], rows: &[u64], (from, hidden): (usize, f32), view: egui::Vec2, heights: &mut Heights) -> (usize, bool) {
    let points = |index: usize, heights: &Heights| heights.get(&rows[index]).map_or_else(|| guess(&msgs[index].text, view.x), |height| height.points);
    let (mut end, mut below) = (from, -hidden);
    while end < msgs.len() && below < view.y {
        below += points(end, heights);
        end += 1;
    }
    let (mut spent, mut filled, mut full) = (0, -hidden, false);
    for index in (from..end).chain((0..from).rev()).chain(end..msgs.len()) {
        let points = points(index, heights);
        if !heights.contains_key(&rows[index]) {
            let length = msgs[index].text.len();
            full |= spent + length > BUDGET && filled >= view.y;
            if full {
                heights.insert(rows[index], Height { points, known: false });
            } else {
                spent += length;
            }
        }
        filled += points;
    }
    (spent, full)
}

/// What a selection has passed: from a place in one message to a place in another, counted from
/// the top of the message, because messages move. At another width all of both counts.
#[derive(Clone, Default)]
struct Held {
    ends: [(String, f32); 2],
    width: f32,
}

type Ends = [(usize, f32); 2];

fn held(ui: &egui::Ui, id: egui::Id, msgs: &[&Message], width: f32) -> Option<Ends> {
    let held = ui.data_mut(|d| d.remove_temp::<Held>(id))?;
    let place = |(message, at): &(String, f32), all: f32| {
        let index = msgs.iter().position(|m| m.id == *message)?;
        Some((index, if held.width == width { *at } else { all }))
    };
    Some([place(&held.ends[0], f32::NEG_INFINITY)?, place(&held.ends[1], f32::INFINITY)?])
}

/// Selected text must be drawn, so a selection keeps all it has passed. Its ends only move while
/// a button is down, and are in view then.
fn hold(ui: &egui::Ui, id: egui::Id, msgs: &[&Message], width: f32, held: Option<Ends>, seen: Option<Ends>) {
    let (down, up, begins) = ui.input(|i| {
        (i.pointer.any_down(), i.pointer.any_released(), i.pointer.primary_pressed() && !i.modifiers.shift)
    });
    if !down && !crate::answer::selecting(ui.ctx()) { return; }
    let ends = match (held, seen) {
        (Some(held), _) if !down && !up => held,
        (Some([first, last]), Some([top, bottom])) if !begins =>
            [if top < first { top } else { first }, if bottom > last { bottom } else { last }],
        (_, Some(seen)) => seen,
        (Some(held), None) => held,
        (None, None) => return,
    };
    let ends = ends.map(|(index, at)| (msgs[index].id.clone(), at));
    ui.data_mut(|d| d.insert_temp(id, Held { ends, width }));
}

/// The part of this row that a selection has passed.
fn passed(held: Option<Ends>, index: usize, top: f32) -> Option<egui::Rangef> {
    let [first, last] = held.filter(|[first, last]| (first.0..=last.0).contains(&index))?;
    Some(egui::Rangef::new(
        if index == first.0 { top + first.1 } else { f32::NEG_INFINITY },
        if index == last.0 { top + last.1 } else { f32::INFINITY },
    ))
}

/// The transcript: one block per message, a day rail where the day changes.
/// `lead_name` is what the lead is called here ("Anton" on the home page).
/// Return true only if the end of the latest reply to the owner is in view.
pub fn transcript(ui: &mut egui::Ui, msgs: &[&Message], lead_name: &str, composer_key: &str, words: Words, cards: &crate::cards::Cards) -> bool {
    let more = ui.data_mut(|d| d.remove_temp::<bool>(older_id())).unwrap_or_default();
    // Lay out a bounded window even when a long conversation updates many times a second.
    let Some(last) = msgs.last() else { return false };
    let key = ui.scope_id().with(("history", &last.team_id, lead_name));
    let anchor_id = key.with("reading");
    let tail_id = ui.scope_id().with("live-tail");
    let (count, previous, live) = ui.data_mut(|d| {
        let live = d.remove_temp::<LiveTail>(tail_id);
        let previous = d.remove_temp::<ReadingAnchor>(anchor_id).filter(|_| live.is_none());
        (d.get_temp::<usize>(key).unwrap_or(PAGE), previous, live)
    });
    let origin = ui.cursor().top();
    let clip = ui.clip_rect();
    let mut start = msgs.len().saturating_sub(count);
    // Extend only if an arrival would evict the row the reader is looking at.
    if let Some(anchor) = &previous {
        if let Some(index) = msgs[..start].iter().rposition(|m| m.id == anchor.message) {
            start = index;
            ui.data_mut(|d| d.insert_temp(key, msgs.len() - start));
        }
    }
    if (start > 0 || more) && ui.add(ghost(words.text("Show earlier messages"))).clicked() {
        // Change the window on the next pass so the final page also accounts
        // for the disappearing button when measuring the old row.
        ui.data_mut(|d| {
            d.insert_temp(key, msgs.len() - start + PAGE);
            // The next page is read in time for the next click.
            if more && start <= PAGE { d.insert_temp(older_id().with("asked"), true); }
        });
        ui.request_repaint();
    }
    let msgs = &msgs[start..];
    let mut last_day = None;
    // Only animate arrivals in this conversation. Loading older history never replays it.
    let now = ui.input(|i| i.time);
    let reduced = motion::reduced();
    let progress = ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Arrivals>(key.with("arrivals")).progress(msgs, now, reduced)
    });
    let static_rows = msgs.len() - progress.len();
    let mut reply_visible = false;
    let mut asked: Vec<String> = Vec::new();
    let (mut visible, mut blank) = (None, None);
    let mut correction = 0.;
    let mut last_top = 0.;
    let mut shift = None;
    // A row outside the view only takes up the space it had when it was last drawn.
    let heights_id = key.with("heights");
    let mut heights = ui.data_mut(|d| d.remove_temp::<Heights>(heights_id)).unwrap_or_default();
    if heights.len() > 4 * (msgs.len() + PAGE) {
        heights.clear();
    }
    let shape = (ui.available_width().to_bits(), ui.ctx().pixels_per_point().to_bits(), words.text("Reply"));
    let about = |m: &Message| cards.threads.get(&m.id).map_or(&[][..], Vec::as_slice);
    let saved = |m: &Message| cards.saved.get(&m.id).map_or(&[][..], Vec::as_slice);
    let rows: Vec<u64> = msgs.iter().map(|m| {
        egui::util::hash((shape, &m.id, &m.text, about(m).len(), cards.asks.get(&m.id), cards.sending.contains(&m.id), saved(m)))
    }).collect();
    let from = previous.as_ref()
        .and_then(|anchor| Some((msgs.iter().position(|m| m.id == anchor.message)?, clip.top() - origin - anchor.top)))
        .unwrap_or((msgs.len() - 1, 0.));
    let (mut spent, guessed) = plan(msgs, &rows, from, vec2(ui.available_width(), clip.height() + NEAR), &mut heights);
    let mut measured = false;
    // Only the first pass can still put right what a wrong guess moves. New guesses also change
    // where everything is, so what is near the view is known in the next frame.
    let settled = !guessed && ui.ctx().current_pass_index() == 0;
    // How much higher the rows so far were than their guesses.
    let mut grown = 0.;
    let selecting = crate::answer::selecting(ui.ctx());
    let (held_id, width) = (key.with("held"), ui.available_width());
    let held = held(ui, held_id, msgs, width);
    let mut seen: Option<Ends> = None;
    for (index, m) in msgs.iter().enumerate() {
        // Only format text when drawing the rail for a new local day.
        let day = chrono::DateTime::from_timestamp_millis(m.created_at)
            .map(|t| t.with_timezone(&chrono::Local).date_naive());
        if day != last_day {
            if day.is_some() {
                day_rail(ui, m.created_at);
            }
            last_day = day;
        }
        let top = ui.cursor().top();
        if index + 1 == msgs.len() {
            last_top = top - origin;
        }
        if let Some(tail) = live.as_ref().filter(|tail| tail.message == m.id) {
            if last.id != tail.message || last.text.len() > tail.bytes || grown != 0. {
                shift = Some(top - origin - tail.top);
            }
        }
        if let Some(anchor) = previous.as_ref().filter(|a| a.message == m.id) {
            correction = anchor.top - (top - origin);
            // Who went to the beginning of the chat stays there.
            if origin >= clip.top() - 1. { correction += grown; }
        }
        let t = if index < static_rows { 1. } else { progress[index - static_rows] };
        let offset = vec2(0., 22. * (1. - t));
        let ask = cards.asks.get(&m.id);
        let row = rows[index];
        let height = heights.get(&row).copied();
        let part = passed(held, index, top).filter(|_| selecting);
        let kept = part.is_some();
        let away = height.filter(|height| t >= 1. && !kept
            && (top + height.points < clip.top() - NEAR || top > clip.bottom() + NEAR));
        // A long row without a known height can wait for the next frame. One of them always gets
        // its turn, however much is written meanwhile.
        let waits = height.filter(|height| away.is_none() && t >= 1. && !kept && !height.known
            && (!settled || measured && spent + m.text.len() > BUDGET));
        if waits.is_some() { ui.request_repaint(); }
        if let Some(height) = away.or(waits) {
            let (_, space) = ui.allocate_exact_size(vec2(ui.available_width(), height.points), Sense::hover());
            // Screen readers reach the whole history.
            space.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, jarvis_core::threads::links::plain(&m.text)));
        } else {
            if selecting { crate::answer::keep(ui.ctx(), Some(part.unwrap_or(egui::Rangef::NOTHING))); }
            let more = index > 0 && follows(msgs[index - 1], m);
            let mark = crate::stream::mark(ui, &m.id);
            // The blocks of an answer that is being written say this one by one.
            let unknown = height.is_none_or(|height| !height.known)
                && (top > clip.bottom() || mark != Some(jarvis_core::stream::State::Writing));
            motion::shifted(ui, t, offset, |ui| {
                if unknown { crate::answer::measure(ui, top); }
                // The text also lists the answers, for places without buttons.
                let question = ask.map(|ask| Message { text: ask.question.clone(), ..(*m).clone() });
                message(ui, question.as_ref().unwrap_or(m), lead_name, composer_key, words, more);
                // What stands under the text is drawn in every frame, also far below the view. A
                // selection that ended there would miss what is not drawn in between.
                ui.style_mut().interaction.selectable_labels = false;
                if let Some(ask) = ask {
                    let buttons = ui.cursor().top();
                    crate::cards::show_ask(ui, words, &m.id, ask, cards.sending.contains(&m.id));
                    if buttons >= clip.top() && ui.min_rect().bottom() <= clip.bottom() + 1. { asked.push(m.id.clone()); }
                }
                crate::cards::show(ui, &m.id, about(m));
                crate::cards::show_saved(ui, words, saved(m));
                crate::stream::note(ui, mark, words);
            });
            let points = ui.cursor().top() - top - ui.spacing().item_spacing.y;
            if let Some(guess) = height.filter(|height| !height.known) {
                spent += m.text.len();
                measured = true;
                grown += points - guess.points;
            }
            // A growing text has a new height several times a second.
            if mark != Some(jarvis_core::stream::State::Writing) {
                heights.insert(row, Height { points, known: true });
            } else {
                heights.remove(&row);
            }
        }
        if ui.cursor().top() >= clip.top() - NEAR && top <= clip.bottom() + NEAR {
            let from = (index, clip.top() - NEAR - top);
            seen = Some([seen.map_or(from, |[first, _]| first), (index, clip.bottom() + NEAR - top)]);
        }
        if ui.min_rect().bottom() > clip.top() && top < clip.bottom() {
            // Nobody reads an empty space, and it changes its height when it gets its text.
            let place = if waits.is_some() { &mut blank } else { &mut visible };
            place.get_or_insert((&m.id, top - origin));
        }
        if m.to == USER && m.from != USER {
            let end = ui.min_rect().bottom() + offset.y;
            reply_visible = t > 0. && waits.is_none() && end > clip.top() && end <= clip.bottom() + 1.;
        }
    }
    ui.data_mut(|d| {
        d.insert_temp(heights_id, heights);
        d.insert_temp(crate::cards::in_view(), asked);
    });
    if selecting { crate::answer::keep(ui.ctx(), None); }
    // The lines under the messages are always drawn, also far out of view.
    ui.style_mut().interaction.multi_widget_text_select = false;
    hold(ui, held_id, msgs, width, held, seen);
    if correction.abs() > 0.5 {
        ui.scroll_with_delta(vec2(0., correction));
        ui.ctx().request_discard("Keep the visible message in place");
        return false; // The temporarily shifted frame must not mark a reply as read.
    }
    // ScrollArea places a margin frame between the viewport and its content.
    if ui.stack().contained_in(egui::UiKind::ScrollArea) {
        ui.data_mut(|d| {
            // Needed as soon as the owner scrolls away from the end, also in the very next frame.
            if let Some((id, top)) = visible.or(blank) {
                d.insert_temp(anchor_id, ReadingAnchor { message: id.clone(), top });
            }
            d.insert_temp(tail_id, LiveTail { message: last.id.clone(), bytes: last.text.len(), top: last_top });
            if let Some(delta) = shift {
                d.insert_temp(tail_id.with("shift"), delta);
            }
        });
    }
    reply_visible
}

/// What a reply answers, and the reply. The composer and the answer buttons write the first line.
fn quoted(text: &str) -> (Option<&str>, &str) {
    match text.strip_prefix("> ").and_then(|rest| rest.split_once("\n\n")) {
        Some((quote, said)) if !quote.contains('\n') && !said.trim().is_empty() => (Some(quote), said),
        _ => (None, text),
    }
}

/// Messages closer together than this are one turn to speak.
const TURN_MS: i64 = 5 * 60_000;

/// Whether `m` continues what the same sender just said. Then the name is not repeated.
fn follows(before: &Message, m: &Message) -> bool {
    let day = |ms| chrono::DateTime::from_timestamp_millis(ms).map(|t| t.with_timezone(&chrono::Local).date_naive());
    m.from == before.from && m.to == before.to && m.from != jarvis_core::delegation::REQUEST
        && (m.created_at - before.created_at).abs() < TURN_MS && day(m.created_at) == day(before.created_at)
}

/// The line with the name, the time and the actions of a message. It has the same height whether
/// they are shown or not, so the transcript never moves under the pointer.
const LINE: f32 = 24.0;

/// What the line under the owner's message takes when it is only there under the pointer. The
/// rest of it lies in the space before the next message.
const HIDDEN: f32 = S2;

/// `more` means that the same sender spoke just before.
fn message(ui: &mut egui::Ui, m: &Message, lead_name: &str, key: &str, words: Words, more: bool) {
    #[cfg(test)]
    LAID_OUT.set(LAID_OUT.get() + 1);
    ui.add_space(S2);
    let id = egui::Id::unique(("message", key, &m.id));
    let over = ui.ctx().read_response(id).is_some_and(|row| row.contains_pointer());
    let top = ui.cursor().top();
    if m.from == USER { own(ui, m, key, words, over) } else { theirs(ui, m, lead_name, key, words, more, over) }
    let all = ui.max_rect();
    let below = if m.from == USER { LINE - HIDDEN } else { 0.0 };
    let row = egui::Rect::from_min_max(egui::pos2(all.left(), top), egui::pos2(all.right(), ui.min_rect().bottom() + below));
    ui.interact(row, id, Sense::hover());
}

/// The line under or over a message, from the left or from the right.
fn line(ui: &mut egui::Ui, layout: egui::Layout, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(vec2(ui.available_width(), LINE), layout, |ui| {
        ui.set_min_height(LINE);
        ui.spacing_mut().interact_size.y = LINE;
        ui.spacing_mut().item_spacing.x = 8.0;
        // A selection over several messages holds what was said, not names and buttons.
        ui.style_mut().interaction.selectable_labels = false;
        add(ui);
    });
}

fn reads_from_the_right(text: &str) -> bool {
    text.chars().find(|c| c.is_alphabetic())
        .is_some_and(|c| matches!(c, '\u{590}'..='\u{8FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}'))
}

/// The owner's own words: a quiet tinted block on the right, like a note in the margin.
fn own(ui: &mut egui::Ui, m: &Message, key: &str, words: Words, over: bool) {
    ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
        let widest = (ui.available_width() * 0.8 - 32.0).max(160.0);
        let lay = |text: &str, size: f32, height: f32, ink| {
            let mut job = egui::text::LayoutJob::simple(text.to_owned(), egui::FontId::proportional(size), ink, widest);
            for section in &mut job.sections { section.format.line_height = Some(height); }
            if reads_from_the_right(text) { job.halign = egui::Align::RIGHT; }
            ui.fonts_mut(|fonts| fonts.layout_job(job))
        };
        let (quote, text) = quoted(&m.text);
        let quote = quote.map(|quote| lay(quote, 14.0, 20.0, pal().ink2));
        let text = lay(&crate::answer::shorten(ui.ctx(), text), 16.0, 24.0, pal().ink);
        let width = quote.as_ref().map_or(0.0, |q| q.size().x).max(text.size().x);
        egui::Frame::new()
            .fill(pal().sunken)
            .corner_radius(CornerRadius { nw: R_LG, ne: R_LG, sw: R_LG, se: 5 })
            .inner_margin(Margin::symmetric(16, 10))
            .show(ui, |ui| {
                // The block is as wide as its text, and the lines start at the same edge.
                ui.allocate_ui_with_layout(vec2(width, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = S1;
                    for galley in quote.into_iter().chain([text]) {
                        crate::answer::selectable(ui, egui::Label::new(galley));
                    }
                });
            });
        let to = if m.to == EVERYONE { crate::language::tr("till hela teamet").to_string() } else if m.to == "lead" || jarvis_core::assistant::is_direct(&m.team_id) { String::new() } else { crate::language::tr("till {name}").replace("{name}", &m.to) };
        let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), if to.is_empty() { HIDDEN } else { LINE }), Sense::hover());
        let mut under = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(space.min, vec2(space.width(), LINE))));
        line(&mut under, egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !to.is_empty() { ui.label(RichText::new(to).size(12.0).color(pal().ink3)); }
            theme::reveal(ui, egui::Id::unique(("message-actions", key, &m.id)), over, |ui| {
                ui.label(RichText::new(theme::ago(m.created_at)).size(12.0).color(pal().ink3));
                select_message(ui, key, m, words.text("You"), words);
            });
        });
    });
}

/// Everyone else: name and time on one line, the text under it on the page. No bubble.
fn theirs(ui: &mut egui::Ui, m: &Message, lead_name: &str, key: &str, words: Words, more: bool, over: bool) {
    // Approved Discord suggestions and owner-related messages in Anton's direct chat are
    // shown in the normal reading style, not as dim internal agent chatter.
    let internal = !jarvis_core::assistant::is_direct(&m.team_id) && m.to != USER && m.to != EVERYONE;
    let who = speaker(m, lead_name);
    // A quick answer from the side channel carries a marker; strip it from historical messages.
    let quick = jarvis_core::quick::strip_marker(&m.text);
    let instant = quick.is_some() || m.from == jarvis_core::level0::SENDER;
    let actions = egui::Id::unique(("message-actions", key, &m.id));
    let name = |ui: &mut egui::Ui| {
        let color = if m.from == "lead" || who == "Anton" { pal().ink } else { name_color(&m.from) };
        let name = RichText::new(&who).font(semibold(14.0)).color(color);
        if m.from == jarvis_core::delegation::REQUEST {
            // Back to the reply in the main chat that told about this work.
            let back = ui.add(egui::Label::new(name).selectable(false).sense(Sense::click()));
            theme::accessible(ui, &back, egui::Role::Link, &who, back.rect.expand(2.), R_SM);
            if back.clicked() {
                ui.ctx().open_url(egui::OpenUrl::same_tab(format!("#{}/{}", jarvis_core::assistant::ID, m.id)));
            }
            back.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(words.text("Open conversation"));
        } else {
            ui.label(name);
        }
        if internal || m.to == EVERYONE {
            let to = if m.to == EVERYONE { crate::language::tr("till alla").to_string() } else { crate::language::tr("till {name}").replace("{name}", &m.to) };
            ui.label(RichText::new(to).size(12.0).color(pal().ink3));
        }
        ui.label(RichText::new(theme::ago(m.created_at)).size(12.0).color(pal().ink3));
    };
    line(ui, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        if more {
            theme::reveal(ui, actions, over, |ui| {
                name(ui);
                select_message(ui, key, m, &who, words);
            });
            return;
        }
        if who == "Anton" {
            let (r, _) = ui.allocate_exact_size(vec2(28.0, LINE), Sense::hover());
            crate::horizon::paint(ui.painter(), r.center(), 40.0);
        }
        name(ui);
        theme::reveal(ui, actions, over, |ui| select_message(ui, key, m, &who, words));
    });
    let body: std::borrow::Cow<'_, str> = if instant { humanize_answer(quick.unwrap_or(&m.text), &agent_names(ui.ctx())).into() } else { (&m.text).into() };
    crate::answer::show(ui, &m.id, &body, internal);
    crate::unanswered::show(ui, &m.id);
}

/// The message as it is sent: delegates to canonical `jarvis_core::uploads::with_attachments`.
pub fn with_attachments(text: &str, files: &[PathBuf]) -> String {
    jarvis_core::uploads::with_attachments(text.trim(), files)
}

/// What the composer wants done this frame.
pub struct Sent {
    pub text: String,
    pub files: Vec<PathBuf>,
    /// Exact pixels the owner reviewed. Held in memory until delivery.
    pub crop: Option<Arc<Crop>>,
}

fn crop_slot(key: &str) -> egui::Id {
    egui::Id::unique(("reviewed-png", key))
}

fn attached_crop(ctx: &egui::Context, key: &str) -> Option<Arc<Crop>> {
    ctx.data(|d| d.get_temp(crop_slot(key)))
}

pub(crate) fn has_crop(ctx: &egui::Context, key: &str) -> bool {
    attached_crop(ctx, key).is_some()
}

pub(crate) fn attach_crop(ctx: &egui::Context, key: &str, crop: Arc<Crop>) {
    ctx.data_mut(|d| d.insert_temp(crop_slot(key), crop));
}

/// A selection made while the previous one was being sent stays attached.
pub(crate) fn clear_crop(ctx: &egui::Context, key: &str, sent: &Arc<Crop>) {
    if attached_crop(ctx, key).is_some_and(|crop| Arc::ptr_eq(&crop, sent)) {
        ctx.data_mut(|d| d.remove::<Arc<Crop>>(crop_slot(key)));
    }
}

/// Where the writing field was drawn this pass, so that notices stay clear of it.
pub(crate) fn composer_top(ctx: &egui::Context) -> Option<f32> {
    let (pass, top) = ctx.data(|d| d.get_temp::<(u64, f32)>(egui::Id::unique("composer-top")))?;
    (pass == ctx.cumulative_pass_nr()).then_some(top)
}

/// The side of the round and square buttons in the writing field.
const CONTROL: f32 = 34.0;

/// What stands above the text in the writing field, in line with the icon under it.
fn above(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.add_space(7.0);
        add(ui);
    });
}

fn above_wrapped(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().inner_margin(Margin { left: 7, right: 0, top: 0, bottom: 4 }).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            add(ui);
        });
    });
}

/// `name` is what the chip says. `add` draws the same text and the buttons after it.
fn file_chip(ui: &mut egui::Ui, name: &str, add: impl FnOnce(&mut egui::Ui)) {
    // A frame does not move to the next row by itself.
    let need = ui.painter().layout_no_wrap(name.to_owned(), egui::FontId::proportional(14.0), pal().ink).size().x + 110.0;
    if ui.cursor().left() > ui.max_rect().left() + 1.0 && ui.available_size_before_wrap().x < need { ui.end_row(); }
    egui::Frame::new().fill(pal().sunken).corner_radius(CornerRadius::same(R_SM)).inner_margin(Margin { left: 8, right: 6, top: 2, bottom: 2 }).show(ui, |ui| {
        ui.spacing_mut().interact_size.y = 24.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            add(ui);
        });
    });
}

/// The writing field at the bottom of a conversation: attach, (mic), send.
/// Returns the message when the owner sends it; the caller clears the draft with `clear`
/// once the message is really on its way.
pub fn composer(
    app: &mut JarvisApp,
    ui: &mut egui::Ui,
    key: &str,
    draft: &mut String,
    hint: &str,
    to: Option<&str>,
    voice: bool,
    voice_team: Option<&str>,
) -> Option<Sent> {
    let words = Words::new(&app.prefs.ui_language);
    // Hands-free mode has its own setting. Keep its stop button reachable
    // even if push-to-talk is disabled.
    let voice = voice || app.services.voice.is_conversation();
    let field_id = egui::Id::unique(("composer", key));
    let id = field_id.with("selection");
    let sending = app.sending(key);
    let mut selection = ui.data(|d| d.get_temp::<Selection>(id));
    let mut focus_editor = false;
    if let Some(sel) = &mut selection {
        if ui.data_mut(|d| d.remove_temp::<bool>(id.with("new"))).unwrap_or(false) {
            if let Some(saved) = sel.saved.take() { *draft = saved; }
            if sel.message.from == USER {
                sel.saved = Some(std::mem::replace(draft,sel.message.text.clone()));
            }
            ui.data_mut(|d| d.insert_temp(id,sel.clone()));
            focus_editor = true;
        }
    }
    let editing = selection.as_ref().is_some_and(|s| s.saved.is_some());
    let crop = attached_crop(ui.ctx(), key);
    let can_submit = |app: &JarvisApp, draft: &str| {
        !draft.trim().is_empty() || (!editing
            && (crop.is_some() || app.attachments.get(key).is_some_and(|files| !files.is_empty())))
    };
    // Files dropped on the window go with the next message (deduped via canonical uploads helper).
    let dropped: Vec<PathBuf> = ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
    if !editing && !dropped.is_empty() {
        jarvis_core::uploads::push_unique(app.attachments.entry(key.to_string()).or_default(), dropped);
    }
    let hovering_file = ui.input(|i| !i.raw.hovered_files.is_empty());
    let focused = ui.ctx().memory(|m| m.has_focus(field_id));
    let mut send = app.services.voice_submit.take_if(|(field, _)| field.as_str() == key).is_some();
    // What is being said follows the draft. It can be changed as soon as the talking stops.
    let mut spoken = if editing { None } else { crate::services::spoken_into(app, ui.ctx(), key, voice_team, draft) };
    if spoken.is_some() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        crate::services::forget_speech(app);
        spoken = None;
        focus_editor = true;
    }
    let focus = motion::ease_out(motion::hover(ui.ctx(), field_id.with("focus"), focused));
    let edge = if hovering_file { pal().blue } else { theme::mix(pal().border, pal().ink2, focus) };
    let answering = selection.as_ref().map(|sel| if editing {
        words.text("Editing only changes the history").to_owned()
    } else { format!("{} · {}", words.text("Reply"), sel.quote) });
    let mut cancel = false;
    let field = egui::Frame::new()
        .fill(pal().raised)
        .stroke(Stroke::new(1.0, edge))
        .corner_radius(CornerRadius::same(R_LG))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = S1;
            if hovering_file {
                above(ui, |ui| { ui.label(RichText::new(words.text("Drop the file here")).size(14.0).color(pal().blue)); });
            }
            if let Some(caption) = answering {
                ui.allocate_ui_with_layout(vec2(ui.available_width(), CONTROL), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    cancel = ui.add_enabled_ui(!sending, |ui| icon_button(ui, "\u{E4F6}", words.text("Cancel"))).inner.clicked();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add_space(7.0);
                        let (bar, _) = ui.allocate_exact_size(vec2(2.0, 18.0), Sense::hover());
                        ui.painter().rect_filled(bar, 1, pal().border);
                        ui.add(egui::Label::new(RichText::new(caption).size(14.0).color(pal().ink2)).truncate());
                    });
                });
            }
            // Attached files as small chips, each with a way to take it back.
            let files = app.attachments.get(key).filter(|files| !editing && !files.is_empty());
            let reviewed = crop.as_ref().filter(|_| !editing);
            if files.is_some() || reviewed.is_some() {
                let mut remove = None;
                let mut trim = None;
                let cross = || egui::Button::new(RichText::new("\u{E4F6}").size(14.0).color(pal().ink2)).frame(false);
                // Many files scroll here, so the writing field stays in the window.
                egui::ScrollArea::vertical().id_salt("files").max_height(76.0).auto_shrink([false, true]).show(ui, |ui| above_wrapped(ui, |ui| {
                    for (i, f) in files.into_iter().flatten().enumerate() {
                        let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| f.display().to_string());
                        let name = crate::home::trim_to(ui.painter(), &name, 240.0, egui::FontId::proportional(14.0));
                        let gone = app.file_missing(f);
                        let (label, ink) = if gone { (format!("\u{E39A} {name} · {}", words.text("Unavailable")), pal().red) }
                            else { (format!("\u{E39A} {name}"), pal().ink) };
                        file_chip(ui, &label, |ui| {
                            ui.label(RichText::new(&label).size(14.0).color(ink)).on_hover_text(f.display().to_string());
                            // One reviewed selection per message. A second would replace the first.
                            if crop.is_none() && !sending && !gone && crate::dialogs::crop::can_crop(f)
                                && ui.add(egui::Button::new(RichText::new(words.text("Crop")).size(14.0).color(pal().ink2)).frame(false)).clicked() {
                                trim = Some(f.clone());
                            }
                            let free = !app.file_in_flight(key, f);
                            let gone = ui.add_enabled(free, cross()).on_hover_text(words.text("Remove attachment"));
                            gone.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, free, format!("{}: {name}", words.text("Remove attachment"))));
                            if gone.clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(crop) = reviewed {
                        let label = format!("\u{E39A} {}", Crop::NAME);
                        file_chip(ui, &label, |ui| {
                            ui.label(RichText::new(&label).size(14.0).color(pal().ink));
                            let gone = ui.add_enabled(!sending, cross()).on_hover_text(words.text("Remove attachment"));
                            gone.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !sending, format!("{}: {}", words.text("Remove attachment"), Crop::NAME)));
                            if gone.clicked() {
                                clear_crop(ui.ctx(), key, crop);
                            }
                        });
                    }
                }));
                if let Some(source) = trim {
                    crate::dialogs::crop::open(app, ui.ctx(), key, source);
                }
                if let Some(i) = remove {
                    if let Some(file) = app.attachments.get_mut(key).map(|files| files.remove(i)) {
                        app.forget_missing(&file);
                    }
                }
            }
            // consume_key(NONE, Enter) also eats Shift+Enter. Leave that to the multiline editor.
            if focused {
                ui.input_mut(|input| input.events.retain(|event| {
                    let egui::Event::Key { key: egui::Key::Enter, pressed: true, modifiers, repeat, .. } = event else { return true };
                    if !modifiers.matches_exact(egui::Modifiers::NONE) {
                        return true;
                    }
                    send |= !*repeat;
                    false
                }));
            }
            if let Some(to) = to {
                above(ui, |ui| { ui.label(RichText::new(to).size(12.0).color(pal().ink2)); });
            }
            let save = egui::Button::new(words.text("Save changes"));
            let two = !editing && crate::two::can_start(app, ui.ctx(), key);
            // Only a conversation with Anton can take the picture.
            let chat = if key == "home" { jarvis_core::assistant::ID } else { key };
            let point = !editing && jarvis_core::assistant::is_direct(chat) && crate::point::can_start(app);
            let buttons = 1 + usize::from(voice) + usize::from(two) + usize::from(point);
            let left = if editing { 7.0 } else { buttons as f32 * CONTROL + (buttons - 1).max(1) as f32 * S1 };
            let right = S2 + if editing && !sending {
                ui.painter().layout_no_wrap(words.text("Save changes").into(), medium(14.0), pal().ink).size().x + 28.0
            } else { CONTROL };
            // A long draft scrolls in the field instead of pushing its end out of the window.
            let most = (ui.ctx().content_rect().height() * 0.3).clamp(72.0, 264.0);
            let start = ui.cursor().left_top();
            let width = ui.available_width();
            let room = egui::Rect::from_min_size(start + vec2(left, 0.0), vec2((width - left - right).max(64.0), most));
            let writing = ui.scope_builder(egui::UiBuilder::new().max_rect(room).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
                egui::ScrollArea::vertical().id_salt("draft").max_height(most).auto_shrink([false, true]).show(ui, |ui| {
                    let mut heard = spoken.as_deref().unwrap_or_default();
                    let (editor, hint) = if spoken.is_some() { (egui::TextEdit::multiline(&mut heard), words.text("Listening")) }
                        else { (egui::TextEdit::multiline(draft), hint) };
                    let field = ui.add(editor
                        .id(field_id)
                        .hint_text(RichText::new(hint).color(pal().ink3))
                        .font(egui::FontId::proportional(16.0))
                        .desired_rows(1)
                        .align(egui::Align2::LEFT_CENTER)
                        .desired_width(room.width())
                        .min_size(vec2(0.0, CONTROL))
                        .frame(egui::Frame::NONE))
                        .on_hover_text(words.text("Enter to send · Shift+Enter for a new line"));
                    // Request focus after the editor processes the click on Reply or Edit.
                    if focus_editor { field.request_focus(); }
                    if spoken.is_none() {
                        crate::text_menu::attach(field, draft);
                    } else if field.clicked() {
                        crate::services::stop_to_edit(app);
                    }
                });
            }).response.rect;
            // The buttons stay at the bottom while the text grows upwards.
            let row = egui::Rect::from_min_size(egui::pos2(start.x, writing.bottom() - CONTROL), vec2(width, CONTROL));
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)));
            let ui = &mut ui;
            ui.spacing_mut().item_spacing.x = S1;
            if !editing {
                if icon_button(ui, "\u{E39A}", words.text("Attach file")).clicked() {
                    if let Some(picked) = rfd::FileDialog::new().set_title(words.text("Attach file")).pick_files() {
                        jarvis_core::uploads::push_unique(app.attachments.entry(key.to_string()).or_default(), picked);
                    }
                }
                if two && icon_button(ui, crate::two::ICON, crate::language::tr("Två förslag")).clicked() {
                    crate::two::ask(app, key, draft);
                }
                if point && icon_button(ui, egui_phosphor::regular::CROSSHAIR, crate::language::tr("Peka på skärmen")).clicked() {
                    crate::point::start(app, ui.ctx(), chat);
                }
                if voice { mic_button(app, ui, voice_team); }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if sending {
                    ui.add(egui::Spinner::new().size(20.0)).on_hover_text(words.text("Sending…"));
                    return;
                }
                if editing {
                    send |= ui.add_enabled(!draft.trim().is_empty(), save).clicked();
                    return;
                }
                let can = can_submit(app, spoken.as_deref().unwrap_or(draft));
                let ready = motion::ease_out(motion::hover(ui.ctx(), field_id.with("ready"), can));
                let button = egui::Button::new("")
                    .min_size(vec2(CONTROL, CONTROL))
                    .corner_radius(CornerRadius::same(17))
                    .stroke(Stroke::NONE)
                    .fill(theme::mix(pal().sunken, pal().accent, ready));
                let response = ui.scope(|ui| {
                    ui.visuals_mut().disabled_alpha = 1.0;
                    ui.add_enabled(can, button)
                }).inner;
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, can, format!("{} \u{E396}",words.text("Send"))));
                let ink = theme::mix(pal().ink3, pal().on_accent, ready);
                ui.painter().text(response.rect.center(), egui::Align2::CENTER_CENTER, egui_phosphor::regular::ARROW_UP, egui::FontId::proportional(20.0), ink);
                if response.on_hover_text(words.text("Send")).on_disabled_hover_text(words.text("Type a message or attach a file")).clicked() {
                    send = true;
                }
            });
        });
    let top = (ui.ctx().cumulative_pass_nr(), field.response.rect.top());
    ui.data_mut(|d| d.insert_temp(egui::Id::unique("composer-top"), top));
    if cancel {
        if let Some(saved) = selection.and_then(|sel| sel.saved) { *draft = saved; }
        ui.data_mut(|d| d.remove::<Selection>(id));
        return None;
    }
    if spoken.is_some() {
        if send {
            crate::services::stop_listening(app);
        }
        return None;
    }
    if !sending && send && can_submit(app, draft) {
        let mut text = draft.trim().to_string();
        if let Some(sel) = selection {
            if let Some(saved) = sel.saved {
                if app.submit_edit(ui.ctx(), key, draft, sel.message, text) {
                    *draft = saved;
                    ui.data_mut(|d| d.remove::<Selection>(id));
                }
                return None;
            }
            text = format!("> {}\n\n{text}",sel.quote);
        }
        // Include drops and removals from the same frame as the send action.
        let files = app.attachments.get(key).cloned().unwrap_or_default();
        return Some(Sent { text, files, crop: attached_crop(ui.ctx(), key) });
    }
    None
}

/// After a message went out: empty the field and the attachments, keep the focus.
pub fn clear(app: &mut JarvisApp, ui: &egui::Ui, key: &str, draft: &mut String) {
    draft.clear();
    clear_selection(ui.ctx(), key);
    ui.data_mut(|d| d.remove::<Arc<Crop>>(crop_slot(key)));
    app.attachments.remove(key);
    ui.ctx().memory_mut(|m| m.request_focus(egui::Id::unique(("composer", key))));
}

/// Moves the keyboard to the selected composer.
pub fn focus(ctx: &egui::Context, key: &str) {
    ctx.memory_mut(|m| m.request_focus(egui::Id::unique(("composer", key))));
}

/// Moves the keyboard to the end of a text that was just put into the composer.
pub fn focus_end(ctx: &egui::Context, key: &str, length: usize) {
    let id = egui::Id::unique(("composer", key));
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(length))));
    state.store(ctx, id);
    focus(ctx, key);
}

/// The draft, and after it what was said.
pub fn with_speech(draft: &str, said: &str) -> String {
    let gap = if draft.is_empty() || said.is_empty() || draft.ends_with(char::is_whitespace) { "" } else { " " };
    format!("{draft}{gap}{said}")
}

/// A square, quiet button with one icon and a name for the screen reader.
pub fn icon_button(ui: &mut egui::Ui, glyph: &str, name: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
    theme::accessible(ui, &resp, egui::Role::Button, name, r, R_SM);
    let h = motion::hover(ui.ctx(), resp.id, resp.hovered());
    let p = ui.painter();
    if h > 0.01 {
        p.rect_filled(r, CornerRadius::same(R_SM), theme::alpha(pal().sunken, h));
    }
    p.text(r.center(), egui::Align2::CENTER_CENTER, glyph, egui::FontId::proportional(20.0), theme::mix(pal().ink2, pal().ink, h));
    resp.on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Talk instead of typing: click to talk, click again when done. A ring follows your voice.
pub fn mic_button(app: &mut JarvisApp, ui: &mut egui::Ui, target_team: Option<&str>) {
    use crate::voice::Phase;
    let phase = app.services.voice.phase.clone();
    let key = app.prefs.voice_key.clone();
    let who = if target_team.is_some_and(|id| !jarvis_core::assistant::is_direct(id)) { crate::language::tr("leaden") } else { "Anton" };
    let hands_free = app.services.voice.is_conversation();
    let tip = match phase {
        Phase::Idle => format!("Prata med {who}: klicka, eller håll {key}"),
        Phase::Listening(_) if hands_free => Words::new(&app.prefs.ui_language).text("End voice mode").into(),
        Phase::Listening(_) => "Lyssnar… klicka när du är klar".into(),
        // The first time, the local speech model may still be downloading.
        Phase::Transcribing => match crate::voice::download_status() {
            crate::voice::DownloadState::Running { step, .. } => step,
            _ => "Skriver ner det du sa…".into(),
        },
    };
    let tip = crate::language::tr_text(tip);
    let (r, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
    theme::accessible(ui, &resp, egui::Role::Button, &tip, r, R_SM);
    let h = motion::hover(ui.ctx(), resp.id, resp.hovered());
    let p = ui.painter();
    let live = matches!(phase, Phase::Listening(_));
    let c = if live { pal().red } else if phase == Phase::Transcribing { pal().blue } else { theme::mix(pal().ink2, pal().ink, h) };
    if live || h > 0.01 {
        p.rect_filled(r, CornerRadius::same(R_SM), if live { theme::wash(pal().red) } else { theme::alpha(pal().sunken, h) });
    }
    if live {
        let level = if app.prefs.reduce_motion || motion::reduced() {
            0.0
        } else {
            *app.services.voice.level.lock().unwrap()
        };
        p.circle_stroke(r.center(), 10.0 + 6.0 * level, Stroke::new(1.5, theme::alpha(pal().red, 0.6)));
    }
    if hands_free {
        p.rect_filled(egui::Rect::from_center_size(r.center(), vec2(10.0, 10.0)), 2, c);
    } else {
        p.text(r.center(), egui::Align2::CENTER_CENTER, "\u{E326}", egui::FontId::proportional(20.0), c);
    }
    if resp.on_hover_text(tip).clicked() {
        match phase {
            Phase::Idle => crate::services::start_listening(app, target_team.map(str::to_string)),
            Phase::Listening(_) if hands_free => crate::services::stop_listening(app),
            Phase::Listening(_) => crate::services::stop_to_edit(app),
            Phase::Transcribing => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_shows_what_it_answers_without_the_sign() {
        assert_eq!(quoted("> Anton: Klart?\n\nJa\n\nkör"), (Some("Anton: Klart?"), "Ja\n\nkör"));
        for plain in ["Ja", "> bara citat", "> a\n> b\n\nJa", "> a\n\n "] { assert_eq!(quoted(plain), (None, plain)); }
    }

    #[test]
    fn attachments_travel_as_paths_under_the_text() {
        assert_eq!(with_attachments("  hej ", &[]), "hej");
        let one = with_attachments("Titta på loggen", &[PathBuf::from(r"R:\logs\crash.txt")]);
        assert_eq!(one, "Titta på loggen\nBifogad fil: R:\\logs\\crash.txt");
        let two = with_attachments("", &[PathBuf::from(r"R:\logs\a.png"), PathBuf::from(r"R:\logs\b.png")]);
        assert_eq!(two, "Bifogad fil: R:\\logs\\a.png\nBifogad fil: R:\\logs\\b.png");
    }

    #[test]
    fn the_lead_speaks_with_the_name_of_the_place() {
        let mut m = Message { id: "1".into(), team_id: "t".into(), from: "lead".into(), to: USER.into(), text: "Klart".into(), created_at: 0 };
        assert_eq!(speaker(&m, "Anton"), "Anton");
        m.from = USER.into();
        assert_eq!(speaker(&m, "Anton"), "Du");
        m.from = "engine".into();
        assert_eq!(speaker(&m, "Anton"), "engine");
    }

    #[test]
    fn instant_answers_are_from_jarvis_and_have_no_raw_paths() {
        let mut m = Message { id: "1".into(), team_id: "t".into(), from: "jarvis".into(), to: USER.into(), text: "Status".into(), created_at: 0 };
        assert_eq!(speaker(&m, "demoatlas"), "Anton", "the local answer is signed with a capital J");
        m.text = "tester i demoatlas".into();
        assert_eq!(speaker(&m, "Lead"), "Anton");
        let agents = HashSet::from(["demoatlas/tester".to_owned(), "netcode/lead".to_owned()]);
        let humanize_answer = |text: &str| super::humanize_answer(text, &agents);
        assert_eq!(humanize_answer("CI/CD är grönt och/eller klart."), "CI/CD är grönt och/eller klart.");
        assert_eq!(
            humanize_answer("demoatlas/tester: Bygger modellrouter\nnetcode/lead: väntar"),
            "tester i demoatlas: Bygger modellrouter\nlead i netcode: väntar"
        );
        assert_eq!(humanize_answer("Skicka filen till R:\\Jarvis\\data eller se https://datorn/x/y"), "Skicka filen till R:\\Jarvis\\data eller se https://datorn/x/y", "file and web paths are untouched");
        assert_eq!(humanize_answer("klart (demoatlas/tester), nästa."), "klart (tester i demoatlas), nästa.");
    }
}

#[cfg(test)]
mod arrival_tests {
    use super::*;

    #[test]
    fn arrival_progress_preserves_stagger_without_replaying_loaded_history() {
        let rows: Vec<_> = (0..100).map(|id| Message {
            id: id.to_string(), team_id: "one".into(), from: "Anton".into(), to: USER.into(),
            created_at: id, text: "test".into(),
        }).collect();
        let refs = rows.iter().collect::<Vec<_>>();
        let mut arrivals = Arrivals::default();
        assert_eq!(arrivals.progress(&refs[1..3], 0., false), [1., 0.]);
        assert!(arrivals.progress(&refs[..3], 0.5, false).is_empty());
        assert_eq!(arrivals.progress(&refs[..5], 0.6, false), [1., 1., 1., 0., 0.]);
        let at = arrivals.progress(&refs[..5], 0.62, false);
        assert!(at[3] > 0. && at[3] < 1.);
        assert_eq!(at[4], 0.);
        assert_eq!(arrivals.progress(&refs, 0.7, false).len(), PAGE);
        assert!(arrivals.active.len() <= PAGE);
        assert!(arrivals.progress(&refs, 0.8, true).is_empty());
        assert!(arrivals.progress(&refs, 0.81, false).is_empty());
        assert!(arrivals.active.is_empty());
        // The last text goes away, and an old message is last again.
        assert_eq!(arrivals.progress(&refs[..50], 0.9, false), Vec::<f32>::new());
        assert_eq!(arrivals.progress(&refs[..51], 1., false).last(), Some(&0.));
    }
}

#[cfg(test)]
mod live_arrivals {
    use super::*;
    use crate::{app::Route, state::TeamView};
    use egui_kittest::{kittest::Queryable, Harness};
    use jarvis_core::{assistant, supervisor::Supervisor};
    use std::sync::Arc;

    const PROJECT: &str = "project";
    const DIRECT: &str = assistant::ID;

    fn rows(app: &mut JarvisApp) -> &mut Vec<Message> {
        let view = match &mut app.snap.assistant {
            Some(view) => view,
            None => &mut app.snap.teams[0],
        };
        Arc::make_mut(&mut view.messages)
    }

    pub(super) fn painted_top(h: &Harness<'_, JarvisApp>, body: &str) -> f32 {
        h.output().shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == body
                && s.clip_rect.intersects(t.visual_bounding_rect()) => Some(t.pos.y),
            _ => None,
        }).unwrap_or_else(|| panic!("{body} disappeared from the viewport"))
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Change { Append, Grow, ReadHistory }

    fn observe(team: &'static str, change: Change) {
        let dir = tempfile::tempdir().unwrap();
        let sup = Supervisor::new(
            dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None),
        );
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        let direct = team == DIRECT;
        let lead = if direct { "Anton" } else { "lead" };
        let row = |index: usize| Message {
            id: index.to_string(), team_id: team.into(), from: lead.into(), to: USER.into(),
            created_at: 1_700_000_000_000, text: format!("Live row {index}"),
        };
        let view = TeamView {
            team: Some(Team {
                id: team.into(), name: "Fixture".into(), description: String::new(),
                project_path: dir.path().display().to_string(), permission_mode: PermissionMode::Ask,
                isolate_plugins: false, created_at: 1_700_000_000_000,
            }),
            members: vec![Member::new(team, lead, !direct)],
            messages: Arc::new((0..128).map(row).collect()),
            ..Default::default()
        };
        if direct {
            app.snap.assistant = Some(view);
        } else {
            app.snap.teams.push(view);
            app.go(Route::Team(team.into()));
        }
        // The retiring row is taller than its replacement. A one-frame error in
        // the window offset produces a visible jump in the opposite direction.
        rows(&mut app)[96].text.push_str("\nA\nB\nC");
        let mut h = Harness::builder()
            .with_size(vec2(1100., 850.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(move |ui, app: &mut JarvisApp| {
                if direct {
                    crate::home::home(app, ui);
                } else {
                    let view = app.snap.teams[0].clone();
                    crate::chat::chat(app, ui, &view);
                }
            }, app);
        let step = |h: &mut Harness<'_, JarvisApp>, frame: u32| {
            h.input_mut().time = Some(2. + f64::from(frame) / 120.);
            h.step();
        };
        for frame in 0..64 {
            step(&mut h, frame);
        }
        let reading = change == Change::ReadHistory;
        let tracked = if reading {
            h.get_by_label_contains("Live row 96").scroll_to_me();
            for frame in 64..80 {
                step(&mut h, frame);
            }
            "Live row 96\nA\nB\nC"
        } else {
            "Live row 126"
        };
        let start = painted_top(&h, tracked);
        let (mut y, mut peak, mut reverse, mut moving) = (start, 0_f32, 0_f32, 0);
        if change != Change::Grow {
            rows(h.state_mut()).push(row(128));
        }
        for frame in 80..160 {
            // Simulate snapshots that grow the same assistant message in place.
            if change != Change::Append && matches!(frame, 80 | 88 | 96) {
                rows(h.state_mut()).last_mut().unwrap().text.push_str("\nFirst part\nSecond part");
            }
            step(&mut h, frame);
            let next = painted_top(&h, tracked);
            peak = peak.max((next - y).abs());
            reverse = reverse.max(next - y);
            moving += usize::from(next != y);
            y = next;
        }
        let distance = start - y;
        eprintln!("{team}/{change:?} at 120 Hz: travel {distance}, peak {peak}, reverse {reverse}, {moving} moving frames");
        if reading {
            assert!(distance.abs() <= 1. && peak <= 1.);
        } else {
            assert!(distance > 35., "did not follow the latest reply");
            assert!(reverse <= 1., "the retained row flashed up and bounced back");
            assert!(peak < distance * 0.2 && moving >= 8, "the transcript jumped in whole lines");
            // Home also shows a one-line unread preview above the transcript.
            // Require exactly one match below the row we tracked throughout.
            let label = if change == Change::Grow { "Live row 127" } else { "Live row 128" };
            let boundary = h.get_by_label(tracked).rect().bottom();
            let mut replies = h.query_all_by_label_contains(label)
                .filter(|node| node.rect().top() > boundary);
            let last = replies.next().expect("missing reply in the transcript");
            assert!(replies.next().is_none(), "duplicated reply in the transcript");
            assert!(last.rect().bottom() <= 850.);
        }
    }

    #[test]
    fn direct_append() { observe(DIRECT, Change::Append); }
    #[test]
    fn team_append() { observe(PROJECT, Change::Append); }
    #[test]
    fn direct_growing_reply() { observe(DIRECT, Change::Grow); }
    #[test]
    fn team_growing_reply() { observe(PROJECT, Change::Grow); }
    #[test]
    fn reader_stays_on_first_loaded_message() {
        observe(DIRECT, Change::ReadHistory);
        observe(PROJECT, Change::ReadHistory);
    }
}

#[cfg(test)]
#[test]
fn focused_home_arrival_keeps_the_viewport_stable_through_the_read_receipt() {
    use egui_kittest::{kittest::Queryable, Harness};
    use jarvis_core::{assistant, supervisor::Supervisor};

    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::new(
        dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), std::sync::Arc::new(|_| None),
    );
    let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
    let team = assistant::ensure(&mut app.store, dir.path()).unwrap().id;
    for n in 0..128 {
        app.store.post_display_message(&team, assistant::NAME, USER, &format!("Focus row {n}")).unwrap();
    }
    app.refresh();
    app.mark_read(&team);
    app.refresh();
    assert!(app.unread_for_user(&team).is_empty());
    let mut h = Harness::builder()
        .with_size(vec2(940., 850.))
        .with_context_setup(crate::theme::install)
        .build_ui_state(|ui, app: &mut JarvisApp| crate::home::home(app, ui), app);
    let step = |h: &mut Harness<'_, JarvisApp>, frame: u32| {
        h.input_mut().focused = true;
        h.input_mut().time = Some(2. + f64::from(frame) / 120.);
        h.step();
    };
    let receive = |h: &mut Harness<'_, JarvisApp>, text: &str| {
        let reply = h.state().store.post_display_message(&team, assistant::NAME, USER, text).unwrap();
        h.state_mut().refresh();
        let card = crate::home::push_items(h.state()).into_iter()
            .find(|item| item.key.ends_with(&reply.id)).expect("missing notification");
        (reply.id, card.title)
    };
    for frame in 0..64 {
        step(&mut h, frame);
    }
    let before = live_arrivals::painted_top(&h, "Focus row 126");
    let (_, title) = receive(&mut h, "New message while following");
    let (mut y, mut peak, mut reverse, mut previews) = (before, 0_f32, 0_f32, 0);
    for frame in 64..144 {
        step(&mut h, frame);
        let next = live_arrivals::painted_top(&h, "Focus row 126");
        peak = peak.max((next - y).abs());
        reverse = reverse.max(next - y);
        previews += usize::from(h.query_by_label(&title).is_some());
        y = next;
    }
    h.state_mut().refresh();
    assert!(h.state().unread_for_user(&team).is_empty(), "read position was not persisted");
    let travel = before - y;
    eprintln!("Focused home at 120 Hz: travel {travel}, peak {peak}, reverse {reverse}, {previews} preview frames");

    h.get_by_label("Focus row 104").scroll_to_me();
    for frame in 144..168 {
        step(&mut h, frame);
    }
    let (hidden, title) = receive(&mut h, "New message while reading history");
    for frame in 168..224 {
        step(&mut h, frame);
    }
    h.state_mut().refresh();
    assert_eq!(h.state().unread_for_user(&team).last().unwrap().id, hidden);
    assert!(h.query_by_label(&title).is_some(), "hidden reply needs its notification card");
    assert!(crate::home::push_items(h.state()).iter().any(|item| item.key.ends_with(&hidden)));
    assert!(travel > 35. && peak < travel * 0.2 && reverse <= 1., "the viewport jumped");
    assert_eq!(previews, 0, "a foreground reply displaced the same conversation");
}
