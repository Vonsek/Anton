//! The settings pages for everything Anton does on its own: Allmänt, Minne, Röst, Dator,
//! Kopplingar and Budget. Every change is saved at once.

use crate::app::{ConfirmAction, Dialog, JarvisApp};
use crate::theme::{self, *};
use crate::language::{tr, tr_text};
use egui::RichText;
use jarvis_core::syswatch::Proc;

/// The programs that do not answer and those that use the most memory.
type Programs = (Vec<Proc>, Vec<Proc>);
/// The recycle bin's place in the list of clean-ups. It cannot be undone, so Anton asks first.
const BIN: usize = 1;

/// Text on the left and its controls at the right edge. In a window that is too narrow for both,
/// the controls go below the text.
pub(crate) fn beside<R>(ui: &mut egui::Ui, id: egui::Id, text: impl FnOnce(&mut egui::Ui), controls: impl FnOnce(&mut egui::Ui) -> R) -> R {
    const TEXT: f32 = 240.0;
    let full = ui.available_width();
    // The width of the controls is known after the first frame. Until then they get all they may have.
    let known = ui.data(|d| d.get_temp::<f32>(id));
    let mut drawn = 0.0;
    let result = if known.is_none_or(|w| full - w - S4 >= TEXT) {
        let width = known.map_or(TEXT, |w| (full - w - S4).min(520.0)).min(full);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(width);
                text(ui);
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let result = controls(ui);
                drawn = ui.min_rect().width();
                result
            }).inner
        }).inner
    } else {
        ui.vertical(|ui| {
            ui.set_width(full);
            text(ui);
        });
        ui.horizontal_wrapped(|ui| {
            let result = controls(ui);
            drawn = ui.min_rect().width();
            result
        }).inner
    };
    ui.data_mut(|d| d.insert_temp(id, known.unwrap_or(0.0).max(drawn)));
    result
}

/// Several buttons in reading order, also at the right edge, where a layout runs backwards.
pub(crate) fn in_order(ui: &mut egui::Ui, id: egui::Id, add: impl FnOnce(&mut egui::Ui)) {
    if ui.layout().main_dir() != egui::Direction::RightToLeft {
        return add(ui);
    }
    let size = egui::vec2(ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(200.0), ui.spacing().interact_size.y);
    let drawn = ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), add).response.rect.width();
    ui.data_mut(|d| d.insert_temp(id, drawn));
}

/// A row that knows whether the pointer is over it, for actions that wait until then.
pub(crate) fn hover_row(ui: &mut egui::Ui, id: egui::Id, add: impl FnOnce(&mut egui::Ui, bool)) {
    let id = id.with("rect");
    let over = ui.data(|d| d.get_temp::<egui::Rect>(id)).is_some_and(|rect| ui.rect_contains_pointer(rect));
    let drawn = ui.scope(|ui| {
        ui.set_width(ui.available_width());
        add(ui, over);
    }).response.rect;
    ui.data_mut(|d| d.insert_temp(id, drawn));
}

/// The thin line between two rows, with the same air above and below.
pub(crate) fn hairline(ui: &mut egui::Ui) {
    ui.add_space(S1);
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0, pal().rule));
    ui.add_space(S2 + S1);
}

/// One line of text in a column of a fixed width. A text that is too long shows in full on hover.
pub(crate) fn column(ui: &mut egui::Ui, width: f32, text: RichText) {
    ui.allocate_ui_with_layout(egui::vec2(width, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(width);
        ui.add(egui::Label::new(text).truncate());
    });
}

/// One setting: its name with a short explanation on the left, the control on the right.
pub(crate) fn row(ui: &mut egui::Ui, label: &str, help: &str, add: impl FnOnce(&mut egui::Ui) -> bool) -> bool {
    row_named(ui, tr(label), tr(help), |ui, _| add(ui))
}

/// `row` for texts that are already translated. The control gets the id of the visible name, so
/// that a screen reader can say it.
fn row_named(ui: &mut egui::Ui, label: &str, help: &str, add: impl FnOnce(&mut egui::Ui, egui::Id) -> bool) -> bool {
    let id = ui.scope_id().with(("row", label));
    // A row right below another one gets a line in between. The first one in a group has none.
    let last = ui.scope_id().with("last-row");
    let (pass, top) = (ui.ctx().cumulative_pass_nr(), ui.cursor().top());
    if ui.data(|d| d.get_temp::<(u64, f32)>(last)).is_some_and(|(at, y)| at == pass && (y - top).abs() < 0.5) {
        hairline(ui);
    }
    let name = std::cell::Cell::new(id);
    let changed = beside(ui, id, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        name.set(ui.add(egui::Label::new(RichText::new(label).size(16.0).color(pal().ink)).wrap()).id);
        if !help.is_empty() {
            ui.add(egui::Label::new(RichText::new(help).size(14.0).color(pal().ink2)).wrap());
        }
    }, |ui| add(ui, name.get()));
    let bottom = ui.cursor().top();
    ui.data_mut(|d| d.insert_temp(last, (pass, bottom)));
    changed
}

/// The numeric input takes its accessible name directly from the slider
/// response (and vice versa while focused). Use the same name as the row.
pub(crate) fn slider_row(ui: &mut egui::Ui, label: &str, help: &str, slider: egui::Slider<'_>) -> bool {
    row(ui, label, help, |ui| ui.add(slider).accessible_name(tr(label)).changed())
}

/// A group of settings under a heading, with air before the next group. No box.
fn section(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> bool) -> bool {
    ui.label(RichText::new(tr(title)).font(semibold(20.0)).color(pal().ink));
    ui.add_space(S1);
    let changed = add(ui);
    ui.add_space(S4);
    changed
}

/// One of a few words next to each other. The words wrap when there is no room for all of them.
pub fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    let rtl = ui.layout().main_dir() == egui::Direction::RightToLeft;
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, pal().rule))
        .corner_radius(egui::CornerRadius::same(R_MD))
        .inner_margin(egui::Margin::same(3))
        .show(ui, |ui| {
            let layout = |ui: &mut egui::Ui| {
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                let mut draw = |(v, label): &(T, &str)| {
                    let on = *value == *v;
                    if theme::choice(ui, on, label, egui::Role::RadioButton).clicked() && !on {
                        *value = *v;
                        changed = true;
                    }
                };
                if rtl {
                    options.iter().rev().for_each(&mut draw);
                } else {
                    options.iter().for_each(&mut draw);
                }
            };
            if rtl { ui.horizontal(layout) } else { ui.horizontal_wrapped(layout) }
        });
    changed
}

/// A group that opens on a click: a full-width button with a chevron, its name and a quiet
/// summary at the end of the line.
pub(crate) fn collapsible_section(ui: &mut egui::Ui, id: &str, title: &str, summary: &str, default_open: bool, add: impl FnOnce(&mut egui::Ui) -> bool) -> bool {
    let mut changed = false;
    let (title, summary) = (tr(title), tr(summary));
    let state_id = egui::Id::unique(("conn-sec", id));
    let mut open = ui.data(|d| d.get_temp::<bool>(state_id).unwrap_or(default_open));
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 40.0), egui::Sense::click());
    let a11y = if summary.is_empty() { title.to_string() } else { format!("{title}, {summary}") };
    theme::accessible(ui, &resp, egui::Role::Button, &a11y, rect, R_SM);
    let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
    let p = ui.painter();
    if h > 0.01 {
        p.rect_filled(rect, egui::CornerRadius::same(R_SM), theme::alpha(pal().sunken, 0.7 * h));
    }
    let chevron = if open { "\u{E136}" } else { "\u{E13A}" };
    p.text(egui::pos2(rect.left() + 8.0, rect.center().y), egui::Align2::LEFT_CENTER, chevron, egui::FontId::proportional(14.0), pal().ink2);
    // The name gets its room first, then the summary what is left.
    let shown = crate::home::trim_to(p, title, w - 46.0, medium(16.0));
    let name = p.text(egui::pos2(rect.left() + 30.0, rect.center().y), egui::Align2::LEFT_CENTER, &shown, medium(16.0), pal().ink);
    let left = rect.right() - 8.0 - name.right() - S3;
    let short = if summary.is_empty() || left < 40.0 { String::new() } else { crate::home::trim_to(p, summary, left, egui::FontId::proportional(14.0)) };
    p.text(egui::pos2(rect.right() - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, &short, egui::FontId::proportional(14.0), pal().ink2);
    let resp = if shown != title || short != summary { resp.on_hover_text(&a11y) } else { resp };
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(state_id, open));
    }
    if open {
        ui.add_space(S1);
        changed = add(ui);
        ui.add_space(S2);
    }
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0, pal().rule));
    ui.add_space(S1);
    changed
}

/// A checkbox that says On or Off. It takes the same room for both words, so the boxes in a
/// column of rows stand in line.
pub(crate) fn toggle(ui: &mut egui::Ui, on: &mut bool) -> bool {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let word = ["På", "Av"].map(|w| ui.painter().layout_no_wrap(tr(w).to_owned(), font.clone(), pal().ink).size().x);
    let size = egui::vec2(word[0].max(word[1]) + ui.spacing().icon_width + S2, ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(size.x);
        ui.checkbox(on, tr(if *on { "På" } else { "Av" })).changed()
    }).inner
}

/// A few words of help between the rows.
fn note(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(14.0).color(pal().ink2)).wrap());
}

fn text(ui: &mut egui::Ui, v: &mut String, hint: &str, width: f32) -> bool {
    let resp = ui.add(egui::TextEdit::singleline(v).hint_text(hint).desired_width(width));
    crate::text_menu::attach(resp, v).changed()
}

fn secret_text(ui: &mut egui::Ui, v: &mut String, hint: &str) -> bool {
    let resp = ui.add(egui::TextEdit::singleline(v).hint_text(hint).password(true).desired_width(360.0));
    crate::text_menu::attach_secret(resp, v).changed()
}

/// A drop-down list named by its row.
fn pick(ui: &mut egui::Ui, name: egui::Id, salt: &str, shown: &str, width: f32, menu: impl FnOnce(&mut egui::Ui)) {
    let width = width.min(ui.available_width());
    egui::ComboBox::from_id_salt(salt).selected_text(shown).width(width).show_ui(ui, menu).response.labelled_by(name);
}

pub fn general(app: &mut JarvisApp, ui: &mut egui::Ui) {
    app.prefs_problem(ui);
    let words = crate::language::Words::new(&app.prefs.ui_language);
    let mut changed = false;
    let mut renamed = false;
    let name_id = egui::Id::unique("owner-name");
    let mut owner = ui.data(|d| d.get_temp::<String>(name_id)).unwrap_or_else(|| app.snap.user_name.clone().unwrap_or_default());
    let greeted = crate::welcome::user_name(app);
    let p = &mut app.prefs;
    let look = &mut app.theme;
    changed |= section(ui, "Utseende", |ui| {
        let mut c = false;
        row_named(ui, words.text("Language"), "", |ui, name| {
            pick(ui, name, "interface-language", words.name(), 220.0, |ui| {
                for choice in crate::language::Words::languages() {
                    if ui.selectable_label(p.ui_language == choice.id, &choice.name).clicked() {
                        p.ui_language.clone_from(&choice.id);
                        c = true;
                        ui.close();
                    }
                }
            });
            false
        });
        row_named(ui, words.text("Name"), words.text("Anton uses it to greet you when you open him."), |ui, name| {
            let field = ui.add(egui::TextEdit::singleline(&mut owner).id(name_id).hint_text(&greeted).char_limit(60).desired_width(220.0)).labelled_by(name);
            renamed = crate::text_menu::attach(field, &mut owner).changed();
            false
        });
        let opts: Vec<(crate::theme::ThemeChoice, &str)> = crate::theme::ThemeChoice::ALL.iter().map(|t| (*t, t.label())).collect();
        row(ui, "Ljust eller mörkt", "Som Windows följer ljust och mörkt läge i Windows.", |ui| segmented(ui, look, &opts));
        c |= slider_row(ui, "Storlek", "Gör allt i Anton större eller mindre.",
            egui::Slider::new(&mut p.ui_scale, 0.75..=2.0).step_by(0.05).custom_formatter(|v, _| format!("{:.0} %", v * 100.0))
        );
        c |= row(ui, "Mindre rörelse", "Stänger av animationer, även om Windows har dem på.", |ui| toggle(ui, &mut p.reduce_motion));
        c
    });
    let (mut test_notification, mut open_windows) = (false, false);
    changed |= section(ui, "Start och notiser", |ui| {
        let mut c = false;
        if cfg!(windows) {
            let shortcut = words.text("Open Anton with Ctrl+Alt+Space");
            c |= row_named(ui, shortcut, "", |ui, name| {
                let on = &mut p.global_anton;
                let field = ui.checkbox(on, tr(if *on { "På" } else { "Av" }));
                field.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, shortcut));
                field.labelled_by(name).changed()
            });
            c |= row(ui, "Peka och fråga med Ctrl+Alt+P", "Markera något på skärmen, i vilket program som helst, och fråga Anton om det. Bara det du markerar blir en bild.", |ui| toggle(ui, &mut p.point_and_ask));
            if p.point_and_ask && app.point.taken {
                ui.colored_label(pal().ochre, tr("Ett annat program använder Ctrl+Alt+P. Knappen bredvid skrivfältet fungerar ändå."));
            }
        }
        c |= row(ui, "Notiser i Windows", "När Anton ligger i bakgrunden och något behöver dig.", |ui| toggle(ui, &mut p.desktop_notifications));
        if cfg!(windows) && p.desktop_notifications {
            if crate::desktop::turned_off() {
                ui.label(RichText::new(words.text(crate::desktop::TURNED_OFF)).size(14.0).color(pal().red));
                open_windows = ui.add(secondary(words.text("Open notification settings in Windows"))).clicked();
            } else {
                test_notification = ui.add(secondary("Testa Windows-notis")).clicked();
            }
            ui.add_space(S2);
        }
        c |= row(ui, "Morgonbrief", "När du startar Anton: vad som hänt sedan sist, vad som behöver dig och vad Anton föreslår i dag.", |ui| toggle(ui, &mut p.morning_brief));
        c |= row(ui, "Läs upp morgonbriefen", "", |ui| toggle(ui, &mut p.speak_brief));
        c
    });
    changed |= section(ui, "Agenterna", |ui| {
        use jarvis_core::prefs::UsageMode;
        let mut c = false;
        // Sparsam, Smart or Max: only the chosen way is explained, so the page stays short.
        c |= row(ui, "Modellval", p.usage_mode.help(), |ui| segmented(ui, &mut p.usage_mode, &UsageMode::ALL.map(|mode| (mode, mode.label()))));
        c |= row_named(ui, words.text("Reassign inactive tasks after"), words.text("Only in projects managed by Anton."), |ui, name| {
            let duration = |hours: u32| if hours == 0 { words.text("Off").to_owned() } else { format!("{hours} h") };
            let before = p.stuck_task_hours;
            pick(ui, name, "inactive-task-hours", &duration(before), 120.0, |ui| {
                for hours in [0, 1, 2, 4, 6, 8, 12, 24, 48, 72, 168] {
                    if ui.selectable_label(p.stuck_task_hours == hours, duration(hours)).clicked() {
                        p.stuck_task_hours = hours;
                        ui.close();
                    }
                }
            });
            p.stuck_task_hours != before
        });
        c |= row(ui, "Fråga innan något tas bort", "Av: uppgifter, medlemmar och loggar tas bort direkt.", |ui| toggle(ui, &mut p.confirm_deletes));
        hairline(ui);
        ui.label(RichText::new(tr("Husregler")).size(16.0).color(pal().ink));
        ui.label(RichText::new(tr("Text som alla agenter i alla team får, till exempel hur du vill att de jobbar.")).size(14.0).color(pal().ink2));
        let resp = ui.add(egui::TextEdit::multiline(&mut p.house_rules).hint_text(tr("Skriv på svenska till mig. Bygg bara på K:. …")).desired_rows(4).desired_width(f32::INFINITY));
        c |= crate::text_menu::attach(resp, &mut p.house_rules).changed();
        c
    });
    changed |= collapsible_section(ui, "general-advanced", "Avancerat", "", false, |ui| {
        let mut c = false;
        c |= slider_row(ui, "Kontextgräns", "Agenterna sammanfattar sin konversation innan den blir större än så här. Stora fönster gör dem långsamma och slarviga. 250 000 är en bra nivå.",
            egui::Slider::new(&mut p.context_limit_k, 100..=1000).step_by(50.0).suffix(" 000 tokens")
        );
        c |= row(ui, "Komprimera långa kommandosvar", "Kortar ner långa svar från cargo och git för att spara på användningsgränserna, men behåller alltid fel och misslyckade tester i sin helhet.", |ui| toggle(ui, &mut p.filter_command_output));
        c |= slider_row(ui, "Anton förbättrar sig själv", "Hur ofta Anton räknar problem och föreslår förbättringar av sig själv. Det använder ingen AI. 0 stänger av.",
            egui::Slider::new(&mut p.selfbuild_every_h, 0..=24).suffix(" h")
        );
        ui.label(RichText::new(tr("Automatiska planeringsrundor väntar vid högst 10 % kvar av ledarens kända kvot. Du kan fortfarande begära en plan själv.")).size(14.0).color(pal().ink2));
        c
    });
    if changed {
        app.keep_prefs(ui.ctx());
    }
    if renamed {
        let name = owner.trim().to_owned();
        ui.data_mut(|d| d.insert_temp(name_id, owner));
        // The newest letters take the place of those that wait. What was typed stays in the field.
        app.save_click_on("owner-name", |_| Ok(()), move |s| s.set_meta("user_name", &name), |_| {});
    }
    if open_windows {
        if let Err(error) = jarvis_core::destinations::open_notification_settings() {
            app.toast_err(error.to_string());
        }
    }
    if test_notification {
        if let Err(error) = app.services.desktop.send("Testnotis", "Så här ser du när Anton behöver dig.") {
            app.toast_err(error);
        }
    }
}

fn memory_day(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

fn memory_kind(kind: &str) -> &str {
    match kind {
        "agent" => "agent",
        "owner" => tr("ägare"),
        "imported" => tr("importerad"),
        jarvis_core::memory::UNCONFIRMED => tr("information, inte dina egna ord"),
        other => other,
    }
}

fn memory_who(who: &str) -> &str {
    if who == "user" {
        tr("dig")
    } else {
        who
    }
}

fn memory_message_excerpt(msg: &jarvis_core::model::Message) -> String {
    format!("{}: {}", memory_who(&msg.from), jarvis_core::supervisor::one_line(&msg.text, 120))
}

/// What went wrong, what Anton does about it, and whether that has helped.
fn lesson_line(words: crate::language::Words, lesson: &jarvis_core::lessons::Lesson) -> String {
    let state = if lesson.active() {
        words.text("Workers are warned before similar work.")
    } else {
        words.text("The warning did not help and is paused.")
    };
    let mut line = format!("{} · {} {state}", words.text(lesson.label),
        words.text("Returned in {count} tasks.").replace("{count}", &lesson.seen.to_string()));
    if lesson.measured() {
        line.push(' ');
        line.push_str(&words.text("Repeated in {a} of {b} tasks with the warning and {c} of {d} without it.")
            .replace("{a}", &lesson.with.repeated.to_string()).replace("{b}", &lesson.with.tasks.to_string())
            .replace("{c}", &lesson.without.repeated.to_string()).replace("{d}", &lesson.without.tasks.to_string()));
    }
    line
}

#[test]
fn lessons_are_translated_and_show_only_measured_effects() {
    use crate::language::Words;
    use jarvis_core::lessons::{Lesson, Rate, KINDS};
    for language in Words::languages().iter().skip(1) {
        let words = Words::new(&language.id);
        for kind in KINDS {
            assert_ne!(words.text(kind.label), "", "{}", language.id);
            assert_ne!(words.text(kind.label), kind.label, "{} has no text for {}", language.id, kind.id);
        }
    }
    let rate = |repeated, tasks| Rate { repeated, tasks };
    let en = Words::new("en");
    let line = lesson_line(en, &Lesson::new(&KINDS[0], 3, rate(0, 2), rate(3, 9)));
    assert_eq!(line, "Missing tests · Returned in 3 tasks. Workers are warned before similar work.");
    let line = lesson_line(en, &Lesson::new(&KINDS[0], 9, rate(6, 8), rate(3, 9)));
    assert_eq!(line, "Missing tests · Returned in 9 tasks. The warning did not help and is paused. Repeated in 6 of 8 tasks with the warning and 3 of 9 without it.");
}

mod private_notes;
mod shared_memory;
mod taught;
#[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
mod semantic;
#[cfg(all(test, feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
mod semantic_tests;

pub fn memory(app: &mut JarvisApp, ui: &mut egui::Ui) {
    #[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
    let panel = semantic::draw(app, ui);
    memory_editors(app, ui);
    // Let a change to project advice in this frame take precedence over a worker reply.
    #[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
    panel.lock().unwrap_or_else(|e| e.into_inner()).finish(app, ui);
}

fn memory_editors(app: &mut JarvisApp, ui: &mut egui::Ui) {
    if private_notes::show(app, ui) {
        return;
    }
    let changed = collapsible_section(ui, "project-advice", "Vad Anton har lärt sig", "", false, |ui| {
        use jarvis_core::shadow::Version;
        let mut enabled = app.prefs.shadow_version == Version::LinUcb1;
        let shadow_changed = row(ui, "Skuggläge · LinUCB 1", "Jämför tidigare modellval inom samma projekt, roll, tjänst och nivå. Minst fem försök per alternativ. Påverkar inga körningar.", |ui| toggle(ui, &mut enabled));
        if shadow_changed {
            app.prefs.shadow_version = if enabled { Version::LinUcb1 } else { Version::Off };
        }
        let changed = row(ui, "Använd projektråd", "Ge agenter råd utifrån upprepade problem, det du har lärt Anton, tidigare arbete och sammanfattningar av samtal.", |ui| toggle(ui, &mut app.prefs.project_advice));
        if let Some(error) = app.services.observations_error.lock().unwrap().as_ref() {
            ui.colored_label(pal().red, tr("Kunde inte uppdatera historiken. {error}").replace("{error}", error));
        }
        let report = app.sup.observations();
        let (mut found, mut measured) = (taught::show(app, ui, &report.taught, &report.suggested, &report.dropped), false);
        let mut forget = None;
        let words = crate::language::Words::new(&app.prefs.ui_language);
        for team in app.snap.chats() {
            let lessons = report.lessons.get(team.id());
            let evidence = report.teams.get(team.id()).filter(|e| e.attempts > 0 || e.returned > 0 || !e.advice().is_empty());
            if lessons.is_none() && evidence.is_none() { continue; }
            found = true;
            ui.add_space(S2);
            ui.label(theme::title(&team.chat_name));
            for lesson in lessons.into_iter().flatten() {
                ui.label(lesson_line(words, lesson));
            }
            if lessons.is_some() && ui.push_id(team.id(), |ui| ui.add(secondary(words.text("Forget these lessons")))).inner
                .on_hover_text(words.text("Anton starts learning again in this project. Tasks and comments are kept.")).clicked()
            {
                forget = Some(team.id().to_owned());
            }
            let Some(e) = evidence else { continue };
            measured = true;
            ui.label(tr("{ok} av {all} försök lyckades · {slow} långa körningar eller tidsgränser · {returned} returer · {limited} kvotstopp · {full} fulla historiker")
                .replace("{ok}", &e.succeeded.to_string()).replace("{all}", &e.attempts.to_string())
                .replace("{slow}", &e.slow.to_string()).replace("{returned}", &e.returned.to_string())
                .replace("{limited}", &e.limited.to_string()).replace("{full}", &e.context.to_string()));
            if let Some((before, now)) = e.comparison() {
                ui.label(tr("Lyckade försök, föregående tio jämfört med senaste tio: {before}/10 → {now}/10")
                    .replace("{before}", &before.to_string()).replace("{now}", &now.to_string()));
            }
            for tip in e.advice() { ui.label(tr(tip)); }
            for choice in e.shadow.suggestions(app.prefs.shadow_version) {
                ui.label(crate::language::tr_text(format!("Skuggval · {} · {} · nivå {} → {} ({}) · {} av {} lyckade försök",
                    choice.role, choice.provider, choice.tier, choice.model, choice.effort, choice.successes, choice.samples)));
            }
        }
        if let Some(team) = forget {
            app.work(&format!("forget:{team}"), move |sup| sup.forget_lessons(&team), |app, result| { app.act(result); });
        }
        if measured {
            ui.label(small(tr("Senaste sju dagarna. Högst 20 försök och 10 granskningar per projekt bland de 2 000 senaste händelserna. Ett lyckat försök säger inget om en leverans är verifierad.")));
        }
        if !found { ui.label(tr("Inga observationer att visa ännu.")); }
        changed || shadow_changed
    });
    if changed { app.keep_prefs(ui.ctx()); }
    ui.add(egui::Label::new(RichText::new(tr("Det här kommer alla agenter i alla team ihåg om dig, dina projekt och hur du vill ha det. Varje minne visar varifrån det kom. Du kan fråga varför, rätta, fästa eller glömma det.")).size(14.0).color(pal().ink2)).wrap());
    ui.add_space(10.0);

    let scope = ui.scope_id().with(("shared-memory", app.store.path()));
    let controller = shared_memory::state(ui, scope);
    let mut shared = controller.lock().unwrap_or_else(|e| e.into_inner());
    shared.poll(app);

    let search_id = scope.with("search");
    let mut query: String = ui.data_mut(|d| d.get_temp::<String>(search_id)).unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tr("Sök i minnet")).size(14.0).color(pal().ink2));
        let width = ui.available_width().min(360.0);
        let resp = ui.add(egui::TextEdit::singleline(&mut query).id(scope.with("search-field")).hint_text(tr("t.ex. svenska eller K:")).desired_width(width));
        crate::text_menu::attach(resp, &mut query);
    });
    ui.data_mut(|d| d.insert_temp(search_id, query.clone()));
    ui.add_space(8.0);

    let why_key = scope.with("why");
    let expanded: String = ui.data_mut(|d| d.get_temp::<String>(why_key)).unwrap_or_default();
    let Some(list) = shared.list(app, ui, &query, &expanded) else { return };
    let items = &list.items;
    shared.keep_unlisted_draft(app, ui, items);
    if items.is_empty() {
        let msg = if query.trim().is_empty() {
            "Inget sparat minne än. Agenterna lägger till saker när de lär sig något om dig eller ditt arbete."
        } else {
            "Inga minnen matchar sökningen."
        };
        ui.add(egui::Label::new(RichText::new(tr(msg)).size(14.0).color(pal().ink2)).wrap());
        return;
    }

    ui.label(small(tr("{count} minnen · agenterna får fästa, senaste och passande minnen inom {limit} tecken")
        .replace("{count}", &items.len().to_string())
        .replace("{limit}", &jarvis_core::memory::PROMPT_BUDGET.to_string())));
    ui.add_space(S2);

    shared.scroll(scope).show_viewport(ui, |ui, viewport| {
        ui.set_width(ui.available_width());
        shared.visible_cards(ui, viewport, items, |ui, m, shared| {
            #[cfg(test)]
            shared_memory::CARD_DRAWS.set(shared_memory::CARD_DRAWS.get() + 1);
            let row = scope.with(&m.id);
            hover_row(ui, row, |ui, over| {
                ui.add(egui::Label::new(RichText::new(&m.text).size(16.0).color(pal().ink)).wrap());
                let mut source_line = format!(
                    "Från {} ({}) · {}",
                    memory_who(&m.source_who),
                    memory_kind(&m.source_kind),
                    memory_day(m.created_at)
                );
                let team_name = m.source_team_id.as_deref().and_then(|id| list.team_names.get(id));
                if let Some(name) = team_name {
                    source_line.push_str(&format!(" · team {name}"));
                }
                if let Some(folder) = m.source_team_id.as_deref().and_then(|id| id.strip_prefix("project:")) {
                    source_line.push_str(&format!(" · {folder}"));
                }
                beside(ui, row, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if m.pinned {
                            ui.label(RichText::new(tr("Fäst")).font(medium(12.0)).color(pal().ink));
                        }
                        ui.label(small(tr_text(source_line)));
                    });
                    if let Some(by) = &m.corrected_by {
                        let when = m.corrected_at.map(memory_day).unwrap_or_default();
                        ui.label(small(tr_text(format!("Rättad av {} · {when}", memory_who(by)))));
                    }
                }, |ui| in_order(ui, row.with("actions"), |ui| {
                    // An open note keeps its buttons in sight.
                    theme::reveal(ui, row.with("reveal"), over || expanded == m.id || shared.editing(&m.id), |ui| {
                        if ui.add(quiet("Varför?")).clicked() {
                            ui.data_mut(|d| {
                                if expanded == m.id {
                                    d.remove_temp::<String>(why_key);
                                } else {
                                    d.insert_temp(why_key, m.id.clone());
                                }
                            });
                        }
                        shared.buttons(app, ui, m);
                    });
                }));

                if expanded == m.id {
                    egui::Frame::new().fill(pal().sunken).corner_radius(egui::CornerRadius::same(R_SM)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                        ui.label(small(tr_text(format!("Varför: {} angav detta {}", memory_who(&m.source_who), memory_day(m.created_at)))));
                        if let Some(name) = team_name {
                            ui.label(small(tr_text(format!("Team: {name}"))));
                        }
                        if let Some(text) = &list.excerpt {
                            ui.label(small(format!("Meddelande: {text}")));
                        }
                        if let Some(by) = &m.corrected_by {
                            ui.label(small(tr_text(format!("Rättad av {} · {}", memory_who(by), m.corrected_at.map(memory_day).unwrap_or_default()))));
                        }
                        if !m.active {
                            ui.label(small(tr("Glömt (sparas bara i historiken).")));
                        }
                    });
                }
                if shared.editing(&m.id) {
                    shared.editor(app, ui);
                }
            });
            hairline(ui);
        });
    });
}

pub fn voice(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let needed_key = crate::voice::key_name(&app.prefs.stt_service);
    let has_key = needed_key.map(|k| app.store.secret_value(k).is_some()).unwrap_or(true);
    let data_dir = app.data_dir.clone();
    let dl = crate::voice::download_status();
    let voices_id = egui::Id::unique("voices");
    type VoiceList = std::sync::Arc<std::sync::OnceLock<Result<Vec<String>, String>>>;
    let probe = ui.data_mut(|d| d.get_temp::<VoiceList>(voices_id)).unwrap_or_else(|| {
        let probe = VoiceList::default();
        ui.data_mut(|d| d.insert_temp(voices_id, probe.clone()));
        let result = probe.clone();
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            if result.set(crate::voice::installed_voices()).is_err() {
                eprintln!("Windows-rösterna har redan hämtats");
            }
            ctx.request_repaint();
        });
        probe
    });
    let mut start_dl: Option<crate::voice::LocalModel> = None;
    let p = &mut app.prefs;
    let mut changed = false;
    changed |= section(ui, "Prata med Anton", |ui| {
        let mut c = false;
        c |= row(ui, "Röststyrning", "Håll tangenten nedtryckt, prata och släpp. Det du säger skickas till Anton som om du skrivit det.", |ui| toggle(ui, &mut p.voice_input));
        c |= row(ui, "Tangent", "Fungerar när Anton-fönstret är aktivt. Du kan också klicka på mikrofonen i Anton-rutan.", |ui| {
            let mut c = false;
            egui::ComboBox::from_id_salt("voice-key").selected_text(&p.voice_key).show_ui(ui, |ui| {
                for k in ["F8", "F9", "F10", "F12", "Insert", "Pause"] {
                    c |= ui.selectable_value(&mut p.voice_key, k.to_string(), k).changed();
                }
            });
            c
        });
        c |= row(ui, "Taltjänst", "Gör om tal till text. Lokal Whisper är gratis och kräver ingen nyckel.", |ui| {
            let mut c = false;
            let stt_label = match p.stt_service.as_str() {
                "openai" => "OpenAI",
                "groq" => "Groq (snabb, gratisnivå)",
                _ => "Lokal (Whisper, gratis)",
            };
            egui::ComboBox::from_id_salt("stt").selected_text(crate::language::tr(stt_label)).show_ui(ui, |ui| {
                c |= ui.selectable_value(&mut p.stt_service, "local".to_string(), crate::language::tr("Lokal (Whisper, gratis)")).changed();
                c |= ui.selectable_value(&mut p.stt_service, "openai".to_string(), crate::language::tr("OpenAI")).changed();
                c |= ui.selectable_value(&mut p.stt_service, "groq".to_string(), crate::language::tr("Groq (snabb, gratisnivå)")).changed();
            });
            c
        });
        if let Some(key_env) = needed_key.filter(|_| !has_key) {
            ui.colored_label(pal().ochre, crate::language::tr_text(format!("Nyckeln {key_env} saknas. Anton använder lokal Whisper tills du lägger till nyckeln under API-nycklar.")));
            ui.add_space(S2);
        }
        if needed_key.is_none() || !has_key {
            let (model, best) = (crate::voice::LocalModel::chosen(p), crate::voice::LocalModel::best(p));
            c |= row(ui, "Lokal modell", "Snabb svarar fortare. Bättre hör svenska tydligare.", |ui| {
                let mut c = false;
                egui::ComboBox::from_id_salt("voice-model").selected_text(crate::language::tr(model.label())).show_ui(ui, |ui| {
                    c |= ui.selectable_value(&mut p.voice_model, "small".to_string(), crate::language::tr(best.label())).changed();
                    c |= ui.selectable_value(&mut p.voice_model, "base".to_string(), crate::language::tr(crate::voice::LocalModel::Base.label())).changed();
                });
                c
            });
            let ready = crate::voice::local_ready(&data_dir, model);
            let swedish = model == crate::voice::LocalModel::Swedish;
            let status_help = if ready && swedish {
                // The licence asks for the maker's name where the model is used.
                "Klang AI · CC BY 4.0 · NVIDIA Parakeet TDT 0.6B v3"
            } else if ready {
                "Whisper och den valda modellen finns på datorn och fungerar utan internet."
            } else {
                "Laddas ner automatiskt första gången du pratar, eller klicka på Ladda ner nu."
            };
            row(ui, if swedish { model.short_label() } else { "Lokal Whisper" }, status_help, |ui| {
                match &dl {
                    crate::voice::DownloadState::Running { step, done_bytes, total_bytes, .. } => {
                        ui.ctx().request_repaint();
                        ui.horizontal(|ui| {
                            let label = match total_bytes {
                                Some(t) if *t > 0 => {
                                    let pct = ((*done_bytes as f64 / *t as f64) * 100.0).clamp(0.0, 100.0);
                                    format!("{} {:.0} % ({:.0} / {:.0} MB)", crate::language::tr_text(step), pct, *done_bytes as f64 / 1_048_576.0, *t as f64 / 1_048_576.0)
                                }
                                _ => crate::language::tr_text(step),
                            };
                            ui.label(RichText::new(label).size(14.0).color(pal().ink));
                            ui.add(egui::Spinner::new().size(16.0).color(pal().accent_ink));
                        });
                    }
                    _ if ready => {
                        ui.label(RichText::new(crate::language::tr("Redo på datorn")).size(14.0).color(pal().ink2));
                    }
                    _ => {
                        if ui.add(secondary("Ladda ner")).clicked() {
                            start_dl = Some(model);
                        }
                    }
                }
                false
            });
            if let crate::voice::DownloadState::Running { done_bytes, total_bytes: Some(total), .. } = &dl {
                if *total > 0 {
                    let frac = (*done_bytes as f32 / *total as f32).clamp(0.0, 1.0);
                    let w = ui.available_width().min(480.0).max(160.0);
                    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 8.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, egui::CornerRadius::same(4), pal().sunken);
                    let fill = egui::Rect::from_min_size(r.min, egui::vec2(r.width() * frac, r.height()));
                    ui.painter().rect_filled(fill, egui::CornerRadius::same(4), pal().blue);
                    ui.add_space(S2);
                }
            } else if let crate::voice::DownloadState::Failed(err) = &dl {
                ui.colored_label(pal().red, crate::language::tr_text(err));
                ui.add_space(8.0);
            }
        }
        c |= row(ui, "Språk", "Språket du pratar. Standard är svenska; Anton översätter inte.", |ui| {
            let mut ch = false;
            let lang_label = match p.voice_language.as_str() {
                "sv" => "Svenska (sv)",
                "en" => "Engelska (en)",
                "auto" => "Automatiskt (sv/en)",
                other => other,
            };
            egui::ComboBox::from_id_salt("voice-lang").selected_text(crate::language::tr(lang_label)).show_ui(ui, |ui| {
                ch |= ui.selectable_value(&mut p.voice_language, "sv".to_string(), crate::language::tr("Svenska (sv)")).changed();
                ch |= ui.selectable_value(&mut p.voice_language, "en".to_string(), crate::language::tr("Engelska (en)")).changed();
                ch |= ui.selectable_value(&mut p.voice_language, "auto".to_string(), crate::language::tr("Automatiskt (sv/en)")).changed();
            });
            ch
        });
        c |= row(ui, "Samtalsläge", "Lyssnar hela tiden, skickar när du tystnar och läser svaret högt med en svensk röst. Prata igen för att avbryta Anton.", |ui| toggle(ui, &mut p.voice_conversation));
        c
    });
    if let Some(model) = start_dl {
        crate::voice::start_download(data_dir, model);
    }
    changed |= section(ui, "Anton svarar med röst", |ui| {
        let mut c = false;
        c |= row(ui, "Läs upp svar", "Anton läser upp det den skriver till dig.", |ui| toggle(ui, &mut p.speak_replies));
        c |= row(ui, "Röst", "Rösterna som finns i Windows. Svenska röster läggs till under Windows inställningar › Tid och språk › Tal.", |ui| {
            let mut c = false;
            let shown = if p.voice_name.is_empty() { crate::language::tr("Första svenska").to_string() } else { p.voice_name.clone() };
            egui::ComboBox::from_id_salt("voice-name").selected_text(shown).width(260.0).show_ui(ui, |ui| {
                c |= ui.selectable_value(&mut p.voice_name, String::new(), crate::language::tr("Första svenska")).changed();
                match probe.get() {
                    None => { ui.label(crate::language::tr("Hämtar Windows-röster…")); }
                    Some(Err(message)) => {
                        ui.label(crate::language::tr_text(message));
                        if ui.button(crate::language::tr("Försök igen")).clicked() {
                            ui.data_mut(|d| d.remove::<VoiceList>(voices_id));
                        }
                    }
                    Some(Ok(voices)) => for v in voices {
                        c |= ui.selectable_value(&mut p.voice_name, v.clone(), v).changed();
                    }
                }
            });
            c
        });
        c |= slider_row(ui, "Tempo", "", egui::Slider::new(&mut p.voice_rate, -5..=5));
        if ui.add(secondary("\u{E3D0} Testa rösten")).clicked() {
            let (v, r) = (p.voice_name.clone(), p.voice_rate);
            app.services.voice.speak("Hej, det är Anton. Allt är redo.", v.split(" (").next().unwrap_or(""), r);
        }
        c
    });
    changed |= section(ui, "Ordlista för rösten", |ui| {
        ui.add(egui::Label::new(RichText::new(tr("Namn och ord som Whisper ska stava rätt, till exempel Anton, DaVinci Resolve och RunPod. Egna ord sparas bara lokalt på datorn.")).size(14.0).color(pal().ink2)).wrap());
        ui.add_space(S1);
        let mut c = false;
        // Collect removals first so the list can be edited inside the loop below.
        let mut remove: Option<usize> = None;
        for (i, word) in p.voice_glossary.iter().enumerate() {
            let id = ui.scope_id().with(("glossary", word));
            hover_row(ui, id, |ui, over| {
                ui.horizontal(|ui| {
                    column(ui, (ui.available_width() - 48.0).clamp(80.0, 320.0), RichText::new(word).size(14.0).color(pal().ink));
                    theme::reveal(ui, id.with("reveal"), over, |ui| {
                        let hint = tr("Ta bort ordet");
                        let button = ui.add(quiet("\u{E4A6}")).on_hover_text(hint);
                        theme::accessible(ui, &button, egui::Role::Button, &format!("{hint}: {word}"), button.rect, R_SM);
                        if button.clicked() {
                            remove = Some(i);
                        }
                    });
                });
            });
        }
        if let Some(i) = remove {
            p.voice_glossary.remove(i);
            c = true;
        }
        ui.add_space(6.0);
        let new_id = egui::Id::unique("glossary-new");
        let mut new_word: String = ui.data_mut(|d| d.get_temp::<String>(new_id)).unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            let width = ui.available_width().min(320.0);
            let resp = ui.add(egui::TextEdit::singleline(&mut new_word).hint_text(tr("Lägg till ett eget ord eller namn")).desired_width(width));
            let resp = crate::text_menu::attach(resp, &mut new_word);
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let add = (ui.add(secondary("Lägg till")).clicked() || enter) && !new_word.trim().is_empty();
            if add {
                let w = new_word.trim().to_string();
                let exists = p.voice_glossary.iter().any(|x| x.eq_ignore_ascii_case(&w));
                if !exists {
                    p.voice_glossary.push(w);
                    c = true;
                }
                new_word.clear();
            }
        });
        ui.data_mut(|d| d.insert_temp(new_id, new_word));
        ui.add_space(6.0);
        let defaults: Vec<String> = jarvis_core::prefs::DEFAULT_VOICE_GLOSSARY.iter().map(|w| w.to_string()).collect();
        if p.voice_glossary != defaults && ui.add(secondary("Återställ standard")).clicked() {
            p.voice_glossary = defaults;
            c = true;
        }
        c
    });
    if changed {
        app.keep_prefs(ui.ctx());
    }
}

/// How the computer is doing in one sentence, what needs a look, and the numbers behind it.
fn health(app: &JarvisApp, ui: &mut egui::Ui, s: &jarvis_core::syswatch::Snapshot) {
    use jarvis_core::syswatch::Warning;
    let p = &app.prefs;
    let headline = match s.warning_details(p.disk_warn_gb, p.ram_warn_pct).next() {
        None => "Datorn mår bra",
        Some(Warning::LowDisk { .. }) => "Lite plats kvar på en disk",
        Some(Warning::HighMemory { .. }) => "Lite minne kvar",
        Some(_) => "Ett program behöver ses över",
    };
    ui.label(RichText::new(tr(headline)).font(semibold(20.0)).color(pal().ink));
}

/// How full the disks and the memory are, and what is worth a warning.
fn room_left(app: &JarvisApp, ui: &mut egui::Ui, s: &jarvis_core::syswatch::Snapshot, cpu: Option<f32>) {
    let p = &app.prefs;
    section(ui, "Diskar och minne", |ui| {
        for warning in s.warnings(p.disk_warn_gb, p.ram_warn_pct) {
            ui.add(egui::Label::new(RichText::new(format!("\u{E4E0}  {}", tr_text(warning))).color(pal().ochre)).wrap());
        }
        let free = |gb: f64| tr_text(format!("{gb:.0} GB ledigt"));
        if let Some(cpu) = cpu {
            meter(ui, tr("Processor"), cpu / 100.0, &format!("{cpu:.0} %"), false);
        }
        meter(ui, tr("Minne"), (s.ram_pct() / 100.0) as f32, &free(s.ram_total_gb - s.ram_used_gb), s.ram_pct() > f64::from(p.ram_warn_pct));
        for g in &s.gpus {
            meter(ui, tr("Grafikkort"), (g.mem_used_mb / g.mem_total_mb.max(1.0)) as f32, &free((g.mem_total_mb - g.mem_used_mb) / 1024.0), false);
        }
        for d in &s.drives {
            meter(ui, &d.letter, (1.0 - d.free_gb / d.total_gb.max(1.0)) as f32, &free(d.free_gb), d.free_gb < f64::from(p.disk_warn_gb));
        }
        false
    });
}

/// How much of something is in use: its name, a bar and the number, in the same columns each time.
fn meter(ui: &mut egui::Ui, name: &str, used: f32, text: &str, warn: bool) {
    ui.horizontal(|ui| {
        column(ui, 110.0, RichText::new(name).size(14.0).color(pal().ink));
        let width = (ui.available_width() - 130.0).max(40.0);
        let (r, _) = ui.allocate_exact_size(egui::vec2(width, 6.0), egui::Sense::hover());
        ui.painter().rect_filled(r, egui::CornerRadius::same(3), pal().sunken);
        let fill = egui::Rect::from_min_size(r.min, egui::vec2(r.width() * used.clamp(0.0, 1.0), r.height()));
        ui.painter().rect_filled(fill, egui::CornerRadius::same(3), if warn { pal().ochre } else { pal().ink3 });
        column(ui, 110.0, RichText::new(text).size(14.0).color(pal().ink2));
    });
}

/// The raw readings, for the folded part of the page and for the clipboard.
fn readings(app: &JarvisApp, res: &jarvis_core::resources::ResourceStats, s: Option<&jarvis_core::syswatch::Snapshot>) -> Vec<String> {
    let t = &res.telemetry;
    let missing = || tr("saknar mätvärde").to_owned();
    let percent = |value: Option<f32>| value.map_or_else(missing, |v| format!("{v:.0} %"));
    let ram = t.free_ram_mb.map_or_else(missing, |m| tr_text(format!("{:.1} GB ledigt", m as f64 / 1024.0)));
    let gpu = match (t.gpu_util_pct, t.vram_free_mb, t.vram_total_mb) {
        (Some(u), Some(f), Some(tot)) => tr_text(format!("{u:.0} % · {:.1}/{:.1} GB VRAM ledigt", f as f64 / 1024.0, tot as f64 / 1024.0)),
        _ => missing(),
    };
    let k = t.k_free_gb.map_or_else(missing, |g| tr_text(format!("{g:.1} GB ledigt")));
    let latency = t.ui_latency_ms.map_or_else(missing, |ms| format!("{ms} ms"));
    let mut lines = vec![
        tr_text(format!("Status: {} · {}", tr(res.pressure.label()), tr_text(&res.reason))),
        tr(app.prefs.resource_mode.help()).to_owned(),
        tr_text(format!("Trådar: {} bygg / {} test · Aktivt: {} · Kö: {}",
            res.effective_build_threads, res.effective_test_threads, res.active_count, res.queued_count)),
        format!("CPU: {} (Anton: {}) · RAM: {ram} · GPU: {gpu} · Disk-I/O: {} · K: {k}",
            percent(t.total_cpu_pct), percent(t.jarvis_cpu_pct), percent(t.disk_busy_pct)),
        tr_text(format!("Temperatur: CPU {} · GPU {} · Kötid: {} ms · UI: {latency}", tr(&res.cpu_temp_label), tr(&res.gpu_temp_label), t.queue_wait_ms)),
    ];
    if res.job_object_active {
        lines.push(tr("Agentgräns på").to_owned());
    }
    for g in s.iter().flat_map(|s| &s.gpus) {
        lines.push(tr("{name} · {load} % upptagen · {heat} °C").replace("{name}", &g.name)
            .replace("{load}", &format!("{:.0}", g.util_pct)).replace("{heat}", &format!("{:.0}", g.temp_c)));
    }
    lines
}

/// A running program with its memory and a way to close it.
fn program(ui: &mut egui::Ui, p: &Proc, kill: &mut Option<(u32, String)>) {
    ui.horizontal(|ui| {
        column(ui, (ui.available_width() - 180.0).clamp(80.0, 320.0), RichText::new(&p.name).size(14.0).color(pal().ink));
        column(ui, 80.0, RichText::new(format!("{:.0} MB", p.mb)).size(14.0).color(pal().ink2));
        if ui.add(quiet("Stäng")).on_hover_text(tr("Avslutar programmet direkt. Osparat försvinner.")).clicked() {
            *kill = Some((p.pid, p.name.clone()));
        }
    });
}

pub fn computer(app: &mut JarvisApp, ui: &mut egui::Ui) {
    app.services.sys_fast = true;
    let res = app.sup.resource_stats();
    let snap = app.services.sys.lock().unwrap().clone();
    // The first reading takes a moment. The line keeps its height, so nothing below it moves.
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_height(28.0);
        match &snap {
            Some(s) => health(app, ui, s),
            None => {
                ui.add(egui::Spinner::new().size(16.0).color(pal().ink2));
                ui.label(RichText::new(tr("Läser av datorn…")).size(14.0).color(pal().ink2));
            }
        }
    });
    ui.add_space(S3);

    // Machine-wide resource queue & controls (always available, zero model calls).
    let mut mode = app.prefs.resource_mode;
    let mode_before = mode;
    let mut stop_member: Option<(String, String)> = None;
    section(ui, "Resurskö & datorlast", |ui| {
        row(ui, "Resursläge", "Hur mycket av datorn Anton får använda i bakgrunden.", |ui| {
            segmented(
                ui,
                &mut mode,
                &[
                    (jarvis_core::resources::ResourceMode::Quiet, "Tyst"),
                    (jarvis_core::resources::ResourceMode::Balanced, "Balanserat"),
                    (jarvis_core::resources::ResourceMode::Performance, "Prestanda"),
                ],
            )
        });
        let load = if res.paused_heavy { "Allt tungt arbete är pausat" } else { res.pressure.label() };
        row(ui, "Byggen, tester och lokala modeller", load, |ui| {
            if res.paused_heavy {
                if ui.add(primary("Återuppta")).clicked() {
                    app.sup.resume_heavy();
                    app.toast("Tungt arbete återupptaget");
                }
            } else if ui.add(secondary("Pausa allt tungt")).clicked() {
                app.sup.pause_heavy();
                app.toast_info("Allt tungt arbete är pausat");
            }
            false
        });
        for (on, why) in [(res.telemetry.game_lock_active, "Spellås aktivt"), (res.telemetry.playing, "Ett spel är igång")] {
            if on {
                ui.label(RichText::new(tr(why)).size(14.0).color(pal().ink2));
            }
        }
        let busy_agents: Vec<(String, String, String)> = app
            .snap
            .teams
            .iter()
            .filter(|tv| tv.launched)
            .flat_map(|tv| {
                tv.members.iter().filter_map(move |m| {
                    tv.rt(&m.id).status.is_busy().then(|| (m.id.clone(), m.name.clone(), tv.team().name.clone()))
                })
            })
            .collect();
        for (mid, mname, tname) in busy_agents {
            row_named(ui, &format!("{tname} / {mname}"), "", |ui, _| {
                if ui.add(secondary("Stoppa agent")).on_hover_text(tr("Avbryter bara denna agents pågående tur")).clicked() {
                    stop_member = Some((mid, mname.clone()));
                }
                false
            });
        }
        false
    });
    if mode != mode_before {
        app.prefs.resource_mode = mode;
        if app.save_prefs() {
            app.sup.set_resource_mode(mode);
            app.toast(format!("Resursläge: {}", mode.label()));
        }
    }
    if let Some((mid, mname)) = stop_member {
        app.work(&format!("stop:{mid}"), move |sup| sup.owner_stop(&mid), move |app, result| {
            if app.act(result).is_some() {
                app.toast_info(format!("Stoppade agenten {mname}"));
            }
        });
    }
    if let Some(s) = &snap {
        room_left(app, ui, s, res.telemetry.total_cpu_pct);
    }
    collapsible_section(ui, "computer-details", "Detaljer", "", false, |ui| {
        let mut lines = readings(app, &res, snap.as_ref());
        for line in &lines {
            ui.add(egui::Label::new(RichText::new(line).size(14.0).color(pal().ink2)).wrap());
        }
        ui.add_space(S1);
        ui.label(theme::title(tr("Bildflyt och minne")));
        let frames = tr_text(&app.services.diagnostics.display);
        ui.add(egui::Label::new(RichText::new(&frames).size(14.0).color(pal().ink2)).wrap())
            .on_hover_text(tr("Tid mellan de senaste 480 UI-uppdateringarna. Skärmens faktiska visning mäts separat. CPU och minne gäller bara Anton."));
        if ui.add(secondary("\u{E196} Kopiera rapport")).clicked() {
            lines.push(frames);
            ui.ctx().copy_text(lines.join("\n"));
        }
        false
    });
    ui.add_space(S4);
    let Some(s) = snap else { return };
    let mut action: Option<usize> = None;
    let cleaning = app.services.jobs_running();
    section(ui, "Städa", |ui| {
        for (i, (label, help)) in jarvis_core::syswatch::CLEANUPS.iter().enumerate() {
            row(ui, label, help, |ui| {
                if ui.add_enabled(!cleaning, secondary("Städa")).clicked() {
                    action = Some(i);
                }
                false
            });
        }
        false
    });
    match action {
        Some(BIN) => {
            app.dialog = Some(Dialog::Confirm {
                title: "Tömma papperskorgen?".into(),
                body: jarvis_core::syswatch::CLEANUPS[BIN].1.into(),
                action: ConfirmAction::CleanUp(BIN),
            });
        }
        Some(i) => app.confirm(ConfirmAction::CleanUp(i)),
        None => {}
    }
    let mut kill: Option<(u32, String)> = None;
    // The list is sorted again every few seconds. It waits while the pointer is over it, so a
    // click always closes the program it was aimed at.
    let held = egui::Id::unique("programs-under-pointer");
    let (hung, top) = ui.data(|d| d.get_temp::<Programs>(held)).unwrap_or_else(|| (s.hung.clone(), s.top.clone()));
    let list = ui.scope(|ui| section(ui, "Program", |ui| {
        if !hung.is_empty() {
            ui.label(RichText::new(tr("Svarar inte")).font(medium(14.0)).color(pal().ochre));
            for p in &hung {
                program(ui, p, &mut kill);
            }
            ui.add_space(S2);
        }
        ui.label(RichText::new(tr("Använder mest minne")).size(14.0).color(pal().ink2));
        for p in top.iter().take(10) {
            program(ui, p, &mut kill);
        }
        false
    }));
    let over = ui.rect_contains_pointer(list.response.rect);
    ui.data_mut(|d| {
        if over {
            d.insert_temp::<Programs>(held, (hung, top));
        } else {
            d.remove::<Programs>(held);
        }
    });
    if let Some((pid, name)) = kill {
        app.dialog = Some(Dialog::Confirm {
            title: format!("Stänga {name}?"),
            body: "Avslutar programmet direkt. Osparat försvinner.".into(),
            action: ConfirmAction::CloseProgram(pid, name),
        });
    }
    let p = &mut app.prefs;
    let changed = section(ui, "Bevakning", |ui| {
        let mut c = false;
        c |= row(ui, "Håll koll på datorn", "Anton säger till när något håller på att ta slut, när ett program kraschar och när ett program belastar datorn ovanligt länge.", |ui| toggle(ui, &mut p.pc_watch));
        c |= row(ui, "Vänta medan du spelar", "Inga byggen, tester eller lokala modeller startar medan ett spel används. De fortsätter av sig själva efteråt. Inget om dina spel sparas eller skickas.", |ui| toggle(ui, &mut p.wait_while_playing));
        c |= slider_row(ui, "Varna under", "Ledigt utrymme på en disk.", egui::Slider::new(&mut p.disk_warn_gb, 5..=200).suffix(" GB"));
        c |= slider_row(ui, "Varna över", "Använt minne.", egui::Slider::new(&mut p.ram_warn_pct, 50..=99).suffix(" %"));
        c
    });
    if changed {
        app.keep_prefs(ui.ctx());
    }
}

pub fn connections(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let team_names: Vec<String> = app.snap.teams.iter().map(|t| t.team().name.clone()).collect();
    let p = &mut app.prefs;
    let mut changed = false;
    let mut test_push = false;
    changed |= collapsible_section(ui, "agent-tools", "Tjänster och behörigheter", "", false, |ui| {
        note(ui, tr("Gäller Antons inbyggda agentverktyg i alla projekt. Separata program och externa verktyg har egna behörigheter."));
        let mut edited = false;
        for (tool, title, configured) in [
            ("calendar", "Läsa kalendern och visa dagens möten", !p.calendar_ics.trim().is_empty()),
            ("send_email", "Skicka e-post till godkända mottagare", !p.smtp_host.trim().is_empty() && !p.smtp_user.trim().is_empty()),
            ("discord_post", "Publicera i Discord", !p.discord_webhook.trim().is_empty()),
            ("ssh_run", "Köra kommandon på godkända SSH-värdar", !p.ssh_hosts.trim().is_empty()),
            ("screenshot", "Ta skärmdumpar av datorn", true),
        ] {
            let mut allow = !p.blocked_tools.contains(tool);
            let help = if configured {"Tillåt verktyget"} else {"Anslut tjänsten nedan för att använda verktyget"};
            if row(ui, title, help, |ui| toggle(ui, &mut allow)) {
                if allow { p.blocked_tools.remove(tool); } else { p.blocked_tools.insert(tool.to_owned()); }
                edited = true;
            }
        }
        ui.add_space(S3);
        ui.label(theme::title(tr("Bara i huvudchatten")));
        note(ui, tr("Anton kan läsa status på begäran. Spara nycklarna under API-nycklar med delning avstängd. Spotify kräver en giltig åtkomsttoken. GitHub räknar upp till 100 olästa notiser."));
        for (code,title,key) in jarvis_core::service_status::PROBES {
            let mut active = p.status_services.contains(code);
            if row(ui,title,key,|ui| toggle(ui,&mut active)) {
                if active { p.status_services.insert(code.to_owned()); } else { p.status_services.remove(code); }
                edited = true;
            }
        }
        if p.status_services.contains("home") {
            edited |= row(ui,"Enhet","Home Assistant på den här datorn",|ui| text(ui,&mut p.home_entity,"light.kitchen",230.0));
        }
        ui.add_space(S3);
        ui.label(theme::title(tr("Genvägar på datorn")));
        note(ui, tr("Tillåt Anton att öppna valda sidor eller Windows-program från huvudchatten."));
        ui.horizontal_wrapped(|ui| {
            for &(code,label,_) in jarvis_core::destinations::TARGETS {
                let mut selected = p.desktop_targets.contains(code);
                if ui.checkbox(&mut selected,label).changed() {
                    if selected { p.desktop_targets.insert(code.to_owned()); } else { p.desktop_targets.remove(code); }
                    edited = true;
                }
            }
        });
        edited
    });
    let mut start_phone = false;
    let mobile_sum = if p.mobile_on { "På" } else { "Av" };
    changed |= collapsible_section(ui, "mobile", "Mobilappen", mobile_sum, true, |ui| {
        let mut c = false;
        c |= row(ui, "Anslut Mac och iPhone", "Använd samma Anton, projekt och meddelanden via Tailscale. Låt Windows-datorn vara igång.", |ui| {
            let c = toggle(ui, &mut p.mobile_on);
            if c && p.mobile_on {
                start_phone = true;
            }
            c
        });
        if p.mobile_on {
            phone_app(ui, p, &mut c);
        }
        c
    });
    let push_sum = if p.phone_push { "På" } else { "Av" };
    changed |= collapsible_section(ui, "push", "Notiser till mobilen", push_sum, false, |ui| {
        let mut c = false;
        c |= row(ui, "Notiser via ntfy", "Via den gratis appen ntfy. Du får en notis när något behöver dig och kan svara direkt i notisen. Skriver du ett meddelande till svarskanalen går det till Anton.", |ui| {
            let c = toggle(ui, &mut p.phone_push);
            if p.phone_push {
                p.ensure_topic();
            }
            c
        });
        if p.phone_push {
            ui.label(RichText::new(crate::language::tr("Så kopplar du telefonen:")).size(16.0).color(pal().ink));
            ui.label(RichText::new(tr("1. Installera ntfy (App Store eller Google Play).")).size(14.0).color(pal().ink2));
            ui.label(RichText::new(crate::language::tr("2. Tryck + och prenumerera på kanalen nedan. Den är hemlig, dela den inte.")).size(14.0).color(pal().ink2));
            ui.label(RichText::new(crate::language::tr_text(format!("3. Vill du skriva till Anton: prenumerera också på {}-svar och skriv där.", p.phone_topic))).size(14.0).color(pal().ink2));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&p.phone_topic).monospace().size(14.0).color(pal().ink));
                if ui.add(secondary("\u{E196} Kopiera")).clicked() {
                    ui.ctx().copy_text(p.phone_topic.clone());
                }
                test_push = ui.add(secondary("Skicka en testnotis")).clicked();
            });
            qr(ui, &format!("https://ntfy.sh/{}", p.phone_topic));
            ui.add_space(10.0);
            c |= row(ui, "Skicka bara rubriken", "Texten, med kommandon och fel, går genom ntfy.sh och kan läsas där och av den som vet kanalens namn. Med bara rubriken ser du att något väntar och svarar i Anton.", |ui| toggle(ui, &mut p.phone_titles_only));
        }
        c
    });
    let discord_sum = if p.discord_webhook.trim().is_empty() { "Ej kopplad" } else { "Kopplad" };
    changed |= collapsible_section(ui, "discord", "Discord", discord_sum, false, |ui| {
        row(ui, "Webhook", "Kanalinställningar › Integrationer › Webhooks › Kopiera URL. Agenterna kan posta dit.", |ui| secret_text(ui, &mut p.discord_webhook, "https://discord.com/api/webhooks/…"))
    });
    let ssh_sum = if p.ssh_hosts.trim().is_empty() { "Inga servrar" } else { "Konfigurerad" };
    changed |= collapsible_section(ui, "ssh", "Servrar (SSH)", ssh_sum, false, |ui| {
        row(ui, "Tillåtna värdar", "Namn från din SSH-konfiguration, med komma emellan. Agenterna kör kommandon där med dina egna nycklar.", |ui| text(ui, &mut p.ssh_hosts, "vps1, vps2", 360.0))
    });
    let cal_sum = if p.calendar_ics.trim().is_empty() { "Ej kopplad" } else { "Kopplad" };
    changed |= collapsible_section(ui, "calendar", "Kalender", cal_sum, false, |ui| {
        row(ui, "Hemlig kalenderadress", "Google Kalender: Inställningar › din kalender › Hemlig adress i iCal-format. Outlook: Publicera kalender › ICS.", |ui| secret_text(ui, &mut p.calendar_ics, "https://calendar.google.com/…/basic.ics"))
    });
    let mail_sum = if p.smtp_host.trim().is_empty() { "Ej kopplad" } else { "Kopplad" };
    changed |= collapsible_section(ui, "mail", "E-post", mail_sum, false, |ui| {
        let mut c = false;
        c |= row(ui, "E-postserver (SMTP)", "Gmail: smtp.gmail.com:587. Lägg till ditt applösenord som en nyckel (SMTP_PASSWORD) under API-nycklar.", |ui| text(ui, &mut p.smtp_host, "smtp.gmail.com:587", 360.0));
        c |= row(ui, "Din adress", "Anton skickar från den och alltid till den.", |ui| text(ui, &mut p.smtp_user, "du@gmail.com", 360.0));
        c |= row(ui, "Fler mottagare", "Adresser agenterna också får mejla, med komma emellan.", |ui| text(ui, &mut p.mail_to_owner, "", 360.0));
        c
    });
    let game_sum = if p.handover_on || !p.game_lock_file.trim().is_empty() { "På" } else { "Av" };
    changed |= collapsible_section(ui, "game", "Spel och överlämningar", game_sum, false, |ui| {
        let mut c = row(ui, "Spellåset", "Filen som agenterna låser innan de startar ett spel, så att bara ett automatiskt test körs åt gången.", |ui| text(ui, &mut p.game_lock_file, "", 360.0));
        c |= row(ui, "Läs överlämningar", "När en anteckning i mappen är ny eller ändrad får teamets lead veta det och tar hand om den.", |ui| toggle(ui, &mut p.handover_on));
        if p.handover_on {
            c |= row(ui, "Mapp", "", |ui| text(ui, &mut p.handover_dir, "Välj en mapp med överlämningar", 360.0));
            c |= row(ui, "Till teamet", "Automatiskt: teamet som hör till mappens projekt.", |ui| {
                let shown = if p.handover_team.is_empty() { tr("Automatiskt").to_string() } else { p.handover_team.clone() };
                let mut c = false;
                egui::ComboBox::from_id_salt("handover-team").selected_text(shown).width(240.0).show_ui(ui, |ui| {
                    c |= ui.selectable_value(&mut p.handover_team, String::new(), tr("Automatiskt")).changed();
                    for n in &team_names {
                        c |= ui.selectable_value(&mut p.handover_team, n.clone(), n).changed();
                    }
                });
                c
            });
        }
        c
    });
    if start_phone && app.save_prefs() {
        app.start_phone_app();
    }
    if test_push {
        let topic = app.prefs.phone_topic.clone();
        match jarvis_core::connect::phone_push(&topic, "Anton", "Telefonen är kopplad. Här hamnar allt som behöver dig.", &[]) {
            Ok(()) => app.toast("Testnotisen är skickad"),
            Err(e) => app.toast_err(e.to_string()),
        }
    }
    if changed {
        app.keep_prefs(ui.ctx());
    }
}

/// How far the phone app is set up, and the one next step.
fn phone_app(ui: &mut egui::Ui, p: &mut jarvis_core::prefs::Prefs, changed: &mut bool) {
    use crate::mobile::Tailscale;
    let st = crate::mobile::status().lock().unwrap().clone();
    if let Some(e) = &st.error {
        ui.colored_label(pal().red, e);
    }
    let step = |ui: &mut egui::Ui, t: &str| {
        note(ui, t);
    };
    let mut check_again = false;
    match &st.tailscale {
        Tailscale::Unknown | Tailscale::Checking => {
            ui.label(RichText::new(crate::language::tr("Letar efter Tailscale…")).size(14.0).color(pal().ink2));
        }
        Tailscale::NotInstalled => {
            ui.colored_label(pal().ochre, crate::language::tr("Tailscale behövs, en gång."));
            step(ui, crate::language::tr("1. Installera Tailscale på datorn och logga in."));
            step(ui, crate::language::tr("2. Installera Tailscale i telefonen och logga in med samma konto."));
            ui.horizontal(|ui| {
                ui.hyperlink_to(crate::language::tr("Hämta Tailscale"), "https://tailscale.com/download");
                check_again = ui.add(secondary("Kontrollera igen")).clicked();
            });
        }
        Tailscale::LoggedOut => {
            ui.colored_label(pal().ochre, crate::language::tr("Tailscale är installerat men inte inloggat. Logga in via ikonen vid klockan."));
            check_again = ui.add(secondary("Kontrollera igen")).clicked();
        }
        Tailscale::NeedsHttps(link) => {
            ui.colored_label(pal().ochre, crate::language::tr("Slå på HTTPS en gång i Tailscale, så fungerar mikrofonen och telefonappen."));
            ui.horizontal(|ui| {
                ui.hyperlink_to(crate::language::tr("Öppna Tailscale och slå på HTTPS"), link);
                check_again = ui.add(secondary("Kontrollera igen")).clicked();
            });
        }
        Tailscale::Failed(e) => {
            ui.colored_label(pal().red, format!("Tailscale: {e}"));
            check_again = ui.add(secondary("Försök igen")).clicked();
        }
        Tailscale::Ready(url) => {
            let link = crate::mobile::phone_link(url, &p.mobile_token);
            ui.label(RichText::new(tr("Klart att koppla telefonen.")).font(medium(14.0)).color(pal().ink));
            step(ui, crate::language::tr("Mac: Öppna Anton på Mac och klistra in länken från den här datorn."));
            step(ui, crate::language::tr("iPhone: Starta Tailscale på telefonen."));
            step(ui, crate::language::tr("iPhone: Öppna Anton-appen och skanna koden."));
            ui.add_space(6.0);
            qr(ui, &link);
            step(ui, crate::language::tr("Länken och koden ger tillgång till Anton. Dela dem bara med dina egna enheter."));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = S2;
                ui.label(RichText::new(url).monospace().size(14.0).color(pal().ink));
                if ui.add(secondary("\u{E196} Kopiera länken")).clicked() {
                    ui.ctx().copy_text(link.clone());
                }
                if ui.add(secondary("Byt nyckel")).on_hover_text(crate::language::tr("Alla dina enheter behöver ansluta på nytt")).clicked() {
                    p.renew_mobile_token();
                    *changed = true;
                }
            });
        }
    }
    if check_again {
        crate::mobile::setup_tailscale(p.mobile_port);
    }
    ui.add_space(10.0);
}

/// A QR code for the phone, drawn straight with the painter.
fn qr(ui: &mut egui::Ui, data: &str) {
    let Ok(code) = qrcode::QrCode::new(data.as_bytes()) else { return };
    let n = code.width();
    let cell = 4.0;
    let size = (n as f32 + 8.0) * cell;
    let (r, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, egui::CornerRadius::same(R_SM), egui::Color32::WHITE);
    for y in 0..n {
        for x in 0..n {
            if code[(x, y)] == qrcode::Color::Dark {
                let min = r.min + egui::vec2((x as f32 + 4.0) * cell, (y as f32 + 4.0) * cell);
                p.rect_filled(egui::Rect::from_min_size(min, egui::vec2(cell, cell)), 0.0, egui::Color32::BLACK);
            }
        }
    }
}

/// Dollars with two decimals. An empty sum of floats is minus zero, which
/// must never show as "$-0.00". The same goes for a rounding error just below zero.
fn usd(v: f64) -> String {
    format!("${:.2}", if v.abs() < 0.005 { 0.0 } else { v })
}

pub fn budget(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let rows = app.snap.spend.clone();
    let is_paid_api = |provider: &str| Provider::parse(provider) == Some(Provider::OpenCode);
    let paid_spend: f64 = rows.iter().filter(|r| is_paid_api(&r.provider)).map(|r| r.cost_usd).sum();
    let sub_value: f64 = rows.iter().filter(|r| !is_paid_api(&r.provider)).map(|r| r.cost_usd).sum();
    let p = &mut app.prefs;
    let state = app.snap.budget;
    let intro = if paid_spend > 0.0001 {
        format!("Claude, ChatGPT och Gemini ingår i dina abonnemang. DeepSeek/OpenRouter betalas per användning: {} den här månaden.", usd(paid_spend))
    } else {
        "Du betalar inget extra – allt går via dina abonnemang. Siffrorna visar bara vad det hade kostat med API, som jämförelse.".into()
    };
    note(ui, &tr_text(intro));
    ui.add_space(S2);
    ui.horizontal_wrapped(|ui| {
        if paid_spend > 0.0001 {
            ui.label(RichText::new(tr_text(format!("Kostnad: {}", usd(paid_spend)))).font(semibold(16.0)).color(pal().ink));
            ui.add_space(S2);
        }
        ui.label(RichText::new(tr_text(format!("API-värde: {}", usd(sub_value)))).size(16.0).color(pal().ink2));
        ui.label(RichText::new(tr_text(if p.budget_month_usd > 0.0 { format!("av ${:.0} den här månaden", p.budget_month_usd) } else { "den här månaden".into() })).size(14.0).color(pal().ink2));
    });
    match state {
        jarvis_core::supervisor::Budget::Tight => {
            ui.colored_label(pal().ochre, crate::language::tr("Över 80 % av budgeten: andra team än Anton kör nu billigare modeller."));
        }
        jarvis_core::supervisor::Budget::Out => {
            ui.colored_label(pal().red, crate::language::tr("Budgeten är slut: andra team än Anton väntar tills du höjer den."));
        }
        _ => {}
    }
    ui.add_space(S4);
    let mut changed = section(ui, "Gräns", |ui| {
        let mut c = false;
        c |= row(ui, "Månadsbudget", "För alla team tillsammans, i dollar. 0 betyder ingen gräns. Abonnemang (Claude, ChatGPT) räknas i vad det hade kostat.", |ui| {
            ui.add(egui::DragValue::new(&mut p.budget_month_usd).range(0.0..=100_000.0).speed(5.0).prefix("$")).changed()
        });
        c |= row(ui, "Spara när det börjar ta slut", "Över 80 %: tyngre modeller växlar automatiskt ner till lättare i andra team än Anton.", |ui| toggle(ui, &mut p.budget_save_mode));
        c
    });
    section(ui, "Per team och modell", |ui| {
        if rows.is_empty() {
            ui.label(RichText::new(crate::language::tr("Inget använt den här månaden än.")).size(14.0).color(pal().ink2));
            return false;
        }
        for r in &rows {
            let engine = Provider::parse(&r.provider).map(|p| p.label()).unwrap_or(&r.provider);
            let about = format!("{engine} · {} · {} tokens", crate::dialogs::friendly_model(&r.model), crate::language::tokens(r.tokens));
            let kind = if is_paid_api(&r.provider) { "Kostnad (betalas per användning)" } else { "API-värde (ingår i abonnemang)" };
            row_named(ui, &app.snap.spender(&r.team), &about, |ui, _| {
                ui.label(RichText::new(tr_text(format!("{} · {kind}", usd(r.cost_usd)))).size(14.0).color(pal().ink2));
                false
            });
        }
        false
    });
    if !app.snap.accounts.is_empty() {
        section(ui, "Konton", |ui| {
            for a in &app.snap.accounts {
                let used: f64 = rows.iter().filter(|r| r.account == a.id).map(|r| r.cost_usd).sum();
                let kind = if a.provider == Provider::OpenCode { "Kostnad (betalas per användning)" } else { "API-värde (ingår i abonnemang)" };
                let about = tr_text(format!("{} · {kind} {} den här månaden", a.provider.label(), usd(used)));
                row_named(ui, &a.name, &about, |_, _| false);
            }
            note(ui, tr("När ett konto når sin gräns byter Anton själv till nästa konto för samma motor."));
            false
        });
    }
    if std::mem::take(&mut changed) {
        app.keep_prefs(ui.ctx());
    }
}

use jarvis_core::model::Provider;

#[cfg(test)]
mod tests {
    #[test]
    fn an_empty_month_costs_zero_not_minus_zero() {
        let empty: f64 = std::iter::empty::<f64>().sum();
        assert_eq!(super::usd(empty), "$0.00");
        assert_eq!(super::usd(2.256), "$2.26");
    }

    #[test]
    fn closing_a_program_asks_first_and_the_list_waits_for_the_pointer() {
        use crate::app::{ConfirmAction, Dialog};
        use egui_kittest::{kittest::Queryable, Harness};
        use jarvis_core::syswatch::{Proc, Snapshot};
        let tmp = tempfile::tempdir().unwrap();
        let sup = jarvis_core::supervisor::Supervisor::new(
            tmp.path().join("jarvis.db"), tmp.path().into(), "fixture".into(), std::sync::Arc::new(|_| None),
        );
        let app = crate::app::JarvisApp::headless(&egui::Context::default(), tmp.path().into(), sup).unwrap();
        let programs = |names: &[(&str, u32)]| Some(Snapshot {
            top: names.iter().map(|(name, pid)| Proc { pid: *pid, name: name.to_string(), mb: 100.0, responding: true }).collect(),
            ..Default::default()
        });
        *app.services.sys.lock().unwrap() = programs(&[("Editor", 4_000_001), ("Browser", 4_000_002)]);
        let mut h = Harness::builder().with_size(egui::vec2(920., 1600.)).with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app| super::computer(app, ui), app);
        h.run_steps(3);
        h.get_by_label("Editor").hover();
        h.run_steps(3);
        *h.state().services.sys.lock().unwrap() = programs(&[("Browser", 4_000_002), ("Music", 4_000_003)]);
        h.run_steps(3);
        assert!(h.query_by_label("Editor").is_some(), "the rows moved under the pointer");
        h.get_all_by_label("Stäng").next().unwrap().click();
        h.run_steps(3);
        assert!(matches!(&h.state().dialog, Some(Dialog::Confirm { title, action: ConfirmAction::CloseProgram(4_000_001, name), .. })
            if title == "Stänga Editor?" && name == "Editor"), "the wrong program was chosen, or nobody was asked");
        h.hover_at(egui::pos2(1., 1.));
        h.run_steps(3);
        assert!(h.query_by_label("Editor").is_none() && h.query_by_label("Music").is_some());
        // Emptying the recycle bin cannot be undone.
        h.state_mut().dialog = None;
        h.get_all_by_label("Städa").nth(2).unwrap().click();
        h.run_steps(3);
        assert!(matches!(h.state().dialog, Some(Dialog::Confirm { action: ConfirmAction::CleanUp(super::BIN), .. })));
    }

    #[test]
    fn the_owner_can_turn_off_the_wait_while_playing() {
        use egui_kittest::{kittest::Queryable, Harness};
        use jarvis_core::prefs::Prefs;
        let tmp = tempfile::tempdir().unwrap();
        let sup = jarvis_core::supervisor::Supervisor::new(
            tmp.path().join("jarvis.db"), tmp.path().into(), "fixture".into(), std::sync::Arc::new(|_| None),
        );
        let app = crate::app::JarvisApp::headless(&egui::Context::default(), tmp.path().into(), sup).unwrap();
        // The other switch on the page is off, so the only one that is on belongs to the game.
        assert!(app.prefs.wait_while_playing && !app.prefs.pc_watch);
        *app.services.sys.lock().unwrap() = Some(jarvis_core::syswatch::Snapshot {
            notices: vec![jarvis_core::syswatch::Notice::Crashed { name: "Editor".into(), at_ms: 1_790_000_000_000 }],
            ..Default::default()
        });
        let mut h = Harness::builder().with_size(egui::vec2(920., 1400.)).with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app| {
                crate::language::set_current(crate::language::Words::new("en"));
                super::computer(app, ui);
            }, app);
        h.run_steps(3);
        assert!(h.query_by_label_contains("Editor crashed at").is_some());
        assert!(h.query_by_label("Wait while you play").is_some());
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "On").click();
        h.run_steps(3);
        assert!(!Prefs::load(&h.state().store).wait_while_playing);
    }

    #[test]
    fn profile_controls_keep_their_names_and_a_choice_waits_for_another_writer() {
        use crate::app::JarvisApp;
        use egui::accesskit::Role;
        use egui_kittest::{kittest::Queryable, Harness};
        use jarvis_core::{prefs::Prefs, supervisor::Supervisor};
        use std::{
            sync::Arc,
            time::{Duration, Instant},
        };

        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let sup = Supervisor::new(
            db.clone(),
            tmp.path().into(),
            "fixture".into(),
            Arc::new(|_| None),
        );
        let mut app =
            JarvisApp::headless(&egui::Context::default(), tmp.path().into(), sup).unwrap();
        app.prefs.ui_language = "en".into();
        app.prefs.stuck_task_hours = 2;
        assert!(app.save_prefs());
        let mut h = Harness::builder()
            .with_size(egui::vec2(920., 1900.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app| super::general(app, ui), app);
        h.run_steps(3);
        assert!(h.query_by_role_and_label(Role::Slider, "Kontextgräns").is_none(), "technical settings are folded at first");
        h.get_by_label("Avancerat").click();
        h.run_steps(3);
        for name in ["Kontextgräns", "Anton förbättrar sig själv", "Storlek"] {
            assert!(h.query_by_role_and_label(Role::Slider, name).is_some());
            assert!(h.query_by_role_and_label(Role::SpinButton, name).is_some());
        }
        assert!(h
            .query_by_role_and_label(Role::ComboBox, "Reassign inactive tasks after")
            .is_some());
        h.get_by_role_and_label(Role::ComboBox, "Language").click();
        h.run_steps(3);
        h.get_by_label("Svenska").click();
        h.run_steps(3);
        assert!(h.query_by_role_and_label(Role::ComboBox, "Språk").is_some());
        assert_eq!(Prefs::load(&h.state().store).ui_language, "sv");

        let threshold = "Fördela om inaktiva uppgifter efter";
        let reveal_choice = |h: &mut Harness<'static, JarvisApp>| {
            h.get_by_role_and_label(Role::ComboBox, threshold).click();
            h.run_steps(3);
            // AccessKit can find options below the popup's visible region.
            // Scroll the sixth entry into view before the timed pointer click.
            let choice = h.get_by_label("8 h");
            let before = choice.rect().center().y;
            choice.scroll_to_me();
            h.run_steps(28);
            let after = h.get_by_label("8 h").rect().center().y;
            eprintln!("Inactive task selector 8 h center before/after scrolling: {before}/{after}");
        };
        reveal_choice(&mut h);
        let writer = rusqlite::Connection::open(db).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let start = Instant::now();
        h.get_by_label("8 h").click();
        h.run_steps(3);
        let elapsed = start.elapsed();
        assert_eq!(Prefs::load(&h.state().store).stuck_task_hours, 2);
        writer.execute_batch("ROLLBACK").unwrap();
        eprintln!("Inactive task selector and three UI steps with a writer: {elapsed:?}");
        assert!(elapsed < Duration::from_millis(450));
        assert_eq!(h.state().prefs.stuck_task_hours, 8, "the choice went back while it waited");
        assert!(h.state().toasts.is_empty(), "a short wait was told as an error");
        let until = Instant::now() + Duration::from_secs(10);
        while Prefs::load(&h.state().store).stuck_task_hours != 8 {
            assert!(Instant::now() < until, "the choice was never saved");
            h.state_mut().settle_prefs();
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
