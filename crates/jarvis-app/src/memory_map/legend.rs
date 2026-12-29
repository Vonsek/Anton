//! A key for the visible kinds and the difference between evidence and shared vocabulary.
use super::{browse::Browse, canvas, category, tint, Graph, Kind, Relation, Words};
use crate::theme::{pal, S1, S2, S3};
use egui::{vec2, Color32, RichText, Sense, Shape, Stroke, Ui};

fn line(ui: &mut Ui, color: Color32, dashed: bool) {
    let (r, _) = ui.allocate_exact_size(vec2(24.0, 16.0), Sense::hover());
    let path = [r.left_center(), r.right_center()];
    if dashed {
        ui.painter().add(Shape::dashed_line(&path, Stroke::new(1.0, color), 4.0, 4.0));
    } else {
        ui.painter().line_segment(path, Stroke::new(1.6, color));
    }
}

pub(super) fn show(ui: &mut Ui, words: Words, graph: &Graph, browse: &mut Browse) -> f32 {
    let top = ui.cursor().top();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(S3, S1);
        for kind in [Kind::Message, Kind::Private, Kind::Shared, Kind::Rule, Kind::Correction, Kind::Worked, Kind::Failed] {
            if !graph.nodes.iter().any(|node| node.kind == kind) { continue; }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = S1;
                let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                let radius = if kind == Kind::Message { 4.0 } else { 6.0 };
                canvas::point(ui.painter(), r.center(), kind, radius, tint(kind));
                ui.label(RichText::new(words.text(category(kind))).size(14.0).color(pal().ink2));
            });
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(S2, S1);
        let sample = |ui: &mut Ui, color, label| {
            line(ui, color, false);
            ui.label(RichText::new(words.text(label)).size(14.0).color(pal().ink2));
            ui.add_space(S1);
        };
        if graph.edges.iter().any(|e| e.relation == Relation::Source) {
            sample(ui, pal().accent_ink, "Source");
        }
        if graph.edges.iter().any(|e| e.relation == Relation::Used) {
            sample(ui, pal().blue, "Selected for this request");
        }
        let feedback = |kind| graph.edges.iter().any(|e| e.relation == Relation::Feedback && graph.nodes[e.a].kind == kind);
        if feedback(Kind::Worked) || feedback(Kind::Failed) {
            for kind in [Kind::Worked, Kind::Failed] {
                if feedback(kind) { line(ui, tint(kind), false); }
            }
            ui.label(RichText::new(words.text("Feedback")).size(14.0).color(pal().ink2));
        }
        line(ui, pal().ink2, true);
        let mut show = !browse.hide_word_links;
        if ui.checkbox(&mut show, words.text("Show links based on shared words")).changed() {
            browse.hide_word_links = !show;
        }
    });
    ui.cursor().top() - top
}
