//! The conversation: a transcript under a day rail, and the composer at the bottom.
//! Used for the talk with Anton on the home page and for each team's conversation.

use crate::app::JarvisApp;
use crate::language::Words;
use crate::motion;
use crate::theme::{self, *};
use egui::{vec2, CornerRadius, Margin, RichText, Sense, Stroke};
use jarvis_core::model::*;
use std::path::PathBuf;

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
    let page = app.reading.page(team)?;
    let words = crate::language::Words::new(&app.prefs.ui_language);
    if ui.add(ghost(words.text("Latest message"))).clicked() {
        app.reading.latest();
        return None;
    }
    Some(page)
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
    let g = p.layout_no_wrap(label, medium(12.0), pal().ink2);
    let wk = p.layout_no_wrap(week, egui::FontId::proportional(12.0), pal().ink3);
    let y = rect.center().y;
    let lw = g.size().x;
    let ww = wk.size().x;
    p.galley(egui::pos2(rect.left(), y - g.size().y / 2.0), g, pal().ink2);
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
    if m.from == USER {
        "Du".into()
    } else if m.from == "lead" {
        lead_name.to_string()
    } else if m.from == jarvis_core::level0::SENDER {
        "Anton".into()
    } else if m.from == jarvis_core::assistant::DISCORD {
        "Discord".into()
    } else {
        m.from.clone()
    }
}

/// Makes "team/member" paths in an instant answer read like Swedish:
/// "demoatlas/tester: Bygger" becomes "tester i demoatlas: Bygger".
pub fn humanize_answer(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for part in text.split_inclusive(|c: char| c.is_whitespace()) {
        let word = part.trim_end();
        out.push_str(&humanize_word(word));
        out.push_str(&part[word.len()..]);
    }
    out
}

fn humanize_word(word: &str) -> String {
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
    let valid = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    let mut parts = core.split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(team), Some(member), None) if valid(team) && valid(member) => format!("{lead}{member} i {team}{tail}"),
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
    if ui.add_enabled(!sending, button).clicked() {
        let id = egui::Id::unique(("composer",key)).with("selection");
        let body = jarvis_core::quick::strip_marker(&m.text).unwrap_or(&m.text);
        let sample: String = body.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(140).collect();
        ui.data_mut(|d| {
            let saved = d.get_temp::<Selection>(id).and_then(|s| s.saved);
            d.insert_temp(id, Selection { message:m.clone(),quote:format!("{name}: {sample}"),saved });
            d.insert_temp(id.with("new"),true);
        });
    }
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
                let first = self.tail.as_ref()
                    .and_then(|id| messages.iter().rposition(|msg| msg.id == *id))
                    .map_or(messages.len() - 1, |i| i + 1);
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

/// Give search results, channels and the live conversation separate scroll and
/// layout state. Only programmatic offsets need an instant correction. Manual
/// wheel and touch input still use egui's normal scrolling physics.
pub(crate) fn transcript_scroll(
    ui: &mut egui::Ui,
    scope: impl egui::AsIdSalt,
    scroll: egui::ScrollArea,
    show: impl FnOnce(&mut egui::Ui),
) {
    ui.push_id(scope, |ui| {
        scroll
            .animated(false)
            .wheel_scroll_multiplier(vec2(1., 2.15))
            .show(ui, show);
    });
}

#[derive(Clone)]
struct ReadingAnchor {
    message: String,
    // Relative to the content, so actual scrolling never counts as a layout change.
    top: f32,
}

#[cfg(test)]
mod reading_position {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};

    fn row(index: usize) -> Message {
        Message {
            id: format!("row-{index}"),
            team_id: jarvis_core::assistant::ID.into(),
            from: "lead".into(),
            to: USER.into(),
            text: format!("Reading {index}"),
            created_at: 1_700_000_000_000,
        }
    }

    fn history() -> Harness<'static, Vec<Message>> {
        fn show(ui: &mut egui::Ui, rows: &mut Vec<Message>) {
            let scroll = egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .stick_to_bottom(true);
            transcript_scroll(ui, "home", scroll, |ui| {
                let messages = rows.iter().collect::<Vec<_>>();
                transcript(ui, &messages, "Anton", "home", Words::new("en"));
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
        // They need separate rails even where the displayed labels match.
        let dates = [1_484_481_600_000, 1_673_784_000_000, 1_673_956_800_000];
        assert_eq!(theme::day_rail(dates[0]), theme::day_rail(dates[1]));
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

/// The transcript: one block per message, a day rail where the day changes.
/// `lead_name` is what the lead is called here ("Anton" on the home page).
/// Return true only if the end of the latest reply to the owner is in view.
pub fn transcript(ui: &mut egui::Ui, msgs: &[&Message], lead_name: &str, composer_key: &str, words: Words) -> bool {
    // Lay out a bounded window even when a long conversation updates many times a second.
    let Some(last) = msgs.last() else { return false };
    let key = ui.scope_id().with(("history", &last.team_id, lead_name));
    let anchor_id = key.with("reading");
    let (count, previous) = ui.data(|d| {
        (d.get_temp::<usize>(key).unwrap_or(PAGE), d.get_temp::<ReadingAnchor>(anchor_id))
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
    if start > 0 && ui.add(ghost(words.text("Show earlier messages"))).clicked() {
        // Change the window on the next pass so the final page also accounts
        // for the disappearing button when measuring the old row.
        ui.data_mut(|d| d.insert_temp(key, msgs.len() - start + PAGE));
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
    let mut visible = None;
    let mut correction = 0.;
    for (index, m) in msgs.iter().enumerate() {
        // Different years can share the same displayed weekday and date.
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
        if let Some(anchor) = previous.as_ref().filter(|a| a.message == m.id) {
            correction = anchor.top - (top - origin);
        }
        let t = if index < static_rows { 1. } else { progress[index - static_rows] };
        let offset = vec2(0., 22. * (1. - t));
        motion::shifted(ui, t, offset, |ui| message(ui, m, lead_name, composer_key, words));
        if visible.is_none() && ui.min_rect().bottom() > clip.top() && top < clip.bottom() {
            visible = Some((&m.id, top - origin));
        }
        if m.to == USER && m.from != USER {
            let end = ui.min_rect().bottom() + offset.y;
            reply_visible = t > 0. && end > clip.top() && end <= clip.bottom() + 1.;
        }
    }
    if correction.abs() > 0.5 {
        ui.data_mut(|d| d.remove::<ReadingAnchor>(anchor_id));
        ui.scroll_with_delta(vec2(0., correction));
        ui.ctx().request_discard("Keep the visible message in place");
        return false; // The temporarily shifted frame must not mark a reply as read.
    }
    // ScrollArea places a margin frame between the viewport and its content.
    let reading = ui.stack().contained_in(egui::UiKind::ScrollArea)
        && ui.min_rect().bottom() > clip.bottom() + 1.;
    if let Some((id, top)) = visible.filter(|_| reading) {
        ui.data_mut(|d| d.insert_temp(anchor_id, ReadingAnchor { message: id.clone(), top }));
    } else if previous.is_some() {
        ui.data_mut(|d| d.remove::<ReadingAnchor>(anchor_id));
    }
    reply_visible
}

fn message(ui: &mut egui::Ui, m: &Message, lead_name: &str, key: &str, words: Words) {
    let mine = m.from == USER;
    // Approved Discord suggestions and owner-related messages in Anton's direct chat are
    // shown in the normal reading style, not as dim internal agent chatter.
    let internal = m.team_id != jarvis_core::assistant::ID && m.from != USER && m.to != USER && m.to != EVERYONE;
    ui.add_space(S2);
    if mine {
        // The owner's own words: a quiet tinted block on the right, like a note in the margin.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            let max_w = (ui.available_width() * 0.8).max(200.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                egui::Frame::new()
                    .fill(pal().sunken)
                    .corner_radius(CornerRadius { nw: 20, ne: 20, sw: 20, se: 5 })
                    .inner_margin(Margin::symmetric(18, 12))
                    .show(ui, |ui| {
                        ui.set_max_width(max_w);
                        ui.add(egui::Label::new(RichText::new(&m.text).size(16.0).color(pal().ink)).wrap().selectable(true));
                    });
                let to = if m.to == EVERYONE { "till hela teamet".to_string() } else if m.to == "lead" || m.team_id == jarvis_core::assistant::ID { String::new() } else { format!("till {}", m.to) };
                let meta = [theme::ago(m.created_at), to].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    ui.label(RichText::new(meta).size(12.0).color(pal().ink3));
                    select_message(ui,key,m,words.text("You"),words);
                });
            });
        });
        return;
    }
    // Everyone else: name and time on one line, the text under it on the page. No bubble.
    let who = speaker(m, lead_name);
    // A quick answer from the side channel carries a marker; strip it from historical messages.
    let quick = jarvis_core::quick::strip_marker(&m.text);
    let instant = quick.is_some() || m.from == jarvis_core::level0::SENDER;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if who == "Anton" {
            let (r,_) = ui.allocate_exact_size(vec2(42.,36.),Sense::hover());
            crate::horizon::paint(ui.painter(),r.center(),60.);
        }
        let color = if m.from == "lead" || m.from == jarvis_core::level0::SENDER { pal().ink } else { name_color(&m.from) };
        ui.label(RichText::new(&who).font(semibold(14.0)).color(color));
        if internal || m.to == EVERYONE {
            let to = if m.to == EVERYONE { "till alla".to_string() } else { format!("till {}", m.to) };
            ui.label(RichText::new(to).size(12.0).color(pal().ink3));
        }
        ui.label(RichText::new(theme::ago(m.created_at)).size(12.0).color(pal().ink3));
        select_message(ui,key,m,&who,words);
    });
    let (font, color) = if internal { (egui::FontId::proportional(14.0), pal().ink2) } else { (reading_font(20.0), pal().ink) };
    let body = if instant { humanize_answer(quick.unwrap_or(&m.text)) } else { m.text.clone() };
    ui.add(egui::Label::new(answer_layout(&body, font, color, internal)).wrap().selectable(true));
}

/// Rich text stays selectable. Only consume paired emphasis markers outside code.
fn answer_layout(body: &str, font: egui::FontId, ink: egui::Color32, internal: bool) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut code = false;
    let mut append = |text: &str, strong: bool, mono: bool| {
        let font_id = if mono { egui::FontId::monospace(16.0) }
            else if strong { semibold(font.size) } else { font.clone() };
        job.append(text, 0., egui::TextFormat {
            font_id, color: ink, line_height: (!internal).then_some(29.), ..Default::default()
        });
    };
    for line in body.split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            code = !code;
            continue;
        }
        if code {
            append(line, false, true);
            continue;
        }
        let title = ["### ", "## ", "# "].iter().find_map(|s| line.strip_prefix(s));
        let mut rest = title.unwrap_or(line);
        if let Some(item) = rest.strip_prefix("- ").or_else(|| rest.strip_prefix("* ")) {
            append("•  ", false, false);
            rest = item;
        }
        while let Some(i) = rest.find(['*', '`']) {
            let marker = if rest[i..].starts_with("**") { "**" } else if rest[i..].starts_with('`') { "`" } else {
                append(&rest[..i+1], title.is_some(), false);
                rest = &rest[i+1..];
                continue;
            };
            let tail = &rest[i+marker.len()..];
            let Some((inside, after)) = tail.split_once(marker) else { break };
            append(&rest[..i], title.is_some(), false);
            append(inside, marker == "**", marker == "`");
            rest = after;
        }
        append(rest, title.is_some(), false);
    }
    job
}

/// The message as it is sent: delegates to canonical `jarvis_core::uploads::with_attachments`.
pub fn with_attachments(text: &str, files: &[PathBuf]) -> String {
    jarvis_core::uploads::with_attachments(text.trim(), files)
}

/// What the composer wants done this frame.
pub struct Sent {
    pub text: String,
    pub files: Vec<PathBuf>,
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
    if let Some(sel) = &mut selection {
        if ui.data_mut(|d| d.remove_temp::<bool>(id.with("new"))).unwrap_or(false) {
            if let Some(saved) = sel.saved.take() { *draft = saved; }
            if sel.message.from == USER {
                sel.saved = Some(std::mem::replace(draft,sel.message.text.clone()));
            }
            ui.data_mut(|d| d.insert_temp(id,sel.clone()));
            focus(ui.ctx(),key);
        }
        let cancel = ui.horizontal(|ui| {
            let cancel = ui.add_enabled(!sending, ghost(words.text("Cancel"))).clicked();
            let caption = if sel.saved.is_some() {
                words.text("Editing only changes the history").to_owned()
            } else { format!("{} · {}",words.text("Reply"),sel.quote) };
            ui.add(egui::Label::new(RichText::new(caption).size(14.).color(pal().ink2)).truncate());
            cancel
        }).inner;
        if cancel {
            if let Some(saved) = sel.saved.take() { *draft = saved; }
            ui.data_mut(|d| d.remove::<Selection>(id));
            return None;
        }
    }
    let editing = selection.as_ref().is_some_and(|s| s.saved.is_some());
    let files = if editing { Vec::new() } else { app.attachments.get(key).cloned().unwrap_or_default() };
    // Files dropped on the window go with the next message (deduped via canonical uploads helper).
    let dropped: Vec<PathBuf> = ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
    if !editing && !dropped.is_empty() {
        jarvis_core::uploads::push_unique(app.attachments.entry(key.to_string()).or_default(), dropped);
    }
    let hovering_file = ui.input(|i| !i.raw.hovered_files.is_empty());
    let focused = ui.ctx().memory(|m| m.has_focus(field_id));
    let mut send = false;
    let focus = motion::ease_out(motion::hover(ui.ctx(), field_id.with("focus"), focused));
    let edge = if hovering_file { pal().blue } else { theme::mix(pal().border, pal().accent_ink, focus) };
    egui::Frame::new()
        .fill(pal().raised)
        .shadow(egui::Shadow { offset: [0, 3], blur: 12, spread: 0, color: egui::Color32::from_black_alpha(14) })
        .stroke(Stroke::new(1.0, edge))
        .corner_radius(CornerRadius::same(30))
        .inner_margin(Margin { left: 14, right: 10, top: 10, bottom: 8 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if hovering_file {
                ui.label(RichText::new(words.text("Drop the file here")).size(14.0).color(pal().blue));
            }
            // Attached files as small chips, each with a way to take it back.
            if !files.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    let mut remove = None;
                    for (i, f) in files.iter().enumerate() {
                        let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| f.display().to_string());
                        egui::Frame::new().fill(pal().sunken).corner_radius(CornerRadius::same(R_SM)).inner_margin(Margin { left: 8, right: 4, top: 2, bottom: 2 }).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(RichText::new(format!("\u{E39A} {name}")).size(12.0).color(pal().ink)).on_hover_text(f.display().to_string());
                                if ui.add_enabled(!app.file_in_flight(key, f), egui::Button::new(RichText::new("\u{E4F6}").size(12.0).color(pal().ink2)).frame(false)).on_hover_text(words.text("Remove attachment")).clicked() {
                                    remove = Some(i);
                                }
                            });
                        });
                    }
                    if let Some(i) = remove {
                        if let Some(v) = app.attachments.get_mut(key) {
                            v.remove(i);
                        }
                    }
                });
                ui.add_space(S1);
            }
            // Enter sends; take the key before the text box turns it into a newline.
            if focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                send = true;
            }
            if let Some(to) = to {
                ui.label(RichText::new(to).size(12.0).color(pal().ink2));
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if !editing && icon_button(ui, "\u{E39A}", words.text("Attach file")).clicked() {
                    if let Some(picked) = rfd::FileDialog::new().set_title(words.text("Attach file")).pick_files() {
                        jarvis_core::uploads::push_unique(app.attachments.entry(key.to_string()).or_default(), picked);
                    }
                }
                let tail = if editing { 140. } else if voice { 90.0 } else { 49.0 };
                let field = ui.add(egui::TextEdit::multiline(draft)
                    .id(field_id)
                    .hint_text(RichText::new(hint).color(pal().ink3))
                    .font(egui::FontId::proportional(16.0))
                    .desired_rows(1)
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width((ui.available_width()-tail).max(64.0))
                    .frame(egui::Frame::NONE))
                    .on_hover_text(words.text("Enter to send · Shift+Enter for a new line"));
                crate::text_menu::attach(field, draft);
                if editing {
                    if sending {
                        ui.add(egui::Spinner::new().size(20.0));
                    } else {
                        send |= ui.add_enabled(!draft.trim().is_empty(), egui::Button::new(words.text("Save changes"))).clicked();
                    }
                    return;
                }
                if voice { mic_button(app,ui,voice_team); }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if sending {
                        ui.add(egui::Spinner::new().size(20.0)).on_hover_text(words.text("Sending…"));
                        return;
                    }
                    let can = !draft.trim().is_empty() || !files.is_empty();
                    let ready = motion::ease_out(motion::hover(ui.ctx(), field_id.with("ready"), can));
                    let button = egui::Button::new("")
                        .min_size(vec2(40.0, 40.0))
                        .corner_radius(CornerRadius::same(20))
                        .stroke(Stroke::NONE)
                        .fill(theme::mix(pal().accent, pal().accent_ink, ready));
                    let response = ui.scope(|ui| {
                        ui.visuals_mut().disabled_alpha = 0.88;
                        ui.add_enabled(can, button)
                    }).inner;
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, can, format!("{} \u{E396}",words.text("Send"))));
                    let center = response.rect.center();
                    let lift = motion::hover(ui.ctx(), response.id, response.hovered() && can);
                    let ink = pal().on_accent;
                    ui.painter().arrow(center + vec2(0.0, 7.0 - lift), vec2(0.0, -14.0), Stroke::new(2.0, ink));
                    if response.on_hover_text(words.text("Send")).on_disabled_hover_text(words.text("Type a message or attach a file")).clicked() {
                        send = true;
                    }

                });
            });
        });
    if !sending && send && (!draft.trim().is_empty() || !files.is_empty()) {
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
        return Some(Sent { text, files });
    }
    None
}

/// After a message went out: empty the field and the attachments, keep the focus.
pub fn clear(app: &mut JarvisApp, ui: &egui::Ui, key: &str, draft: &mut String) {
    draft.clear();
    clear_selection(ui.ctx(), key);
    app.attachments.remove(key);
    ui.ctx().memory_mut(|m| m.request_focus(egui::Id::unique(("composer", key))));
}

/// Moves the keyboard to the selected composer.
pub fn focus(ctx: &egui::Context, key: &str) {
    ctx.memory_mut(|m| m.request_focus(egui::Id::unique(("composer", key))));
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

/// Talk instead of typing: click to talk, click again to send. A ring follows your voice.
pub fn mic_button(app: &mut JarvisApp, ui: &mut egui::Ui, target_team: Option<&str>) {
    use crate::voice::Phase;
    let phase = app.services.voice.phase.clone();
    let key = app.prefs.voice_key.clone();
    let who = if target_team.is_some() { "leaden" } else { "Anton" };
    let hands_free = app.services.voice.is_conversation();
    let tip = match phase {
        Phase::Idle => format!("Prata med {who}: klicka, eller håll {key}"),
        Phase::Listening(_) if hands_free => Words::new(&app.prefs.ui_language).text("End voice mode").into(),
        Phase::Listening(_) => "Lyssnar… klicka för att skicka".into(),
        // The first time, the local speech model may still be downloading.
        Phase::Transcribing => match crate::voice::download_status() {
            crate::voice::DownloadState::Running { step, .. } => step,
            _ => "Skriver ner det du sa…".into(),
        },
    };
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
            Phase::Listening(_) => crate::services::stop_listening(app),
            Phase::Transcribing => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachments_travel_as_paths_under_the_text() {
        assert_eq!(with_attachments("  hej ", &[]), "hej");
        let one = with_attachments("Titta på loggen", &[PathBuf::from(r"K:\logs\crash.txt")]);
        assert_eq!(one, "Titta på loggen\nBifogad fil: K:\\logs\\crash.txt");
        let two = with_attachments("", &[PathBuf::from(r"K:\logs\a.png"), PathBuf::from(r"K:\logs\b.png")]);
        assert_eq!(two, "Bifogad fil: K:\\logs\\a.png\nBifogad fil: K:\\logs\\b.png");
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
        assert_eq!(
            humanize_answer("demoatlas/tester: Bygger modellrouter\nnetcode/lead: väntar"),
            "tester i demoatlas: Bygger modellrouter\nlead i netcode: väntar"
        );
        assert_eq!(humanize_answer("Skicka filen till K:\\Jarvis\\data eller se https://datorn/x/y"), "Skicka filen till K:\\Jarvis\\data eller se https://datorn/x/y", "file and web paths are untouched");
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

    fn painted_top(h: &Harness<'_, JarvisApp>, body: &str) -> f32 {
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
            let last = h.get_by_label_contains(if change == Change::Grow { "Live row 127" } else { "Live row 128" });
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
