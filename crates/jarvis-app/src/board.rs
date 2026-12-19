//! Task board: Att göra → Pågår → Granskning → Klart. Drag cards or use the arrows.

use crate::app::JarvisApp;
use crate::theme::{self, *};
use egui::{vec2, CornerRadius, Margin, RichText, Sense, Stroke};
use jarvis_core::model::*;

#[derive(Clone)]
struct DragTask(String);

// Egui picks a pointer target from the previous frame. Only accept the release
// on its current visible area. Keyboard and accessibility clicks have no point.
fn clicked_in_view(response: egui::Response) -> bool {
    response.clicked()
        && response.interact_pointer_pos().is_none_or(|point| response.interact_rect.contains(point))
}

pub fn board(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView) {
    let id = tv.id().to_string();
    let goal = crate::goal::progress(&tv.tasks);
    ui.horizontal(|ui| {
        let done_n = goal.done;
        let open_n = goal.total - goal.done;
        if let Some(percent) = goal.percent {
            ui.label(RichText::new(format!("{percent} %")).size(20.0).strong().color(pal().accent_ink))
                .on_hover_text("Andel klara på hela projekttavlan. Test och drift bekräftas separat.");
        }
        ui.label(RichText::new(format!("{open_n} öppna · {done_n} klara")).size(14.0).color(pal().ink2));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if clicked_in_view(ui.add(secondary("+ Ny uppgift"))) {
                crate::dialogs::open_new_task(app, &id);
            }
        });
    });
    if let Some(percent) = goal.percent {
        let (track, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
        let y = track.center().y;
        let p = ui.painter();
        let start = track.left() + 6.0;
        let width = track.width() - 12.0;
        let key = ui.scope_id().with(("goal", &id, goal.done, goal.total));
        let phase = if crate::motion::reduced() { 1.0 } else {
            crate::motion::ease_out(crate::motion::appear_with(ui.ctx(), key, 0.0, 0.65))
        };
        let tip = start + width * phase * percent as f32 / 100.0;
        let at = |x| egui::pos2(x, y);
        p.line_segment([at(start), at(start+width)], Stroke::new(4.0, pal().rule));
        p.line_segment([at(start), at(tip)], Stroke::new(4.0, pal().accent));
        for step in 0..=4 {
            let x = start + width * step as f32 / 4.0;
            let ink = if x <= tip { pal().accent } else { pal().border };
            p.circle_filled(at(x), 5.0, ink);
            p.circle_filled(at(x), 2.4, pal().page);
        }
        p.circle_filled(at(tip), 9.0, pal().accent.gamma_multiply(0.18));
        p.circle_filled(at(tip), 5.0, pal().accent);
    }
    if let Some(plan)=app.snap.roadmaps.get(&id) {
        match plan {
            Ok(plan)=>milestones(ui,&id,plan),
            Err(error)=>{ ui.colored_label(pal().red,format!("Kunde inte läsa milstolparna. {error}")); }
        }
    }
    let cols = TaskStatus::ALL.len() as f32;
    let gap = 12.0;
    let col_w = ((ui.available_width() - gap * (cols - 1.0)) / cols).max(110.0);
    let height = ui.available_height().max(120.0);
    let mut moved: Option<(String, TaskStatus)> = None;
    let mut open: Option<Task> = None;
    egui::ScrollArea::horizontal().id_salt(("board", &id)).auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (ci, status) in TaskStatus::ALL.into_iter().enumerate() {
                let tasks: Vec<&Task> = tv.tasks.iter().filter(|t| t.status == status).collect();
                ui.allocate_ui_with_layout(vec2(col_w, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(col_w);
                    let frame = egui::Frame::new()
                        .fill(theme::mix(pal().page, task_color(status), if theme::is_dark() { 0.065 } else { 0.045 }))
                        .corner_radius(CornerRadius::same(theme::R_LG))
                        .inner_margin(Margin::same(8));
                    let (zone, dropped) = ui.dnd_drop_zone::<DragTask, ()>(frame, |ui| {
                        ui.set_min_height(height - 20.0);
                        ui.set_width(col_w - 16.0);
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                            ui.painter().rect_filled(egui::Rect::from_center_size(r.center(),vec2(4.,16.)),2,task_color(status));
                            ui.label(RichText::new(status.label()).strong().size(14.0));
                            ui.label(small(tasks.len().to_string()));
                        });
                        let out = egui::ScrollArea::vertical().id_salt(("col", &id, ci)).auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
                            visible_cards(ui, viewport, &tasks, |ui, t| {
                                // Give the card one hit target. A drag-only overlay masks clicks
                                // on both the title and the arrow buttons underneath it.
                                let tile = ui.scope_builder(egui::UiBuilder::new().sense(Sense::click_and_drag()), |ui| {
                                    crate::motion::enter(ui, egui::Id::unique(("card", &t.id, ci)), 0, 8.0, |ui| card(ui, t, ci))
                                });
                                let target = tile.response;
                                theme::accessible(ui, &target, egui::Role::Button, &format!("Uppgift {}: {}, {}", t.number, t.title, t.status.label()), target.rect, theme::R_SM);
                                if target.drag_started() {
                                    target.dnd_set_drag_payload(DragTask(t.id.clone()));
                                }
                                if target.dragged() {
                                    drag_preview(ui, &target, t);
                                }
                                let clicked = clicked_in_view(target.on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text("Klicka för att öppna, dra för att flytta"));
                                match tile.inner {
                                    Some(CardAction::Left) => moved = Some((t.id.clone(), TaskStatus::ALL[ci - 1])),
                                    Some(CardAction::Right) => moved = Some((t.id.clone(), TaskStatus::ALL[ci + 1])),
                                    None if clicked => open = Some(t.clone()),
                                    None => {}
                                }
                            });
                        });
                        // More cards below: the column fades out at the bottom so it reads as scrollable.
                        let r = out.inner_rect;
                        if out.content_size.y > r.height() + out.state.clamped_offset().y + 2.0 {
                            let fade = egui::Rect::from_min_max(egui::pos2(r.left(), r.bottom() - 28.0), r.max);
                            let mut mesh = egui::Mesh::default();
                            let base = pal().sunken;
                            mesh.colored_vertex(fade.left_top(), egui::Color32::TRANSPARENT);
                            mesh.colored_vertex(fade.right_top(), egui::Color32::TRANSPARENT);
                            mesh.colored_vertex(fade.right_bottom(), base);
                            mesh.colored_vertex(fade.left_bottom(), base);
                            mesh.add_triangle(0, 1, 2);
                            mesh.add_triangle(0, 2, 3);
                            ui.painter().add(mesh);
                            // Say it in words too: there is more below.
                            ui.painter().text(egui::pos2(r.center().x, r.bottom() - 4.0), egui::Align2::CENTER_BOTTOM, "Fler \u{E136}", egui::FontId::proportional(12.0), pal().ink2);
                        }
                    });
                    if let Some(d) = dropped.filter(|_| ui.rect_contains_pointer(zone.response.interact_rect)) {
                        moved = Some((d.0.clone(), status));
                    }
                });
            }
        });
    });
    if let Some((task_id, s)) = moved {
        if let Some(t) = tv.tasks.iter().find(|t| t.id == task_id) {
            app.move_task_with_undo(&task_id, t.number, t.status, s);
        } else {
            app.move_task(&task_id, s);
        }
    }
    if let Some(t) = open {
        crate::dialogs::open_task(app, &t);
    }
}

/// Keep variable-height titles intact while only laying out visible cards.
/// Unknown heights are provisional until that part of the column is visited.
#[derive(Clone, Default)]
struct CardHeights {
    width: f32,
    rows: Vec<f32>,
}

fn visible_cards(
    ui: &mut egui::Ui,
    viewport: egui::Rect,
    tasks: &[&Task],
    mut render: impl FnMut(&mut egui::Ui, &Task),
) {
    if tasks.is_empty() {
        ui.label(RichText::new("Dra hit en uppgift").size(12.0).color(pal().ink3));
        return;
    }
    let key = ui.scope_id().with("card-heights");
    let mut heights = ui.data_mut(|d| d.remove_temp::<CardHeights>(key)).unwrap_or_default();
    let width = ui.available_width();
    if (width - heights.width).abs() > 0.5 {
        heights.width = width;
        heights.rows.clear();
    }
    heights.rows.resize(tasks.len(), 96.);
    let origin = ui.cursor().top();
    let mut offset = 0.;
    let mut first = 0;
    while first + 1 < tasks.len() && offset + heights.rows[first] < viewport.top() {
        offset += heights.rows[first];
        first += 1;
    }
    ui.add_space(offset);
    ui.skip_ahead_auto_ids(first);
    for (index, task) in tasks.iter().enumerate().skip(first) {
        let start = ui.cursor().top();
        if start - origin > viewport.bottom() + 96. {
            break;
        }
        // Keep click and drop targets attached to the task as the viewport moves.
        ui.push_id(&task.id, |ui| render(ui, task));
        heights.rows[index] = (ui.cursor().top() - start).max(1.);
    }
    let extent = heights.rows.iter().sum::<f32>() - ui.spacing().item_spacing.y;
    // set_min_height measures from the current cursor. Adding the whole
    // column there would count the rows above the viewport twice.
    ui.expand_to_include_y(origin + extent.max(0.));
    ui.data_mut(|d| d.insert_temp(key, heights));
}

fn drag_preview(ui: &egui::Ui, target: &egui::Response, task: &Task) {
    let Some(pointer) = target.interact_pointer_pos() else { return };
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, target.id));
    let label = format!("#{}  {}", task.number, jarvis_core::supervisor::one_line(&task.title, 38));
    let text = painter.layout_no_wrap(label, medium(14.), pal().ink);
    let rect = egui::Rect::from_center_size(pointer, text.size() + vec2(24., 20.));
    painter.rect_filled(rect, theme::R_SM, pal().raised);
    painter.rect_stroke(rect, theme::R_SM, Stroke::new(1., task_color(task.status)), egui::StrokeKind::Inside);
    painter.galley(rect.min + vec2(12., 10.), text, pal().ink);
}

enum CardAction {
    Left,
    Right,
}

#[cfg(test)]
thread_local! {
    pub(crate) static CARD_DRAWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn card(ui: &mut egui::Ui, t: &Task, col: usize) -> Option<CardAction> {
    #[cfg(test)]
    CARD_DRAWS.set(CARD_DRAWS.get() + 1);
    let mut action = None;
    // A card that just moved keeps a darker edge for a moment, so the eye finds it.
    let age = (now_ms() - t.updated_at) as f32;
    let fresh = if (0.0..2500.0).contains(&age) { 1.0 - age / 2500.0 } else { 0.0 };
    egui::Frame::new()
        .fill(pal().raised)
        .stroke(Stroke::new(1.0, theme::mix(pal().rule, task_color(t.status), fresh)))
        .corner_radius(CornerRadius::same(theme::R_SM))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Text inside a draggable button must leave clicks to the card.
            ui.style_mut().interaction.selectable_labels = false;
            // Narrow columns (high scaling, small window): drop the arrows, dragging still moves cards.
            let roomy = ui.available_width() >= 190.0;
            let worker = t.checkout_by.as_deref().or(t.assignee.as_deref());
            ui.horizontal(|ui| {
                if !roomy {
                    ui.label(RichText::new(format!("#{}", t.number)).size(12.0).color(pal().ink3));
                    if let Some(a) = worker {
                        ui.label(RichText::new(jarvis_core::supervisor::one_line(a, 12)).size(12.0).color(pal().ink2));
                    }
                    return;
                }
                ui.label(RichText::new(format!("#{}", t.number)).size(12.0).color(pal().ink3));
                if let Some(a) = worker {
                    ui.label(RichText::new(a).size(12.0).color(name_color(a)));
                } else {
                    ui.label(RichText::new("ingen ägare").size(12.0).color(pal().ink3));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if col + 1 < TaskStatus::ALL.len() && clicked_in_view(ui.add(ghost("\u{E13A}")).on_hover_text(format!("Flytta till {}", TaskStatus::ALL[col + 1].label()))) {
                        action = Some(CardAction::Right);
                    }
                    if col > 0 && clicked_in_view(ui.add(ghost("\u{E138}")).on_hover_text(format!("Flytta till {}", TaskStatus::ALL[col - 1].label()))) {
                        action = Some(CardAction::Left);
                    }
                });
            });
            ui.add(egui::Label::new(RichText::new(&t.title).font(medium(14.)).color(pal().ink)).wrap());
        });
    action
}

fn milestones(ui:&mut egui::Ui,id:&str,plan:&jarvis_core::roadmap::Roadmap) {
    ui.horizontal_wrapped(|ui|{
        ui.strong(&plan.title);
        ui.label(RichText::new(format!("{} av {} klara på tavlorna",plan.done,plan.total)).color(pal().ink2));
    });
    let height=(ui.available_height()*0.32).clamp(90.0,210.0);
    egui::ScrollArea::both().id_salt(("milestones",id)).max_height(height).auto_shrink([false,true]).show(ui,|ui|{
        ui.horizontal_top(|ui|{
            for (i,stage) in plan.milestones.iter().enumerate() {
                let active=stage.tasks.iter().any(|t|t.status=="in_progress");
                let color=if stage.done==stage.tasks.len(){pal().green}else if active{pal().accent_ink}else{pal().ink2};
                egui::Frame::new().fill(pal().raised).inner_margin(12).corner_radius(12).show(ui,|ui|{
                    ui.vertical(|ui| {
                    ui.set_width(320.0);
                    ui.label(RichText::new(format!("{:02}   {}    {}/{}",i+1,stage.title,stage.done,stage.tasks.len())).strong().color(color));
                    let (r,_)=ui.allocate_exact_size(vec2(ui.available_width(),4.0),Sense::hover());
                    let key=ui.scope_id().with((id,i,stage.done,stage.tasks.len()));
                    let phase=if crate::motion::reduced(){1.0}else{crate::motion::ease_out(crate::motion::appear_with(ui.ctx(),key,0.0,0.65))};
                    ui.painter().rect_filled(r,2.0,pal().rule);
                    let mut fill=r;
                    fill.max.x=r.left()+r.width()*phase*stage.done as f32/stage.tasks.len() as f32;
                    if stage.done>0 {ui.painter().rect_filled(fill,2.0,color);}
                    ui.label(RichText::new(&stage.acceptance).color(pal().ink2).size(14.0));
                    for step in &stage.tasks {
                        let status=TaskStatus::parse(&step.status);
                        ui.label(format!("{} #{} · {}",step.team,step.number,step.title));
                        ui.label(RichText::new(format!("{} · {}",status.map(TaskStatus::label).unwrap_or("Saknas"),step.owner.as_deref().unwrap_or("Ej tilldelad"))).color(status.map(task_color).unwrap_or(pal().red)).size(12.0));
                        let evidence = match &step.tested_revision {
                            Some(sha) => format!("Testad {:.8} · {}", sha, if step.running { "I drift" } else { "Drift ej bekräftad" }),
                            None => "Test och drift ej bekräftade".to_string(),
                        };
                        ui.label(RichText::new(evidence).color(pal().ink2).size(12.0));
                    }
                    });
                });
            }
        });
    });
    ui.add_space(8.0);
}
