//! Arabic, Hebrew and Urdu are read from right to left. egui shapes every such word, but puts the
//! words after each other from left to right, so a sentence came out backwards. Here the words of
//! each row get the places they are read in, just before the frame is drawn.
use egui::epaint::text::{Galley, Glyph, Row};
use egui::{Rect, Shape};
use std::{collections::HashMap, ops::Range, sync::Arc};
use unicode_bidi::{BidiInfo, Level};

#[derive(Default)]
pub struct ReadingOrder {
    /// The language of the window decides the direction of its own sentences.
    words: Option<crate::language::Words>,
    /// What the last frame drew, so the same text is only put in order once.
    drawn: HashMap<usize, (Arc<Galley>, Arc<Galley>)>,
}

impl egui::Plugin for ReadingOrder {
    fn debug_name(&self) -> &'static str {
        "reading order"
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        let typing = typing(ctx);
        let mut last = std::mem::take(&mut self.drawn);
        let words = Some(crate::language::current());
        if std::mem::replace(&mut self.words, words) != words {
            last.clear();
        }
        for clipped in &mut output.shapes {
            self.put(&mut clipped.shape, typing, &mut last);
        }
    }
}

impl ReadingOrder {
    fn put(&mut self, shape: &mut Shape, typing: Option<Rect>, last: &mut HashMap<usize, (Arc<Galley>, Arc<Galley>)>) {
        match shape {
            Shape::Vec(all) => all.iter_mut().for_each(|shape| self.put(shape, typing, last)),
            Shape::Text(text) if has_rtl(&text.galley.job.text) && !typing.is_some_and(|field| inside(field, text)) => {
                let id = Arc::as_ptr(&text.galley) as usize;
                let (_, ordered) = self.drawn.entry(id)
                    .or_insert_with(|| last.remove(&id).unwrap_or_else(|| (text.galley.clone(), Arc::new(ordered(&text.galley)))));
                text.galley = ordered.clone();
            }
            _ => {}
        }
    }
}

/// The caret follows the order egui has, so the field being written in keeps that order.
fn typing(ctx: &egui::Context) -> Option<Rect> {
    let id = ctx.memory(|m| m.focused())?;
    let caret = egui::text_edit::TextEditState::load(ctx, id)?.cursor.char_range()?;
    // At the start the field is most often empty and shows its hint.
    let start = egui::text::CCursor::default();
    if caret.primary == start && caret.secondary == start {
        return None;
    }
    // The frame is over, so its widgets are those of the previous one by now.
    ctx.viewport(|v| v.prev_pass.widgets.get(id).or_else(|| v.this_pass.widgets.get(id)).map(|w| w.rect))
}

/// A long line in a field of one row starts outside the field.
fn inside(field: Rect, text: &egui::epaint::TextShape) -> bool {
    let field = field.expand(1.0);
    field.y_range().contains(text.pos.y) && text.pos.x <= field.right() && text.pos.x + text.galley.rect.right() >= field.left()
}

/// The text with every word where it is read, for what is drawn on top of it.
pub fn as_read(galley: &Arc<Galley>) -> Arc<Galley> {
    if has_rtl(&galley.job.text) { Arc::new(ordered(galley)) } else { galley.clone() }
}

pub fn has_rtl(text: &str) -> bool {
    // The first byte of these letters. Most text ends here.
    text.bytes().any(|b| matches!(b, 0xd6..=0xdf | 0xe0 | 0xef)) && text.chars().any(rtl)
}

fn rtl(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefe}')
}

fn ordered(from: &Galley) -> Galley {
    let mut galley = from.clone();
    // Anton's own sentences can start with a name, so there every line with such a letter is read
    // from the right. Code and commands are not sentences: their first letter decides.
    let code = from.job.sections.iter().all(|s| s.format.font_id.family == egui::FontFamily::Monospace);
    let own = !code && ["ar", "ur"].map(crate::language::Words::new).contains(&crate::language::current());
    let mut paragraphs = from.job.text.split(|c: char| c == '\n' && from.job.break_on_newline).map(|p| if own && p.chars().any(rtl) {
        Level::rtl()
    } else {
        BidiInfo::new(p, None).paragraphs.first().map_or(Level::ltr(), |p| p.level)
    });
    let mut level = paragraphs.next().unwrap_or(Level::ltr());
    // Rows that belong together start at the same edge.
    let together = galley.rows.len() > 1 && galley.job.halign == egui::Align::LEFT
        && galley.rows[0].glyphs.first().is_some_and(|g| g.pos.x < 0.5);
    let (right, pixels) = (galley.rect.right(), galley.pixels_per_point);
    for placed in &mut galley.rows {
        if level.is_rtl() || placed.glyphs.iter().any(|g| rtl(g.chr)) {
            turn(Arc::make_mut(&mut placed.row), level, pixels);
        }
        if level.is_rtl() && together {
            placed.pos.x = ((right - placed.row.size.x) * pixels).round() / pixels;
        }
        if placed.ends_with_newline {
            level = paragraphs.next().unwrap_or(level);
        }
    }
    galley.mesh_bounds = galley.mesh_bounds.union(galley.rect);
    galley
}

fn empty(glyph: &Glyph) -> bool {
    glyph.advance_width == 0.0 && glyph.uv_rect.is_nothing()
}

fn turn(row: &mut Row, base: Level, pixels: f32) {
    let count = row.glyphs.len();
    // The glyphs of a right-to-left word lie from left to right. Turned around they are the text.
    let mut logical: Vec<usize> = (0..count).collect();
    let mut at = 0;
    while at < count {
        let mut end = at;
        while end < count && rtl(row.glyphs[end].chr) {
            // Bold words, links and the signs after them are shaped one by one. A new one begins
            // where a glyph without a picture is followed by the picture of another letter.
            let (last, this) = (&row.glyphs[end.max(at + 1) - 1], &row.glyphs[end]);
            if end > at && empty(last) && !empty(this) && last.chr != this.chr {
                break;
            }
            end += 1;
        }
        logical[at..end].reverse();
        at = end.max(at + 1);
    }
    let text: String = logical.iter().map(|&i| row.glyphs[i].chr).collect();
    let starts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    let info = BidiInfo::new(&text, Some(base));
    let Some(paragraph) = info.paragraphs.first().filter(|p| p.range == (0..text.len())) else { return };
    let (levels, runs) = info.visual_runs(paragraph, paragraph.range.clone());
    let mut order = Vec::with_capacity(count);
    let mut mirrored = vec![false; count];
    for run in runs {
        let chars = starts.partition_point(|&at| at < run.start)..starts.partition_point(|&at| at < run.end);
        if levels[run.start].is_rtl() {
            let from = order.len();
            order.extend(logical[chars].iter().rev().copied());
            for &i in &order[from..] {
                mirrored[i] = matches!(row.glyphs[i].chr, '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '«' | '»' | '‹' | '›');
            }
        } else {
            order.extend(&logical[chars]);
        }
    }

    // Glyphs that stay next to each other move together, so nothing inside a word changes.
    let mut edges = Vec::with_capacity(count + 1);
    let mut edge = row.glyphs.first().map_or(0.0, |g| g.pos.x);
    for glyph in &row.glyphs {
        edges.push(edge);
        edge = edge.max(glyph.max_x());
    }
    edges.push(edge);
    let mut moved = vec![0.0; count];
    let (mut x, mut next) = (edges[0], 0);
    while next < count {
        let first = order[next];
        let mut last = first;
        while order.get(next + 1) == Some(&(last + 1)) {
            next += 1;
            last += 1;
        }
        moved[first..=last].fill(((x - edges[first]) * pixels).round() / pixels);
        x += edges[last + 1] - edges[first];
        next += 1;
    }

    let words = row.visuals.glyph_vertex_range.clone();
    for piece in pieces(&row.visuals.mesh.indices, &words) {
        // A background or a line follows the words it belongs to.
        let vertices = &mut row.visuals.mesh.vertices[piece];
        let (left, right) = vertices.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), v| (a.min(v.pos.x), b.max(v.pos.x)));
        // The soft edge of a round corner lies a little outside the background itself.
        let slack = 0.75 / pixels;
        let (mut from, mut to) = ((f32::INFINITY, f32::NEG_INFINITY), (f32::INFINITY, f32::NEG_INFINITY));
        for (i, glyph) in row.glyphs.iter().enumerate() {
            let (a, b) = (glyph.pos.x, glyph.max_x());
            if a < b && (left + slack..right - slack).contains(&((a + b) / 2.0)) {
                from = (from.0.min(a), from.1.max(b));
                to = (to.0.min(a + moved[i]), to.1.max(b + moved[i]));
            }
        }
        if from.0 < from.1 {
            for v in vertices {
                v.pos.x += if v.pos.x < (left + right) / 2.0 { to.0 - from.0 } else { to.1 - from.1 };
            }
        }
    }
    for (i, glyph) in row.glyphs.iter_mut().enumerate() {
        glyph.pos.x += moved[i];
        if glyph.uv_rect.is_nothing() {
            continue;
        }
        let corner = glyph.first_vertex as usize;
        if let Some(quad) = row.visuals.mesh.vertices.get_mut(corner..corner + 4) {
            quad.iter_mut().for_each(|v| v.pos.x += moved[i]);
            if mirrored[i] {
                for (a, b) in [(0, 1), (2, 3)] {
                    let uv = quad[a].uv;
                    quad[a].uv = quad[b].uv;
                    quad[b].uv = uv;
                }
            }
        }
    }
}

/// The vertices of each background and line: everything in the mesh that is not a glyph.
fn pieces(indices: &[u32], glyphs: &Range<usize>) -> Vec<Range<usize>> {
    let mut all: Vec<Range<usize>> = Vec::new();
    for triangle in indices.chunks_exact(3) {
        let corners = || triangle.iter().map(|&i| i as usize);
        let (from, to) = (corners().min().unwrap_or(0), corners().max().unwrap_or(0) + 1);
        if glyphs.contains(&from) {
            continue;
        }
        match all.last_mut().filter(|piece| from < piece.end && piece.start < to) {
            Some(piece) => *piece = piece.start.min(from)..piece.end.max(to),
            None => all.push(from..to),
        }
    }
    all
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn row(text: &[(&str, bool)]) -> Row {
        drawn(text, |format| format.underline = egui::Stroke::new(1.0, egui::Color32::RED))
    }

    fn drawn(text: &[(&str, bool)], mark: fn(&mut egui::TextFormat)) -> Row {
        written(text, egui::FontId::proportional(14.0), mark)
    }

    fn written(text: &[(&str, bool)], font: egui::FontId, mark: fn(&mut egui::TextFormat)) -> Row {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut job = egui::text::LayoutJob::default();
        for (part, line) in text {
            let mut format = egui::TextFormat { font_id: font.clone(), ..Default::default() };
            if *line { mark(&mut format); }
            job.append(part, 0.0, format);
        }
        let mut galley = None;
        for _ in 0..3 {
            ctx.run_ui(Default::default(), |ui| galley = Some(ui.painter().layout_job(job.clone()))).drop_without_applying_deltas();
        }
        let before = galley.unwrap();
        let after = as_read(&before);
        assert_eq!(before.rows[0].size, after.rows[0].size);
        (*after.rows[0].row).clone()
    }

    /// The words from left to right.
    fn seen(text: &str) -> Vec<String> {
        order(row(&[(text, false)]), text)
    }

    fn order(row: Row, text: &str) -> Vec<String> {
        let mut glyphs: Vec<_> = row.glyphs.iter().filter(|g| g.advance_width > 0.0).collect();
        glyphs.sort_by(|a, b| a.pos.x.total_cmp(&b.pos.x));
        for pair in glyphs.windows(2) {
            assert!(pair[1].pos.x - pair[0].max_x() > -2.0, "{text}: glyphs on top of each other");
        }
        let line: String = glyphs.iter().map(|g| g.chr).collect();
        line.split(' ').map(|word| if word.chars().any(rtl) { word.chars().rev().collect() } else { word.to_owned() }).collect()
    }

    #[test]
    fn words_come_in_the_order_they_are_read() {
        assert_eq!(seen("صباح الخير"), ["الخير", "صباح"]);
        assert_eq!(seen("مفتاح API جديد"), ["جديد", "API", "مفتاح"]);
        // Two words of another language keep their own order inside the sentence.
        assert_eq!(seen("فتح Claude Code جديد"), ["جديد", "Claude", "Code", "فتح"]);
        // A sentence in another language only turns the words that need it.
        assert_eq!(seen("Anton صباح الخير now"), ["Anton", "الخير", "صباح", "now"]);
        assert_eq!(seen("Good morning"), ["Good", "morning"]);
        // The sign after a bold word stays after it, to the left.
        let text = "مهم، نعم";
        assert_eq!(order(row(&[("مهم", true), ("، ", false), ("نعم", false)]), text), ["نعم", "مهم،"]);
    }

    #[test]
    fn a_sentence_of_the_window_can_start_with_a_name() {
        assert_eq!(seen("Anton صباح الخير"), ["Anton", "الخير", "صباح"]);
        crate::language::set_current(crate::language::Words::new("ar"));
        let own = seen("Anton صباح الخير");
        crate::language::set_current(crate::language::Words::new("sv"));
        assert_eq!(own, ["الخير", "صباح", "Anton"]);
    }

    #[test]
    fn a_command_keeps_its_order_in_every_language() {
        let text = "rm -rf مجلد && curl x";
        crate::language::set_current(crate::language::Words::new("ar"));
        let row = written(&[(text, false)], egui::FontId::monospace(14.0), |_| {});
        crate::language::set_current(crate::language::Words::new("sv"));
        assert_eq!(order(row, text), ["rm", "-rf", "مجلد", "&&", "curl", "x"]);
    }

    #[test]
    fn numbers_are_read_from_left_to_right() {
        let row = row(&[("عام ٢٠٢٦", false)]);
        let mut digits: Vec<_> = row.glyphs.iter().filter(|g| g.chr.is_numeric() && g.advance_width > 0.0).collect();
        digits.sort_by(|a, b| a.pos.x.total_cmp(&b.pos.x));
        assert_eq!(digits.iter().map(|g| g.chr).collect::<String>(), "٢٠٢٦");
    }

    #[test]
    fn the_box_behind_code_follows_it() {
        let row = drawn(&[("مفتاح ", false), ("code", true), (" جديد", false)], |format| {
            format.background = egui::Color32::RED;
            format.background_margin = egui::Margin { left: 4, right: 4, top: 0, bottom: 0 };
            format.background_corner_radius = egui::CornerRadius::same(4);
        });
        check(&row, "code");
    }

    #[test]
    fn a_line_under_a_word_follows_it() {
        let row = row(&[("Code", true), (" ", false), ("صباح الخير", false), (" يا Anton", false)]);
        check(&row, "Code");
        let row = self::row(&[("مفتاح ", false), ("Code", true), (" ", false), ("جديد جديد جديد", false)]);
        check(&row, "Code");
    }

    fn check(row: &Row, word: &str) {
        let at = row.glyphs.iter().map(|g| g.chr).collect::<String>().chars().collect::<Vec<_>>()
            .windows(word.len()).position(|w| w.iter().copied().eq(word.chars())).unwrap();
        let (left, right) = (row.glyphs[at].pos.x, row.glyphs[at + word.len() - 1].max_x());
        let lines = pieces(&row.visuals.mesh.indices, &row.visuals.glyph_vertex_range);
        assert_eq!(lines.len(), 1);
        for v in &row.visuals.mesh.vertices[lines[0].clone()] {
            assert!(v.pos.x > left - 6.5 && v.pos.x < right + 6.5, "{} is not at {left} to {right}", v.pos.x);
        }
        let ends = || row.visuals.mesh.vertices[lines[0].clone()].iter().map(|v| v.pos.x);
        assert!(ends().any(|x| x < left + 1.0) && ends().any(|x| x > right - 1.0), "{:?} does not cover {left} to {right}", ends().collect::<Vec<_>>());
    }
}
