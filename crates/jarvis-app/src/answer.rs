//! An answer as formatted text: headings, lists, tables, quotes, links and code.
//! `markdown` reads the text once per message. Drawing reuses that until the text changes.

mod markdown;

/// The words of an answer without markup.
pub fn plainly(text: &str) -> String {
    markdown::parse(text).iter().map(markdown::plain).collect::<Vec<_>>().join("\n")
}

use crate::language::current;
use crate::theme::*;
use egui::text::{LayoutJob, TextFormat};
use egui::text_selection::LabelSelectionState;
use egui::{pos2, vec2, Color32, CornerRadius, FontId, Galley, Margin, Pos2, Rect, Response, RichText, Role, Sense, Stroke, Ui, WidgetInfo};
use jarvis_core::threads::links::target;
use markdown::{safe, Align, Block, Heights, Inline, Item, Link, Parts, Table, Tint, PART};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};


/// Parts this close to the view are drawn. The transcript does the same with whole messages.
const NEAR: f32 = 200.;
/// Between two paragraphs.
const GAP: f32 = 12.;
/// Air on each side of a table cell.
const CELL: egui::Vec2 = vec2(12., 8.);
/// How long a copy button says that it is done.
const COPIED: f64 = 1.6;

#[cfg(test)]
thread_local! {
    pub(crate) static PARSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static DRAWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The length of all text that was laid out and painted.
    pub(crate) static LETTERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Doc {
    blocks: Vec<Block>,
    heights: Heights,
}

/// The latest text of each message and what it was read as.
#[derive(Clone, Default)]
struct Docs(HashMap<String, (u64, Arc<Doc>)>);

fn doc(ctx: &egui::Context, id: &str, text: &str) -> Arc<Doc> {
    let hash = egui::util::hash(text);
    ctx.data_mut(|d| {
        let docs = &mut d.get_temp_mut_or_default::<Docs>(egui::Id::unique("answers")).0;
        if let Some((_, doc)) = docs.get(id).filter(|(same, _)| *same == hash) { return doc.clone(); }
        #[cfg(test)]
        PARSED.set(PARSED.get() + 1);
        let before = docs.remove(id);
        if docs.len() >= 1_000 { docs.clear(); }
        let blocks = markdown::parse(text);
        let mut heights = (0, vec![None; blocks.len()]);
        // An answer that is being written only changes at its end, so what is above it need not be drawn again.
        if let Some((_, old)) = before {
            let known = old.heights.lock().unwrap();
            heights.0 = known.0;
            for (((new, height), old), known) in blocks.iter().zip(&mut heights.1).zip(&old.blocks).zip(&known.1) {
                if new != old { break; }
                *height = *known;
            }
        }
        let doc = Arc::new(Doc { heights: Mutex::new(heights), blocks });
        docs.insert(id.to_owned(), (hash, doc.clone()));
        doc
    })
}

/// Glyphs do not say which link they belong to, and right-to-left text has more glyphs than
/// characters. So the text of each link gets a line height that is smaller by a few of these.
const MARK: f32 = 1. / 16_384.;

fn mark(link: usize) -> usize {
    link % 64 + 1
}

/// Where each link is, one part per row.
fn places(galley: &Galley, links: usize) -> Vec<Vec<Rect>> {
    let mut parts: Vec<Vec<Rect>> = vec![Vec::new(); links];
    let mut near = 0_usize;
    for row in &galley.rows {
        let mut last = None;
        for glyph in &row.glyphs {
            // Without a line height of its own, the text has that of its font.
            let whole = if (glyph.line_height - glyph.font_height).abs() < 0.01 { glyph.font_height } else { glyph.line_height.ceil() };
            let found = ((whole - glyph.line_height) / MARK).round() as usize;
            if found == 0 || found > 64 { last = None; continue; }
            let Some(n) = (near.saturating_sub(32)..links.min(near + 33)).find(|&n| mark(n) == found) else { continue };
            near = n;
            let left = row.pos.x + glyph.pos.x;
            let rect = Rect::from_x_y_ranges(left..=left + glyph.advance_width, row.rect().y_range());
            if last == Some(n) { let part = parts[n].last_mut().unwrap(); *part = part.union(rect); } else { parts[n].push(rect); }
            last = Some(n);
        }
    }
    parts
}

#[derive(Clone, Copy)]
struct Style { size: f32, line: Option<f32>, ink: Color32, bold: bool }

impl Style {
    fn job(&self, ui: &Ui, text: &Inline) -> LayoutJob {
        let mut job = LayoutJob::default();
        let mut links = text.links.iter().enumerate().peekable();
        let mut at = 0;
        for (range, style) in &text.spans {
            let mut from = range.start;
            // A link may start or end inside a style.
            while from < range.end {
                while links.next_if(|(_, l)| l.chars.end <= at).is_some() {}
                let next = links.peek().copied();
                let inside = next.is_some_and(|(_, l)| l.chars.start <= at);
                let left = next.map(|(_, l)| if inside { l.chars.end - at } else { l.chars.start - at });
                let rest = &text.text[from..range.end];
                let part = left.and_then(|n| rest.char_indices().nth(n)).map_or(rest, |(byte, _)| &rest[..byte]);
                let mut format = self.format(*style, inside);
                let link = next.filter(|_| inside);
                if link.is_some_and(|(_, l)| target(&l.url).is_some()) {
                    // A conversation in this window, not a page on the web.
                    format.font_id = medium(self.size);
                }
                if let Some((n, _)) = link {
                    let line = format.line_height.unwrap_or_else(|| ui.fonts_mut(|fonts| fonts.row_height(&format.font_id)));
                    format.line_height = Some(line - mark(n) as f32 * MARK);
                }
                job.append(&shorten(ui.ctx(), part), 0., format);
                at += part.chars().count();
                from += part.len();
            }
        }
        job
    }

    fn format(&self, style: u8, link: bool) -> TextFormat {
        let on = |flag| style & flag != 0;
        let color = if link { pal().accent_ink } else { self.ink };
        let code = on(markdown::CODE);
        TextFormat {
            font_id: if code { FontId::monospace(if self.size > 16. { 16. } else { self.size.min(14.) }) }
                else if self.bold || on(markdown::BOLD) { semibold(self.size) }
                else { reading_font(self.size) },
            color,
            line_height: self.line,
            italics: on(markdown::ITALIC),
            strikethrough: if on(markdown::STRIKE) { Stroke::new(1., color) } else { Stroke::NONE },
            background: if code { pal().sunken } else { Color32::TRANSPARENT },
            background_margin: if code { Margin::symmetric(4, 0) } else { Margin::ZERO },
            background_corner_radius: if code { CornerRadius::same(4) } else { CornerRadius::ZERO },
            ..Default::default()
        }
    }
}

fn shape(ui: &Ui, style: Style) -> u64 {
    egui::util::hash((ui.available_width().to_bits(), ui.ctx().pixels_per_point().to_bits(), style.size.to_bits()))
}

/// These cannot be seen. A few of them before and after the "…" of a cut text say which one it is.
const DIGITS: [char; 10] = ['\u{2061}', '\u{2062}', '\u{2063}', '\u{2064}', '\u{206A}', '\u{206B}', '\u{206C}', '\u{206D}', '\u{206E}', '\u{206F}'];
const TAG: usize = 4;

fn digit(c: char) -> bool {
    DIGITS.contains(&c)
}

/// What each text that was cut in this pass goes on with. Only kept while something is selected.
#[derive(Default)]
struct Cuts(Vec<String>);

impl egui::Plugin for Cuts {
    fn debug_name(&self) -> &'static str {
        "Cuts"
    }

    fn on_begin_pass(&mut self, _: &mut Ui) {
        self.0.clear();
    }

    fn output_hook(&mut self, _: &egui::Context, output: &mut egui::FullOutput) {
        if self.0.is_empty() { return; }
        for command in &mut output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) | egui::OutputCommand::TextSelectionSettled(text) = command {
                *text = self.whole(text);
            }
        }
    }
}

impl Cuts {
    /// The selected text with all that was cut from it.
    fn whole(&self, selected: &str) -> String {
        let find = |tag: &str| (tag.chars().count() == TAG)
            .then(|| tag.chars().fold(0, |n, c| n * 10 + DIGITS.iter().position(|d| *d == c).unwrap_or(0)))
            .and_then(|n| self.0.get(n)).map(String::as_str).filter(|text| !text.is_empty());
        let split = |text: &str| text.len() - text.trim_start_matches(digit).len();
        let mut out = String::new();
        let mut rest = selected;
        while let Some(at) = rest.find(digit) {
            let (before, tagged) = rest.split_at(at);
            let (tag, after) = tagged.split_at(split(tagged));
            if let Some(after) = after.strip_prefix('…') {
                let (last, after) = after.split_at(split(after));
                out += before;
                out += find(tag).or_else(|| find(last)).unwrap_or("…");
                rest = after;
            } else {
                // The selection begins or ends beside the "…".
                let begins = out.is_empty() && before == "…";
                out += find(tag).filter(|_| begins).unwrap_or(before);
                rest = after;
            }
        }
        out + rest
    }
}

/// What stands for text that is too long to lay out. A selection that passes it copies all of it.
fn cut(ctx: &egui::Context, text: &str) -> String {
    let text = if selecting(ctx) { text.to_owned() } else { String::new() };
    let plugin = ctx.plugin_or_default::<Cuts>();
    let mut cuts = plugin.lock();
    let mut n = cuts.0.len();
    cuts.0.push(text);
    let mut tag = [DIGITS[0]; TAG];
    for place in tag.iter_mut().rev() {
        *place = DIGITS[n % 10];
        n /= 10;
    }
    let tag = String::from_iter(tag);
    format!("{tag}…{tag}")
}

fn has_cut(galley: &Galley) -> bool {
    // Only long texts are cut.
    galley.text().len() > RUN && galley.text().contains(digit)
}

/// The text of a label as it is seen.
fn seen(galley: &Galley) -> Cow<'_, str> {
    if has_cut(galley) { galley.text().replace(digit, "").into() } else { galley.text().into() }
}

/// A screen reader also gets each row letter by letter, in pieces.
fn clean_rows(ctx: &egui::Context, label: egui::Id, galley: &Galley) {
    // How many letters egui puts in a piece.
    const PIECE: usize = 255;
    for (n, row) in galley.rows.iter().enumerate().filter(|(_, row)| row.glyphs.iter().any(|glyph| digit(glyph.chr))) {
        for piece in 0..=row.glyphs.len() / PIECE {
            let id = label.with(n).with(piece);
            if ctx.has_accesskit_node(id) { ctx.accesskit_node_builder(id, clean); }
        }
    }
}

/// The signs stay as letters without length, so every place in the row is still right.
fn clean(piece: &mut egui::accesskit::Node) {
    let text = piece.value().unwrap_or_default().to_owned();
    let lengths: Vec<u8> = text.chars().map(|c| if digit(c) { 0 } else { c.len_utf8() as u8 }).collect();
    piece.set_character_lengths(lengths);
    piece.set_value(text.replace(digit, ""));
}

const RUN: usize = 10_000;

/// Without a space, text cannot be read past the first rows, for example encoded data. Such a
/// run is cut on screen, because laying out all of it stops the window. A copy has everything.
pub fn shorten<'a>(ctx: &egui::Context, text: &'a str) -> Cow<'a, str> {
    if text.len() <= RUN { return text.into(); }
    let ends = |c: char| c.is_ascii_whitespace() || !c.is_ascii();
    let mut out = String::new();
    for run in text.split_inclusive(ends) {
        let word = run.trim_end_matches(ends);
        if word.len() > RUN {
            out += &word[..RUN];
            out += &cut(ctx, &word[RUN..]);
            out += &run[word.len()..];
        } else {
            out += run;
        }
    }
    out.into()
}

/// The heights that were measured in this shape.
fn measured(heights: &Heights, shape: u64, count: usize) -> std::sync::MutexGuard<'_, (u64, Vec<Option<f32>>)> {
    let mut heights = heights.lock().unwrap();
    if heights.0 != shape || heights.1.len() != count { *heights = (shape, vec![None; count]); }
    heights
}

/// Holds the place of something out of view. Screen readers reach the whole answer.
fn skip(ui: &mut Ui, height: f32, text: impl Fn() -> String) {
    let (_, space) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    space.widget_info(|| WidgetInfo::labeled(Role::Label, true, text()));
}

/// Draws the answer `text` of message `id`. `quiet` is for talk between agents.
pub fn show(ui: &mut Ui, id: &str, text: &str, quiet: bool) {
    let doc = doc(ui.ctx(), id, text);
    let style = if quiet { Style { size: 14., line: None, ink: pal().ink2, bold: false } }
        else { Style { size: 16., line: Some(26.), ink: pal().ink, bold: false } };
    ui.push_id(("answer", id), |ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        let shape = shape(ui, style);
        blocks(ui, &doc.blocks, style, 0, shape, &doc.heights);
    });
}

/// Whether some text is selected. Its ends and everything between must be drawn, also out of view.
pub fn selecting(ctx: &egui::Context) -> bool {
    ctx.plugin_opt::<LabelSelectionState>().is_some_and(|state| state.lock().has_selection())
}

fn kept() -> egui::Id {
    egui::Id::unique("kept-for-selection")
}

/// Which heights in the window the selection has passed in the message that is drawn next.
/// Without it a selection keeps all of an answer.
pub fn keep(ctx: &egui::Context, part: Option<egui::Rangef>) {
    ctx.data_mut(|d| match part {
        Some(part) => { d.insert_temp(kept(), part); }
        None => d.remove::<egui::Rangef>(kept()),
    });
}

/// Text that is only laid out to be measured is not drawn in the next frame, and egui drops a
/// selection that ends in it. So dragging out of the view must not move the end there.
pub fn measure(ui: &mut Ui, top: f32) {
    if !near(ui, top, 0.) { ui.style_mut().interaction.multi_widget_text_select = false; }
}

/// A label that can be part of a selection even when it is out of view.
pub fn selectable(ui: &mut Ui, label: egui::Label) {
    let (at, galley, response) = label.selectable(true).layout_in_ui(ui);
    paint(ui, at, galley, &response, &[]);
}

/// A quiet button that copies `text` and says so.
pub fn copy_button(ui: &mut Ui, label: &str, text: impl FnOnce() -> String) {
    let id = ui.next_auto_id().with("copied");
    let now = ui.input(|i| i.time);
    let done = ui.data(|d| d.get_temp::<f64>(id)).is_some_and(|at| now - at < COPIED);
    let label = if done { current().text("Copied") } else { label };
    if ui.add(egui::Button::new(RichText::new(label).size(12.).color(pal().ink2)).frame(false)).clicked() {
        ui.copy_text(jarvis_core::threads::links::plain(&text()).into_owned());
        ui.data_mut(|d| d.insert_temp(id, now));
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(COPIED));
    }
}

fn near(ui: &Ui, top: f32, height: f32) -> bool {
    let within = |part: egui::Rangef| top + height >= part.min && top <= part.max;
    within(ui.clip_rect().y_range().expand(NEAR))
        || selecting(ui.ctx()) && ui.data(|d| d.get_temp::<egui::Rangef>(kept())).is_none_or(within)
}

/// A heading stands closer to what it is about than to what came before it.
fn gap(before: &Block, block: &Block) -> f32 {
    match (before, block) {
        (_, Block::Heading(..)) => 2. * GAP,
        (Block::Heading(..), _) => S2,
        _ => GAP,
    }
}

fn blocks(ui: &mut Ui, blocks: &[Block], style: Style, depth: usize, shape: u64, heights: &Heights) {
    let mut heights = measured(heights, shape, blocks.len());
    for (n, block) in blocks.iter().enumerate() {
        if n > 0 { ui.add_space(gap(&blocks[n - 1], block)); }
        let top = ui.cursor().top();
        if let Some(height) = heights.1[n].filter(|&height| !near(ui, top, height)) {
            skip(ui, height, || markdown::plain(block));
            continue;
        }
        #[cfg(test)]
        DRAWN.set(DRAWN.get() + 1);
        let height = ui.push_id(n, |ui| {
            if heights.1[n].is_none() { measure(ui, top); }
            draw(ui, block, style, depth);
        }).response.rect.height();
        heights.1[n] = Some(height);
    }
}

fn draw(ui: &mut Ui, block: &Block, style: Style, depth: usize) {
    match block {
        Block::Text(text) => paragraph(ui, text, style),
        Block::Heading(level, text) => {
            // One step above the text around it. Smaller headings are only heavier.
            let size = match (style.size > 14., level) { (true, 1 | 2) => 20., (true, _) | (false, 1) => 16., _ => 14. };
            let ink = if *level > 3 { pal().ink2 } else { style.ink };
            paragraph(ui, text, Style { size, line: style.line.map(|_| (size * 1.4).round()), ink, bold: true });
        }
        Block::Code { lang, code, tints, parts } => code_block(ui, lang, code, tints, parts),
        Block::Quote(inner, heights) => {
            let left = ui.cursor().left_top();
            indented(ui, S3 + 3., |ui| { let shape = shape(ui, style); blocks(ui, inner, Style { ink: pal().ink2, ..style }, depth, shape, heights) });
            let bar = Rect::from_min_max(left, pos2(left.x + 3., ui.min_rect().bottom()));
            ui.painter().rect_filled(bar, 1, pal().border);
        }
        Block::List(items, heights) => list(ui, items, heights, style, depth),
        Block::Table(t) => table(ui, t, style),
        Block::Rule => {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), S3), Sense::hover());
            ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1., pal().rule));
        }
    }
}

fn indented(ui: &mut Ui, by: f32, add: impl FnOnce(&mut Ui)) {
    let mut rect = ui.available_rect_before_wrap();
    // Deep nesting in a narrow window keeps room for the words.
    rect.min.x += by.min((rect.width() - 80.).max(0.));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), add);
}

fn paragraph(ui: &mut Ui, text: &Inline, style: Style) {
    let (at, galley, response) = egui::Label::new(style.job(ui, text)).wrap().selectable(true).layout_in_ui(ui);
    paint(ui, at, galley, &response, &text.links);
}

fn list(ui: &mut Ui, items: &[Item], heights: &Heights, style: Style, depth: usize) {
    let mut heights = measured(heights, shape(ui, style), items.len());
    let number = |item: &Item| item.number.map_or_else(|| if depth % 2 == 0 { "•" } else { "◦" }.to_owned(), |n| format!("{n}."));
    let format = Style { ink: pal().ink2, ..style }.format(0, false);
    let marks: Vec<_> = items.iter().map(|item| {
        let job = LayoutJob::single_section(number(item), format.clone());
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    }).collect();
    let room = marks.iter().map(|m| m.size().x).fold(style.size * 0.7, f32::max).ceil();
    for (n, (item, mark)) in items.iter().zip(marks).enumerate() {
        if n > 0 { ui.add_space(S1); }
        let start = ui.cursor().left_top();
        if let Some(height) = heights.1[n].filter(|&height| !near(ui, start.y, height)) {
            skip(ui, height, || markdown::plain_item(item));
            continue;
        }
        let at = start + vec2(room - mark.size().x, 0.);
        let height = mark.size().y;
        // The mark is text of its own, so a copied list keeps its numbers.
        let id = ui.scope_id().with(("mark", n));
        let drawn = ui.push_id(n, |ui| {
            if heights.1[n].is_none() { measure(ui, start.y); }
            let response = ui.interact(Rect::from_min_size(at, mark.size()), id, select_sense());
            paint(ui, at, mark, &response, &[]);
            indented(ui, room + S2, |ui| {
                if item.blocks.is_empty() { ui.add_space(height); }
                for (n, block) in item.blocks.iter().enumerate() {
                    if n > 0 { ui.add_space(gap(&item.blocks[n - 1], block)); }
                    #[cfg(test)]
                    DRAWN.set(DRAWN.get() + 1);
                    ui.push_id(n, |ui| draw(ui, block, style, depth + 1));
                }
            });
        });
        heights.1[n] = Some(drawn.response.rect.height());
    }
}

fn select_sense() -> Sense {
    Sense::click_and_drag() - Sense::FOCUSABLE
}

type Tints = [(std::ops::Range<usize>, Tint)];

fn code_block(ui: &mut Ui, lang: &str, code: &str, tints: &Tints, parts: &Parts) {
    let frame = egui::Frame::new().fill(pal().sunken).corner_radius(CornerRadius::same(R_SM)).inner_margin(Margin { left: 14, right: 14, top: 6, bottom: 12 });
    let id = ui.scope_id().with("code");
    let over = ui.ctx().read_response(id).is_some_and(|block| block.contains_pointer());
    let block = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                reveal(ui, id.with("copy"), over, |ui| copy_button(ui, current().text("Copy code"), || code.to_owned()));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(lang).size(12.).color(pal().ink3)).selectable(false).truncate());
                });
            });
        });
        egui::ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| {
            if parts.all.len() > 1 || code.len() > PART {
                long_code(ui, code, tints, parts);
            } else {
                let job = code_job(ui.ctx(), code, tints, 0..code.len());
                selectable(ui, egui::Label::new(job).extend());
            }
        });
    });
    ui.interact(block.response.rect, id, Sense::hover());
}

const CODE_LINE: f32 = 21.;

/// The `bytes` of the code in their colours. A single line longer than a part is cut, as in `shorten`.
fn code_job(ctx: &egui::Context, code: &str, tints: &Tints, mut bytes: std::ops::Range<usize>) -> LayoutJob {
    let format = |tint| TextFormat {
        font_id: FontId::monospace(14.), color: color(tint), line_height: Some(CODE_LINE), ..Default::default()
    };
    let end = bytes.end;
    if bytes.len() > PART { bytes.end = (bytes.start..=bytes.start + PART).rev().find(|&at| code.is_char_boundary(at)).unwrap_or(bytes.start); }
    let mut job = LayoutJob::default();
    let first = tints.partition_point(|(range, _)| range.end <= bytes.start);
    for (range, tint) in tints[first..].iter().take_while(|(range, _)| range.start < bytes.end) {
        job.append(&code[range.start.max(bytes.start)..range.end.min(bytes.end)], 0., format(*tint));
    }
    if bytes.end < end { job.append(&cut(ctx, &code[bytes.end..end]), 0., format(Tint::Comment)); }
    job
}

/// Lays out only the parts near the view. Together they look like one text.
fn long_code(ui: &mut Ui, code: &str, tints: &Tints, parts: &Parts) {
    let layout = |ui: &Ui, bytes| {
        let job = code_job(ui.ctx(), code, tints, bytes);
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let pixels = ui.ctx().pixels_per_point();
    // Text is laid out in whole pixels.
    let line = (CODE_LINE * pixels).round() / pixels;
    let lines: usize = parts.all.iter().map(|part| part.lines).sum();
    let width = layout(ui, parts.widest.clone()).size().x;
    let (space, _) = ui.allocate_exact_size(vec2(width, lines as f32 * line), Sense::hover());
    let id = ui.scope_id().with("code");
    let mut top = space.top();
    let mut end = top;
    for (n, part) in parts.all.iter().enumerate() {
        let height = part.lines as f32 * line;
        let mut bytes = part.bytes.clone();
        // The line break between two parts is the step from one to the next.
        if n + 1 < parts.all.len() { bytes.end -= 1; }
        if !near(ui, top, height) {
            ui.interact(Rect::from_min_size(pos2(space.left(), top), vec2(width, height)), id.with(n), Sense::hover())
                .widget_info(|| WidgetInfo::labeled(Role::Label, true, &code[bytes.clone()]));
        } else if !bytes.is_empty() {
            let galley = layout(ui, bytes);
            // Parts that overlap by a rounding error would be copied as one line.
            let at = pos2(space.left(), top.max(end));
            let place = Rect::from_min_size(at, vec2(width.max(galley.size().x), galley.size().y));
            end = place.bottom();
            // Unusual signs can make another line the widest.
            ui.expand_to_include_rect(place);
            let response = ui.interact(place, id.with(n), select_sense());
            paint(ui, at, galley, &response, &[]);
        }
        top += height;
    }
}

fn color(tint: Tint) -> Color32 {
    match tint {
        Tint::Plain => pal().ink,
        Tint::Comment => pal().ink3,
        Tint::Text | Tint::Added => pal().green,
        Tint::Number => pal().ochre,
        Tint::Keyword => pal().blue,
        Tint::Removed => pal().red,
    }
}

/// Columns keep the width of their text if there is room. Otherwise the wide ones share what is left.
fn columns(natural: &[f32], room: f32) -> Vec<f32> {
    let mut order: Vec<_> = (0..natural.len()).collect();
    order.sort_by(|&a, &b| natural[a].total_cmp(&natural[b]));
    let mut widths = natural.to_vec();
    let mut left = room;
    for (n, &column) in order.iter().enumerate() {
        let share = left / (order.len() - n) as f32;
        widths[column] = natural[column].min(share.max(88.)).floor();
        left -= widths[column];
    }
    widths
}

fn table(ui: &mut Ui, table: &Table, style: Style) {
    let style = Style { size: 14., line: style.line.map(|_| 22.), ..style };
    let row_style = |row: usize| Style { bold: row == 0, ..style };
    let layout = |ui: &Ui, row: usize, cell: &Inline, width: f32| {
        let mut job = row_style(row).job(ui, cell);
        job.wrap.max_width = width;
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let count = table.rows.iter().map(Vec::len).max().unwrap_or(0);
    let room = ui.available_width() - count as f32 * 2. * CELL.x;
    let shape = shape(ui, style);
    let mut fit = table.fit.lock().unwrap();
    if fit.0 != shape {
        let mut natural = vec![0_f32; count];
        for (n, row) in table.rows.iter().enumerate() {
            for (width, cell) in natural.iter_mut().zip(row) {
                *width = width.max(layout(ui, n, cell, f32::INFINITY).size().x.ceil() + 1.);
            }
        }
        let widths = columns(&natural, room);
        let heights = table.rows.iter().enumerate().map(|(n, row)| {
            row.iter().zip(&widths).map(|(cell, &width)| layout(ui, n, cell, width).size().y).fold(style.size, f32::max) + 2. * CELL.y
        }).collect();
        *fit = (shape, widths, heights);
    }
    let (widths, heights) = (&fit.1, &fit.2);
    let size = vec2(widths.iter().map(|w| w + 2. * CELL.x).sum(), heights.iter().sum());
    let draw = |ui: &mut Ui| {
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let edge = Stroke::new(1., pal().rule);
        let head = Rect::from_min_size(rect.min, vec2(size.x, heights[0]));
        ui.painter().rect_filled(head, CornerRadius { nw: R_SM, ne: R_SM, sw: 0, se: 0 }, pal().sunken);
        let mut y = rect.top();
        for (n, (row, &height)) in table.rows.iter().zip(heights).enumerate() {
            if n > 0 { ui.painter().hline(rect.x_range(), y, edge); }
            if near(ui, y, height) {
                let mut x = rect.left();
                for (column, (cell, &width)) in row.iter().zip(widths).enumerate() {
                    let galley = layout(ui, n, cell, width);
                    let spare = (width - galley.size().x).max(0.);
                    let shift = match table.align.get(column) { Some(Align::Right) => spare, Some(Align::Center) => (spare / 2.).round(), _ => 0. };
                    let at = pos2(x + shift, y) + CELL;
                    let id = ui.scope_id().with((n, column));
                    let response = ui.interact(Rect::from_min_size(at, galley.size()), id, select_sense());
                    paint(ui, at, galley, &response, &cell.links);
                    x += width + 2. * CELL.x;
                }
            } else {
                let space = Rect::from_min_size(pos2(rect.left(), y), vec2(size.x, height));
                ui.interact(space, ui.scope_id().with(n), Sense::hover())
                    .widget_info(|| WidgetInfo::labeled(Role::Label, true, markdown::cells_text(row)));
            }
            y += height;
        }
        ui.painter().rect_stroke(rect, CornerRadius::same(R_SM), edge, egui::StrokeKind::Inside);
    };
    if size.x > ui.available_width() {
        egui::ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| draw(ui));
    } else {
        draw(ui);
    }
}

/// Where to underline the row of text at this height.
fn under(galley: &Galley, y: f32) -> Option<f32> {
    let row = galley.rows.iter().find(|row| row.rect().y_range().contains(y))?;
    row.glyphs.first().map(|glyph| row.pos.y + glyph.pos.y + 3.)
}

/// Paints text that can be selected together with the text around it, and its links on top.
fn paint(ui: &Ui, at: Pos2, galley: Arc<Galley>, response: &Response, links: &[Link]) {
    #[cfg(test)]
    LETTERS.set(LETTERS.get() + galley.text().len());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, ui.is_enabled(), seen(&galley)));
    if crate::rtl::has_rtl(&galley.job.text) {
        // Selecting counts letters from left to right and would mark and copy other words here.
        // The whole answer can still be copied.
        ui.painter().galley(at, galley.clone(), pal().ink);
    } else {
        LabelSelectionState::label_text_selection(ui, response, at, galley.clone(), pal().ink, Stroke::NONE);
        if has_cut(&galley) { clean_rows(ui.ctx(), response.id, &galley); }
    }
    if links.is_empty() { return; }
    for (n, (link, rects)) in links.iter().zip(places(&crate::rtl::as_read(&galley), links.len())).enumerate() {
        let parts: Vec<(Rect, Response)> = rects.into_iter().enumerate().map(|(part, rect)| {
            let rect = rect.translate(at.to_vec2());
            // A link over two lines is one stop for the keyboard.
            let sense = if part == 0 { Sense::click() } else { Sense::click() - Sense::FOCUSABLE };
            (rect, ui.interact(rect, response.id.with(("link", n, part)), sense))
        }).collect();
        // The colour and a thin line say that it is a link. Pointing at it makes the whole line clear.
        let over = parts.iter().any(|(_, hit)| hit.hovered() || hit.has_focus());
        for (part, (rect, hit)) in parts.into_iter().enumerate() {
            if let Some(y) = under(&galley, rect.center().y - at.y) {
                ui.painter().hline(rect.x_range(), at.y + y, Stroke::new(1., alpha(pal().accent_ink, if over { 1. } else { 0.35 })));
            }
            if part == 0 {
                hit.widget_info(|| WidgetInfo::labeled(Role::Link, ui.is_enabled(), link.label.as_str()));
                if target(&link.url).is_none() { ui.ctx().accesskit_node_builder(hit.id, |node| node.set_url(link.url.as_str())); }
            }
            if hit.has_focus() {
                ui.painter().rect_stroke(rect.expand(2.), 4, Stroke::new(2., pal().blue), egui::StrokeKind::Outside);
            }
            if hit.clicked() { ui.ctx().open_url(egui::OpenUrl::new_tab(&link.url)); }
            hit.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_ui(|ui| {
                ui.set_max_width(480.);
                if target(&link.url).is_some() {
                    ui.label(current().text("Open conversation"));
                    return;
                }
                let shown = link.url.char_indices().nth(300).map_or(link.url.clone(), |(end, _)| format!("{}…", &link.url[..end]));
                ui.label(shown);
            });
        }
    }
}

/// Opens the web links that were clicked in this frame. The window itself has no browser support.
/// Returns the links to conversations, which open in the window.
pub fn open_clicked(ctx: &egui::Context) -> (Vec<String>, anyhow::Result<()>) {
    let mut clicked = Vec::new();
    ctx.output_mut(|o| o.commands.retain(|command| match command {
        egui::OutputCommand::OpenUrl(open) => { clicked.push(open.url.clone()); false }
        _ => true,
    }));
    let (inside, web): (Vec<_>, Vec<_>) = clicked.into_iter().partition(|address| target(address).is_some());
    (inside, web.iter().filter_map(|address| safe(address)).try_for_each(|url| launch(url.as_str())))
}

#[cfg(not(test))]
fn launch(url: &str) -> anyhow::Result<()> {
    jarvis_core::destinations::open_link(url)
}

#[cfg(test)]
thread_local! {
    /// What a click would have opened. A test never starts the browser.
    pub(crate) static OPENED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn launch(url: &str) -> anyhow::Result<()> {
    OPENED.with_borrow_mut(|all| all.push(url.to_owned()));
    Ok(())
}

#[cfg(test)]
mod tests;
