//! Task board: Att göra → Pågår → Granskning → Klart. Drag cards or use the arrows.

use crate::app::JarvisApp;
use crate::theme::{self, *};
use egui::{vec2, CornerRadius, Margin, RichText, Sense, Stroke};
use jarvis_core::model::*;

#[derive(Clone)]
struct DragTask(String);

#[derive(Clone, Default)]
struct ProgressMotion {
    from: f32,
    to: f32,
    started: f64,
    last_pass: u64,
}

// Each visible track keeps one transition. Even a second update during the
// first transition starts from the level already on screen.
fn displayed_progress(ui: &egui::Ui, key: egui::Id, target: f32) -> f32 {
    let now = ui.input(|input| input.time);
    let pass = ui.ctx().cumulative_pass_nr();
    ui.data_mut(|data| {
        let bar = data.get_temp_mut_or_default::<ProgressMotion>(key);
        if pass.saturating_sub(bar.last_pass) > 1 {
            *bar = ProgressMotion::default();
        }
        bar.last_pass = pass;
        if crate::motion::reduced() {
            bar.from = target;
            bar.to = target;
            return target;
        }
        let phase = crate::motion::ease_out((now - bar.started) as f32 / 0.65);
        let level = egui::lerp(bar.from..=bar.to, phase);
        if bar.to != target {
            bar.from = level;
            bar.to = target;
            bar.started = now;
        }
        level
    })
}

// Egui picks a pointer target from the previous frame. Only accept the release
// on its current visible area. Keyboard and accessibility clicks have no point.
fn clicked_in_view(response: egui::Response) -> bool {
    response.clicked()
        && response.interact_pointer_pos().is_none_or(|point| response.interact_rect.contains(point))
}

pub fn board(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView) {
    let id = tv.id().to_string();
    let words = crate::language::Words::new(&app.prefs.ui_language);
    let goal = crate::goal::progress(&tv.tasks);
    ui.horizontal(|ui| {
        let done_n = goal.done;
        let open_n = goal.total - goal.done;
        if let Some(percent) = goal.percent {
            ui.label(RichText::new(format!("{percent} %")).font(semibold(20.0)).color(pal().ink))
                .on_hover_text(words.sv("Andel klara på hela projekttavlan. Test och drift bekräftas separat."));
        }
        if goal.total > 0 {
            ui.label(RichText::new(words.text("{open} open · {done} done").replace("{open}", &open_n.to_string()).replace("{done}", &done_n.to_string())).size(14.0).color(pal().ink2));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if clicked_in_view(ui.add(secondary(&format!("+ {}", words.text("New task"))))) {
                crate::dialogs::open_new_task(app, &id);
            }
        });
    });
    if let Some(percent) = goal.percent {
        // One thin line: how much of the board is done.
        let (track, _) = ui.allocate_exact_size(vec2(ui.available_width(), 12.0), Sense::hover());
        let y = track.center().y;
        let key = ui.scope_id().with(("goal", &id));
        let tip = track.left() + track.width() * displayed_progress(ui, key, percent as f32 / 100.0);
        let p = ui.painter();
        p.line_segment([egui::pos2(track.left(), y), egui::pos2(track.right(), y)], Stroke::new(4.0, pal().rule));
        p.line_segment([egui::pos2(track.left(), y), egui::pos2(tip, y)], Stroke::new(4.0, pal().green));
    } else {
        ui.label(RichText::new(words.text("The project’s tasks are shown here. Add the first one, or ask Anton to plan the work.")).size(14.0).color(pal().ink2));
        ui.add_space(S1);
    }
    if let Some(plan)=app.snap.roadmaps.get(&id) {
        match plan {
            Ok(plan)=>milestones(ui,&id,plan,words),
            Err(error)=>{ ui.colored_label(pal().red,words.text("Could not read the milestones. {error}").replace("{error}", &error.to_string())); }
        }
    }
    let cols = TaskStatus::ALL.len() as f32;
    let gap = 12.0;
    let col_w = ((ui.available_width() - gap * (cols - 1.0)) / cols).max(140.0);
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
                    // A calm column: no box, only a heading and a hairline. The fill is the page's own,
                    // since a frame without one gets the look of a button.
                    let frame = egui::Frame::new().fill(pal().page).corner_radius(CornerRadius::same(theme::R_SM));
                    let (zone, dropped) = ui.dnd_drop_zone::<DragTask, ()>(frame, |ui| {
                        ui.set_min_height(height - 4.0);
                        ui.set_width(col_w);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().interact_size.y = 24.0;
                            // Only work that is moving has a colour.
                            if status == TaskStatus::InProgress && !tasks.is_empty() {
                                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                                ui.painter().circle_filled(dot.center(), 3.5, task_color(status));
                            }
                            ui.label(RichText::new(words.sv(status.label())).font(medium(14.0)).color(if tasks.is_empty() { pal().ink2 } else { pal().ink }));
                            ui.label(RichText::new(tasks.len().to_string()).size(12.0).color(pal().ink3));
                        });
                        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, pal().rule));
                        ui.add_space(S2);
                        let out = egui::ScrollArea::vertical().id_salt(("col", &id, ci)).auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
                            visible_cards(ui, words, viewport, &tasks, |ui, t| {
                                // Give the card one hit target. A drag-only overlay masks clicks
                                // on both the title and the arrow buttons underneath it.
                                let tile = ui.scope_builder(egui::UiBuilder::new().sense(Sense::click_and_drag()), |ui| {
                                    let over = ui.response().contains_pointer();
                                    crate::motion::enter(ui, egui::Id::unique(("card", &t.id, ci)), 0, 8.0, |ui| card(ui, words, t, ci, over))
                                });
                                let target = tile.response;
                                theme::accessible(ui, &target, egui::Role::Button, &format!("{} {}: {}, {}", words.text("Task"), t.number, t.title, words.sv(t.status.label())), target.rect, theme::R_SM);
                                if target.drag_started() {
                                    target.dnd_set_drag_payload(DragTask(t.id.clone()));
                                }
                                if target.dragged() {
                                    drag_preview(ui, &target, t);
                                }
                                let clicked = clicked_in_view(target.on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(words.text("Click to open, drag to move")));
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
                            // The word below gets a strip of its own, so it never lies on the text of a card.
                            let strip = egui::Rect::from_min_max(egui::pos2(r.left(), r.bottom() - 18.0), r.max);
                            let fade = egui::Rect::from_min_max(egui::pos2(r.left(), strip.top() - 12.0), strip.right_top());
                            let mut mesh = egui::Mesh::default();
                            let base = pal().page;
                            mesh.colored_vertex(fade.left_top(), egui::Color32::TRANSPARENT);
                            mesh.colored_vertex(fade.right_top(), egui::Color32::TRANSPARENT);
                            mesh.colored_vertex(fade.right_bottom(), base);
                            mesh.colored_vertex(fade.left_bottom(), base);
                            mesh.add_triangle(0, 1, 2);
                            mesh.add_triangle(0, 2, 3);
                            ui.painter().add(mesh);
                            ui.painter().rect_filled(strip, CornerRadius::ZERO, base);
                            // Say it in words too: there is more below.
                            ui.painter().text(strip.center(), egui::Align2::CENTER_CENTER, format!("{} \u{E136}", words.text("More")), egui::FontId::proportional(12.0), pal().ink2);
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
    words: crate::language::Words,
    viewport: egui::Rect,
    tasks: &[&Task],
    mut render: impl FnMut(&mut egui::Ui, &Task),
) {
    if tasks.is_empty() {
        // An empty column says something only when there is something to put in it.
        if egui::DragAndDrop::has_payload_of_type::<DragTask>(ui.ctx()) {
            ui.label(RichText::new(words.text("Drag a task here")).size(14.0).color(pal().ink2));
        }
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
    painter.rect_stroke(rect, theme::R_SM, Stroke::new(1., pal().border), egui::StrokeKind::Inside);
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

fn card(ui: &mut egui::Ui, words: crate::language::Words, t: &Task, col: usize, over: bool) -> Option<CardAction> {
    #[cfg(test)]
    CARD_DRAWS.set(CARD_DRAWS.get() + 1);
    let mut action = None;
    // A card that just moved keeps a darker edge for a moment, so the eye finds it.
    let age = (now_ms() - t.updated_at) as f32;
    let fresh = if (0.0..2500.0).contains(&age) { 1.0 - age / 2500.0 } else { 0.0 };
    egui::Frame::new()
        .fill(pal().raised)
        .stroke(Stroke::new(1.0, theme::mix(pal().rule, pal().border, if over { 1.0 } else { fresh })))
        .corner_radius(CornerRadius::same(theme::R_SM))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = S1;
            ui.spacing_mut().interact_size.y = 24.0;
            // Text inside a draggable button must leave clicks to the card.
            ui.style_mut().interaction.selectable_labels = false;
            ui.add(egui::Label::new(RichText::new(&t.title).font(medium(14.)).color(pal().ink)).wrap());
            // Very narrow columns (large text): drop the arrows, dragging still moves cards.
            let roomy = ui.available_width() >= 110.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("#{}", t.number)).size(12.0).color(pal().ink3));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if roomy {
                        theme::reveal(ui, egui::Id::unique(("card-moves", &t.id)), over, |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let arrow = |glyph| ghost(glyph).min_size(vec2(20.0, 24.0));
                            if col + 1 < TaskStatus::ALL.len() && clicked_in_view(ui.add(arrow("\u{E13A}")).on_hover_text(words.text("Move to {status}").replace("{status}", words.sv(TaskStatus::ALL[col + 1].label())))) {
                                action = Some(CardAction::Right);
                            }
                            if col > 0 && clicked_in_view(ui.add(arrow("\u{E138}")).on_hover_text(words.text("Move to {status}").replace("{status}", words.sv(TaskStatus::ALL[col - 1].label())))) {
                                action = Some(CardAction::Left);
                            }
                        });
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let worker = t.checkout_by.as_deref().or(t.assignee.as_deref());
                        let owner = RichText::new(worker.unwrap_or(words.text("no owner"))).size(12.0);
                        ui.add(egui::Label::new(owner.color(if worker.is_some() { pal().ink2 } else { pal().ink3 })).truncate());
                    });
                });
            });
        });
    action
}

fn milestones(ui:&mut egui::Ui,id:&str,plan:&jarvis_core::roadmap::Roadmap,words:crate::language::Words) {
    ui.horizontal_wrapped(|ui|{
        ui.strong(&plan.title);
        ui.label(RichText::new(words.text("{done} of {total} done on the boards").replace("{done}",&plan.done.to_string()).replace("{total}",&plan.total.to_string())).color(pal().ink2));
    });
    let height=(ui.available_height()*0.32).clamp(90.0,210.0);
    let reading = ui.scope_id().with(("milestone-reading", id));
    let restore = reading.with("offset");
    let mut area = egui::ScrollArea::both().id_salt(("milestones",id)).max_height(height).auto_shrink([false,true]);
    if let Some(offset) = ui.data_mut(|d| d.remove_temp::<egui::Vec2>(restore)) {
        area = area.scroll_offset(offset);
    }
    let view = area.show_viewport(ui,|ui,viewport|{
        // Compare positions in content coordinates. Scrolling changes the viewport,
        // while a new line in an earlier task changes the position of this task.
        let previous = ui.data_mut(|d| d.remove_temp::<(String,egui::Vec2)>(reading));
        let origin = ui.min_rect().min;
        let mut visible = None;
        let mut correction = egui::Vec2::ZERO;
        ui.horizontal_top(|ui|{
            for (i,stage) in plan.milestones.iter().enumerate() {
                let active=stage.tasks.iter().any(|t|t.status=="in_progress");
                let color=if active && stage.done<stage.tasks.len(){pal().blue}else{pal().green};
                egui::Frame::new().fill(pal().raised).stroke(Stroke::new(1.0,pal().rule)).inner_margin(12).corner_radius(R_SM).show(ui,|ui|{
                    ui.vertical(|ui| {
                    ui.set_width(320.0);
                    ui.label(RichText::new(format!("{}  ·  {}/{}",stage.title,stage.done,stage.tasks.len())).font(medium(14.0)).color(pal().ink));
                    let (r,_)=ui.allocate_exact_size(vec2(ui.available_width(),4.0),Sense::hover());
                    let key = ui.scope_id().with(("milestone", id, i));
                    let level = displayed_progress(ui, key, stage.done as f32 / stage.tasks.len() as f32);
                    ui.painter().rect_filled(r,2.0,pal().rule);
                    let mut fill=r;
                    fill.max.x = r.left() + r.width() * level;
                    if level > 0. {ui.painter().rect_filled(fill,2.0,color);}
                    ui.label(RichText::new(&stage.acceptance).color(pal().ink2).size(14.0));
                    for step in &stage.tasks {
                        if viewport.left() > 0.5 || viewport.top() > 0.5 {
                            let position = ui.cursor().min - origin;
                            if let Some((task, old)) = &previous {
                                if task == &step.id {
                                    correction = *old - position;
                                }
                            }
                            if visible.is_none() && viewport.contains(position.to_pos2()) {
                                visible = Some((step.id.clone(), position));
                            }
                        }
                        if step.status == "missing" {
                            let text = if step.team_missing {
                                let task = words.text("Task #{number}").replace("{number}", &step.number.to_string());
                                format!("{task} · {}", words.text("The project is no longer available."))
                            } else {
                                format!("{} #{} · {}", step.team, step.number, words.text("Unavailable"))
                            };
                            ui.label(RichText::new(text).color(pal().red));
                            continue;
                        }
                        let status=TaskStatus::parse(&step.status);
                        ui.label(format!("{} #{} · {}",step.team,step.number,step.title));
                        ui.label(RichText::new(format!("{} · {}",words.sv(status.map(TaskStatus::label).unwrap_or("Saknas")),step.owner.as_deref().unwrap_or(words.text("Not assigned")))).color(match status { Some(TaskStatus::InProgress) => pal().blue, Some(_) => pal().ink2, None => pal().red }).size(12.0));
                        let evidence = match &step.tested_revision {
                            Some(sha) => format!("{} · {}", words.text("Tested {revision}").replace("{revision}", &format!("{sha:.8}")),
                                words.text(if step.running { "In operation" } else { "Operation not confirmed" })),
                            None => words.text("Testing and operation not confirmed").to_string(),
                        };
                        ui.label(RichText::new(evidence).color(pal().ink3).size(12.0));
                    }
                    });
                });
            }
        });
        if correction.length_sq() > 0.25 {
            return Some(viewport.min.to_vec2() - correction);
        }
        if let Some(visible) = visible {
            ui.data_mut(|d| d.insert_temp(reading, visible));
        }
        None
    });
    if let Some(offset) = view.inner {
        // A scroll target is applied after layout. Supply this offset before
        // laying out the replacement pass so no shifted frame reaches the user.
        let limit = (view.content_size - view.inner_rect.size()).max(egui::Vec2::ZERO);
        ui.data_mut(|d| d.insert_temp(restore, offset.clamp(egui::Vec2::ZERO, limit)));
        ui.ctx().request_discard("Keep the visible milestone step in place");
    }
    ui.add_space(8.0);
}
