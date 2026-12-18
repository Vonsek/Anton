//! The settings pages for everything Anton does on its own: Allmänt, Minne, Röst, Dator,
//! Kopplingar and Budget. Every change is saved at once.

use crate::app::JarvisApp;
use crate::theme::{self, *};
use egui::RichText;

/// One setting: a label with a short explanation on the left, the control on the right.
fn row(ui: &mut egui::Ui, label: &str, help: &str, add: impl FnOnce(&mut egui::Ui) -> bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() * 0.55).clamp(260.0, 520.0));
            ui.label(RichText::new(label).size(16.0).color(pal().ink));
            if !help.is_empty() {
                ui.add(egui::Label::new(RichText::new(help).size(14.0).color(pal().ink2)).wrap());
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| changed = add(ui));
    });
    ui.add_space(14.0);
    changed
}

/// A group of settings under a heading, separated from the next by a hairline. No box.
fn section(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> bool) -> bool {
    ui.label(theme::title(title));
    ui.add_space(S3);
    let changed = add(ui);
    ui.add_space(S2);
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0, pal().rule));
    ui.add_space(S4);
    changed
}

/// A small segmented choice: one of a few words, the chosen one filled.
/// Wraps tightly around its buttons (never stretching across a right-to-left row).
pub fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    let rtl = ui.layout().main_dir() == egui::Direction::RightToLeft;
    egui::Frame::new()
        .fill(pal().sunken)
        .corner_radius(egui::CornerRadius::same(R_MD))
        .inner_margin(egui::Margin::same(3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let mut draw = |(v, label): &(T, &str)| {
                    let on = *value == *v;
                    let text = if on {
                        RichText::new(*label).font(medium(14.0)).color(pal().ink)
                    } else {
                        RichText::new(*label).size(14.0).color(pal().ink2)
                    };
                    let b = egui::Button::new(text)
                        .fill(if on { pal().raised } else { pal().sunken })
                        .stroke(egui::Stroke::new(1.0, if on { pal().border } else { pal().sunken }))
                        .corner_radius(egui::CornerRadius::same(R_SM))
                        .min_size(egui::vec2(0.0, 32.0));
                    let r = ui.add(b);
                    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, *label));
                    if r.clicked() && !on {
                        *value = *v;
                        changed = true;
                    }
                };
                if rtl {
                    for opt in options.iter().rev() {
                        draw(opt);
                    }
                } else {
                    for opt in options {
                        draw(opt);
                    }
                }
            });
        });
    changed
}

/// A collapsible settings section with a full-width accessible button, Phosphor chevron,
/// and a quiet 1-line status summary on the right.
fn collapsible_section(ui: &mut egui::Ui, id: &str, title: &str, summary: &str, default_open: bool, add: impl FnOnce(&mut egui::Ui) -> bool) -> bool {
    let mut changed = false;
    let state_id = egui::Id::unique(("conn-sec", id));
    let mut open = ui.data(|d| d.get_temp::<bool>(state_id).unwrap_or(default_open));
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 36.0), egui::Sense::click());
    let a11y = if summary.is_empty() { title.to_string() } else { format!("{title}, {summary}") };
    theme::accessible(ui, &resp, egui::Role::Button, &a11y, rect, R_SM);
    let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
    let p = ui.painter();
    if h > 0.01 {
        p.rect_filled(rect, egui::CornerRadius::same(R_SM), theme::alpha(pal().sunken, 0.7 * h));
    }
    let chevron = if open { "\u{E136}" } else { "\u{E13A}" };
    p.text(egui::pos2(rect.left() + 8.0, rect.center().y), egui::Align2::LEFT_CENTER, chevron, egui::FontId::proportional(14.0), pal().ink2);
    p.text(egui::pos2(rect.left() + 30.0, rect.center().y), egui::Align2::LEFT_CENTER, title, medium(16.0), pal().ink);
    if !summary.is_empty() {
        p.text(egui::pos2(rect.right() - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, summary, egui::FontId::proportional(14.0), pal().ink2);
    }
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(state_id, open));
    }
    if open {
        ui.add_space(S2);
        changed = add(ui);
        ui.add_space(S1);
    }
    ui.add_space(S1);
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0, pal().rule));
    ui.add_space(S2);
    changed
}

fn toggle(ui: &mut egui::Ui, on: &mut bool) -> bool {
    ui.checkbox(on, if *on { "På" } else { "Av" }).changed()
}

fn text(ui: &mut egui::Ui, v: &mut String, hint: &str, width: f32) -> bool {
    let resp = ui.add(egui::TextEdit::singleline(v).hint_text(hint).desired_width(width));
    crate::text_menu::attach(resp, v).changed()
}

fn secret_text(ui: &mut egui::Ui, v: &mut String, hint: &str) -> bool {
    let resp = ui.add(egui::TextEdit::singleline(v).hint_text(hint).password(true).desired_width(360.0));
    crate::text_menu::attach_secret(resp, v).changed()
}

pub fn general(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let p = &mut app.prefs;
    let look = &mut app.theme;
    let mut changed = false;
    if cfg!(windows) {
        changed |= ui.checkbox(&mut p.global_anton, "Öppna Anton med Ctrl+Alt+Mellanslag").changed();
    }
    changed |= section(ui, "Agenterna", |ui| {
        let mut c = false;
        let usage_help = format!(
            "Sparsam: {}\nSmart: {}\nMax: {}",
            jarvis_core::prefs::UsageMode::Eco.help(),
            jarvis_core::prefs::UsageMode::Balanced.help(),
            jarvis_core::prefs::UsageMode::Max.help(),
        );
        c |= row(ui, "Modellval", &usage_help, |ui| {
            segmented(
                ui,
                &mut p.usage_mode,
                &[
                    (jarvis_core::prefs::UsageMode::Eco, jarvis_core::prefs::UsageMode::Eco.label()),
                    (jarvis_core::prefs::UsageMode::Balanced, jarvis_core::prefs::UsageMode::Balanced.label()),
                    (jarvis_core::prefs::UsageMode::Max, jarvis_core::prefs::UsageMode::Max.label()),
                ],
            )
        });
        c |= row(ui, "Komprimera långa kommandosvar", "Kortar ner långa svar från cargo och git för att spara på användningsgränserna, men behåller alltid fel och misslyckade tester i sin helhet.", |ui| toggle(ui, &mut p.filter_command_output));
        c |= row(ui, "Kontextgräns", "Agenterna sammanfattar sin konversation innan den blir större än så här. Stora fönster gör dem långsamma och slarviga. 250 000 är en bra nivå.", |ui| {
            ui.add(egui::Slider::new(&mut p.context_limit_k, 100..=1000).step_by(50.0).suffix(" 000 tokens")).changed()
        });
        c |= row(ui, "Anton förbättrar sig själv", "Hur ofta Anton-teamet letar efter något att bygga eller laga, utan att du ber om det. 0 stänger av.", |ui| {
            ui.add(egui::Slider::new(&mut p.selfbuild_every_h, 0..=24).suffix(" h")).changed()
        });
        ui.label("Automatiska planeringsrundor väntar vid högst 10 % kvar av ledarens kända kvot. Du kan fortfarande begära en plan själv.");
        c |= row(ui, "Uppdatera automatiskt", "När Anton har byggt en ny version och ingen agent jobbar på två minuter startar den om i den nya.", |ui| toggle(ui, &mut p.auto_update));
        ui.label(RichText::new("Husregler").size(16.0).color(pal().ink));
        ui.label(RichText::new("Text som alla agenter i alla team får, till exempel hur du vill att de jobbar.").size(14.0).color(pal().ink2));
        let resp = ui.add(egui::TextEdit::multiline(&mut p.house_rules).hint_text("Skriv på svenska till mig. Sammanfatta testresultaten.").desired_rows(4).desired_width(f32::INFINITY));
        c |= crate::text_menu::attach(resp, &mut p.house_rules).changed();
        c
    });
    let mut test_notification = false;
    changed |= section(ui, "Start och notiser", |ui| {
        let mut c = false;
        c |= row(ui, "Morgonbrief", "När du startar Anton: vad som hänt sedan sist, vad som behöver dig och vad Anton föreslår idag.", |ui| toggle(ui, &mut p.morning_brief));
        c |= row(ui, "Läs upp morgonbriefen", "", |ui| toggle(ui, &mut p.speak_brief));
        c |= row(ui, "Notiser i Windows", "När Anton ligger i bakgrunden och något behöver dig.", |ui| toggle(ui, &mut p.desktop_notifications));
        if cfg!(windows) && p.desktop_notifications {
            test_notification = ui.button("Testa Windows-notis").clicked();
        }
        c
    });
    changed |= section(ui, "Utseende", |ui| {
        let mut c = false;
        let opts: Vec<(crate::theme::ThemeChoice, &str)> = crate::theme::ThemeChoice::ALL.iter().map(|t| (*t, t.label())).collect();
        row(ui, "Ljust eller mörkt", "Som Windows följer ljust och mörkt läge i Windows.", |ui| segmented(ui, look, &opts));
        c |= row(ui, "Storlek", "Gör allt i Anton större eller mindre.", |ui| ui.add(egui::Slider::new(&mut p.ui_scale, 0.75..=2.0).step_by(0.05).custom_formatter(|v, _| format!("{:.0} %", v * 100.0))).changed());
        c |= row(ui, "Mindre rörelse", "Stänger av animationer, även om Windows har dem på.", |ui| toggle(ui, &mut p.reduce_motion));
        c |= row(ui, "Fråga innan något tas bort", "Av: uppgifter, medlemmar och loggar tas bort direkt.", |ui| toggle(ui, &mut p.confirm_deletes));
        c
    });
    if changed {
        app.save_prefs();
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
        "owner" => "ägare",
        "imported" => "importerad",
        other => other,
    }
}

fn memory_who(who: &str) -> &str {
    if who == "user" {
        "dig"
    } else {
        who
    }
}

fn memory_message_excerpt(msg: &jarvis_core::model::Message) -> String {
    format!("{}: {}", memory_who(&msg.from), jarvis_core::supervisor::one_line(&msg.text, 120))
}

enum MemAction {
    Pin(String, bool),
    Forget(String),
    Correct(String, String),
    CancelEdit,
}

pub fn memory(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let changed = collapsible_section(ui, "project-advice", "Vad Anton har lärt sig", "", false, |ui| {
        use jarvis_core::shadow::Version;
        let mut enabled = app.prefs.shadow_version == Version::LinUcb1;
        let shadow_changed = row(ui, "Skuggläge · LinUCB 1", "Jämför tidigare modellval inom samma projekt, roll, tjänst och nivå. Minst fem försök per alternativ. Påverkar inga körningar.", |ui| toggle(ui, &mut enabled));
        if shadow_changed {
            app.prefs.shadow_version = if enabled { Version::LinUcb1 } else { Version::Off };
        }
        let changed = row(ui, "Använd projektråd", "Ge agenter råd utifrån upprepade problem i det egna projektet.", |ui| toggle(ui, &mut app.prefs.project_advice));
        ui.label("Senaste sju dagarna. Högst 20 försök och 10 granskningar per projekt bland de 2 000 senaste händelserna. Ett lyckat försök säger inget om en leverans är verifierad.");
        if let Some(error) = app.services.observations_error.lock().unwrap().as_ref() {
            ui.label(format!("Kunde inte uppdatera historiken. {error}"));
        }
        let report = app.sup.observations();
        let mut found = false;
        for team in app.snap.chats() {
            let Some(e) = report.teams.get(team.id()) else {continue};
            found = true;
            ui.strong(&team.chat_name);
            ui.label(format!("{} av {} försök lyckades · {} långa körningar eller tidsgränser · {} returer · {} kvotstopp · {} fulla historiker",
                e.succeeded, e.attempts, e.slow, e.returned, e.limited, e.context));
            if let Some(comparison) = e.comparison() { ui.label(comparison); }
            for tip in e.advice() { ui.label(tip); }
            for choice in e.shadow.suggestions(app.prefs.shadow_version) {
                ui.label(format!("Skuggval · {} · {} · nivå {} → {} ({}) · {} av {} lyckade försök",
                    choice.role, choice.provider, choice.tier, choice.model, choice.effort, choice.successes, choice.samples));
            }
        }
        if !found { ui.label("Inga observationer att visa ännu."); }
        changed || shadow_changed
    });
    if changed { app.save_prefs(); }
    ui.add(egui::Label::new(RichText::new("Det här kommer alla agenter i alla team ihåg om dig, dina projekt och hur du vill ha det. Varje minne visar varifrån det kom. Du kan fråga varför, rätta, fästa eller glömma det.").size(14.0).color(pal().ink2)).wrap());
    ui.add_space(10.0);

    let search_id = egui::Id::unique("memory-search");
    let mut query: String = ui.data_mut(|d| d.get_temp::<String>(search_id)).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label(RichText::new("Sök i minnet").size(14.0).color(pal().ink2));
        let resp = ui.add(egui::TextEdit::singleline(&mut query).hint_text("t.ex. svenska eller testning").desired_width(360.0));
        crate::text_menu::attach(resp, &mut query);
    });
    ui.data_mut(|d| d.insert_temp(search_id, query.clone()));
    ui.add_space(8.0);

    let items = if query.trim().is_empty() {
        jarvis_core::memory::all(&app.store).unwrap_or_default()
    } else {
        jarvis_core::memory::search(&app.store, &query).unwrap_or_default()
    };
    if items.is_empty() {
        let msg = if query.trim().is_empty() {
            "Inget sparat minne än. Agenterna lägger till saker när de lär sig något om dig eller ditt arbete."
        } else {
            "Inga minnen matchar sökningen."
        };
        ui.label(small(msg));
        return;
    }

    let team_names: std::collections::HashMap<String, String> = app
        .store
        .teams()
        .unwrap_or_default()
        .into_iter()
        .map(|t| (t.id, t.name))
        .collect();
    let message_excerpts: std::collections::HashMap<String, String> = items
        .iter()
        .filter_map(|m| m.source_message_id.as_deref())
        .filter_map(|id| app.store.message(id).ok().flatten())
        .map(|msg| (msg.id.clone(), memory_message_excerpt(&msg)))
        .collect();

    let edit_key = egui::Id::unique("memory-editing");
    let (editing, mut draft): (String, String) = ui.data_mut(|d| d.get_temp::<(String, String)>(edit_key)).unwrap_or_default();
    let why_key = egui::Id::unique("memory-why");
    let expanded: String = ui.data_mut(|d| d.get_temp::<String>(why_key)).unwrap_or_default();
    let mut pending: Vec<MemAction> = Vec::new();

    ui.label(small(format!(
        "{} minnen · fästa och de senaste inom {} tecken följer med till agenterna",
        items.len(),
        jarvis_core::memory::PROMPT_BUDGET
    )));
    ui.add_space(6.0);

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.set_width(ui.available_width());
        for m in &items {
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    if m.pinned {
                        pill(ui, pal().accent, "Fäst");
                    }
                    ui.add(egui::Label::new(RichText::new(&m.text).size(16.0).color(pal().ink)).wrap());
                });
                let mut source_line = format!(
                    "Från {} ({}) · {}",
                    memory_who(&m.source_who),
                    memory_kind(&m.source_kind),
                    memory_day(m.created_at)
                );
                let team_name = m.source_team_id.as_deref().and_then(|id| team_names.get(id));
                if let Some(name) = team_name {
                    source_line.push_str(&format!(" · team {name}"));
                }
                ui.label(small(source_line));
                if let Some(by) = &m.corrected_by {
                    let when = m.corrected_at.map(memory_day).unwrap_or_default();
                    ui.label(small(format!("Rättad av {} · {when}", memory_who(by))));
                }

                if expanded == m.id {
                    egui::Frame::new().fill(pal().sunken).corner_radius(egui::CornerRadius::same(R_SM)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                        ui.label(small(format!("Varför: {} angav detta {}", memory_who(&m.source_who), memory_day(m.created_at))));
                        if let Some(name) = team_name {
                            ui.label(small(format!("Team: {name}")));
                        }
                        if let Some(text) = m.source_message_id.as_deref().and_then(|id| message_excerpts.get(id)) {
                            ui.label(small(format!("Meddelande: {text}")));
                        }
                        if let Some(by) = &m.corrected_by {
                            ui.label(small(format!("Rättad av {} · {}", memory_who(by), m.corrected_at.map(memory_day).unwrap_or_default())));
                        }
                        if !m.active {
                            ui.label(small("Glömt (sparas bara i historiken)."));
                        }
                    });
                }

                ui.horizontal_wrapped(|ui| {
                    if ui.add(secondary("Varför?")).clicked() {
                        ui.data_mut(|d| {
                            if expanded == m.id {
                                d.remove_temp::<String>(why_key);
                            } else {
                                d.insert_temp(why_key, m.id.clone());
                            }
                        });
                    }
                    if ui.add(secondary("Rätta")).clicked() {
                        ui.data_mut(|d| d.insert_temp(edit_key, (m.id.clone(), m.text.clone())));
                    }
                    if m.pinned {
                        if ui.add(secondary("Lös upp")).clicked() {
                            pending.push(MemAction::Pin(m.id.clone(), false));
                        }
                    } else if ui.add(secondary("Fäst")).clicked() {
                        pending.push(MemAction::Pin(m.id.clone(), true));
                    }
                    if ui.add(secondary("Glöm")).clicked() {
                        pending.push(MemAction::Forget(m.id.clone()));
                    }
                });
                if editing == m.id {
                    let resp = ui.add(egui::TextEdit::singleline(&mut draft).desired_width(ui.available_width()).hint_text("Skriv den rättade texten"));
                    crate::text_menu::attach(resp, &mut draft);
                    ui.data_mut(|d| d.insert_temp(edit_key, (editing.clone(), draft.clone())));
                    ui.horizontal(|ui| {
                        if ui.add(primary("Spara")).clicked() {
                            pending.push(MemAction::Correct(m.id.clone(), draft.clone()));
                        }
                        if ui.add(secondary("Avbryt")).clicked() {
                            pending.push(MemAction::CancelEdit);
                        }
                    });
                }
            });
            ui.add_space(6.0);
        }
    });

    for action in pending {
        match action {
            MemAction::Pin(id, on) => {
                if app.act(jarvis_core::memory::pin(&app.store, &id, on)).is_some() {
                    app.toast(if on { "Minnet är fäst" } else { "Minnet är lösgjort" });
                }
            }
            MemAction::Forget(id) => {
                if app.act(jarvis_core::memory::forget_id(&app.store, &id)).is_some() {
                    app.toast("Minnet är glömt");
                    ui.data_mut(|d| d.remove_temp::<(String, String)>(edit_key));
                }
            }
            MemAction::Correct(id, text) => {
                match app.act(jarvis_core::memory::correct(&app.store, &id, &text, "user")) {
                    Some(true) => {
                        app.toast("Minnet är rättat");
                        ui.data_mut(|d| d.remove_temp::<(String, String)>(edit_key));
                    }
                    Some(false) => app.toast_err("Minnet finns inte kvar"),
                    None => {}
                }
            }
            MemAction::CancelEdit => {
                ui.data_mut(|d| d.remove_temp::<(String, String)>(edit_key));
            }
        }
    }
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
            egui::ComboBox::from_id_salt("stt").selected_text(stt_label).show_ui(ui, |ui| {
                c |= ui.selectable_value(&mut p.stt_service, "local".to_string(), "Lokal (Whisper, gratis)").changed();
                c |= ui.selectable_value(&mut p.stt_service, "openai".to_string(), "OpenAI").changed();
                c |= ui.selectable_value(&mut p.stt_service, "groq".to_string(), "Groq (snabb, gratisnivå)").changed();
            });
            c
        });
        if let Some(key_env) = needed_key.filter(|_| !has_key) {
            ui.colored_label(pal().ochre, format!("Nyckeln {key_env} saknas. Anton använder lokal Whisper tills du lägger till nyckeln under API-nycklar."));
            ui.add_space(8.0);
        }
        if needed_key.is_none() || !has_key {
            let model = crate::voice::LocalModel::parse(&p.voice_model);
            c |= row(ui, "Lokal modell", "Snabb svarar fortare. Bättre hör svenska tydligare.", |ui| {
                let mut c = false;
                egui::ComboBox::from_id_salt("voice-model").selected_text(model.label()).show_ui(ui, |ui| {
                    c |= ui.selectable_value(&mut p.voice_model, "small".to_string(), crate::voice::LocalModel::Small.label()).changed();
                    c |= ui.selectable_value(&mut p.voice_model, "base".to_string(), crate::voice::LocalModel::Base.label()).changed();
                });
                c
            });
            let ready = crate::voice::local_ready(&data_dir, model);
            let status_help = if ready {
                "Whisper och den valda modellen finns på datorn och fungerar utan internet."
            } else {
                "Laddas ner automatiskt första gången du pratar, eller klicka på Ladda ner nu."
            };
            row(ui, "Lokal Whisper", status_help, |ui| {
                match &dl {
                    crate::voice::DownloadState::Running { step, done_bytes, total_bytes, .. } => {
                        ui.ctx().request_repaint();
                        ui.horizontal(|ui| {
                            let label = match total_bytes {
                                Some(t) if *t > 0 => {
                                    let pct = ((*done_bytes as f64 / *t as f64) * 100.0).clamp(0.0, 100.0);
                                    format!("{step} {:.0} % ({:.0} / {:.0} MB)", pct, *done_bytes as f64 / 1_048_576.0, *t as f64 / 1_048_576.0)
                                }
                                _ => step.clone(),
                            };
                            ui.label(RichText::new(label).size(14.0).color(pal().ink));
                            ui.add(egui::Spinner::new().size(16.0).color(pal().accent_ink));
                        });
                    }
                    _ if ready => {
                        ui.label(RichText::new("Redo på datorn").size(14.0).color(pal().green));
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
                    ui.painter().rect_filled(fill, egui::CornerRadius::same(4), pal().accent_ink);
                    ui.add_space(10.0);
                }
            } else if let crate::voice::DownloadState::Failed(err) = &dl {
                ui.colored_label(pal().red, err);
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
            egui::ComboBox::from_id_salt("voice-lang").selected_text(lang_label).show_ui(ui, |ui| {
                ch |= ui.selectable_value(&mut p.voice_language, "sv".to_string(), "Svenska (sv)").changed();
                ch |= ui.selectable_value(&mut p.voice_language, "en".to_string(), "Engelska (en)").changed();
                ch |= ui.selectable_value(&mut p.voice_language, "auto".to_string(), "Automatiskt (sv/en)").changed();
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
            let shown = if p.voice_name.is_empty() { "Första svenska".to_string() } else { p.voice_name.clone() };
            egui::ComboBox::from_id_salt("voice-name").selected_text(shown).width(260.0).show_ui(ui, |ui| {
                c |= ui.selectable_value(&mut p.voice_name, String::new(), "Första svenska").changed();
                match probe.get() {
                    None => { ui.label("Hämtar Windows-röster…"); }
                    Some(Err(message)) => {
                        ui.label(message);
                        if ui.button("Försök igen").clicked() {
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
        c |= row(ui, "Tempo", "", |ui| ui.add(egui::Slider::new(&mut p.voice_rate, -5..=5)).changed());
        c
    });
    if ui.add(secondary("\u{E3D0} Testa rösten")).clicked() {
        let (v, r) = (p.voice_name.clone(), p.voice_rate);
        app.services.voice.speak("Hej, det är Anton. Allt är redo.", v.split(" (").next().unwrap_or(""), r);
    }
    ui.add_space(10.0);
    changed |= section(ui, "Ordlista för rösten", |ui| {
        ui.label(small("Namn och ord som Whisper ska stava rätt, till exempel Anton, DaVinci Resolve och RunPod. Egna ord sparas bara lokalt på datorn."));
        ui.add_space(8.0);
        let mut c = false;
        // Collect removals first so the list can be edited inside the loop below.
        let mut remove: Option<usize> = None;
        for (i, word) in p.voice_glossary.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(word).size(16.0).color(pal().ink));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(ghost("\u{E4A6}")).on_hover_text("Ta bort ordet").clicked() {
                        remove = Some(i);
                    }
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
        ui.horizontal(|ui| {
            let resp = ui.add(egui::TextEdit::singleline(&mut new_word).hint_text("Lägg till ett eget ord eller namn").desired_width(320.0));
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
        app.save_prefs();
    }
}

pub fn computer(app: &mut JarvisApp, ui: &mut egui::Ui) {
    ui.strong("Bildflyt och minne");
    ui.label(&app.services.diagnostics.display)
        .on_hover_text("Tid mellan de senaste 480 UI-uppdateringarna. Skärmens faktiska visning mäts separat. CPU och minne gäller bara Anton.");
    ui.add_space(8.0);
    app.services.sys_fast = true;

    // Machine-wide resource queue & controls (always available, zero model calls).
    let mut mode = app.prefs.resource_mode;
    let mode_before = mode;
    let res = app.sup.resource_status();
    let mut stop_member: Option<(String, String)> = None;
    section(ui, "Resurskö & datorlast", |ui| {
        let mode_help = format!(
            "Tyst: {}\nBalanserat: {}\nPrestanda: {}",
            jarvis_core::resources::ResourceMode::Quiet.help(),
            jarvis_core::resources::ResourceMode::Balanced.help(),
            jarvis_core::resources::ResourceMode::Performance.help(),
        );
        row(ui, "Resursläge", &mode_help, |ui| {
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
        ui.horizontal_wrapped(|ui| {
            if res.paused_heavy {
                if ui.add(primary("Återuppta")).clicked() {
                    app.sup.resume_heavy();
                    app.toast("Tungt arbete återupptaget");
                }
            } else if ui.add(secondary("Pausa allt tungt")).clicked() {
                app.sup.pause_heavy();
                app.toast_info("Allt tungt arbete är pausat");
            }
            ui.label(RichText::new(format!("Status: {} · {}", res.pressure.label(), res.reason)).size(14.0).color(pal().ink2));
            ui.label(small(format!(
                "Trådar: {} bygg / {} test · Aktivt: {} · Kö: {}",
                res.effective_build_threads,
                res.effective_test_threads,
                res.active.len(),
                res.queued.len()
            )));
            if res.job_object_active {
                pill(ui, pal().green, "Agentgräns på");
            }
            if res.telemetry.game_lock_active {
                pill(ui, pal().ochre, "Spellås aktivt");
            }
        });
        ui.add_space(6.0);
        let t = &res.telemetry;
        let cpu_s = t.total_cpu_pct.map(|c| format!("{c:.0} %")).unwrap_or_else(|| "saknar mätvärde".into());
        let jcpu_s = t.jarvis_cpu_pct.map(|c| format!("{c:.0} %")).unwrap_or_else(|| "saknar mätvärde".into());
        let ram_s = t.free_ram_mb.map(|m| format!("{:.1} GB ledigt", m as f64 / 1024.0)).unwrap_or_else(|| "saknar mätvärde".into());
        let gpu_s = match (t.gpu_util_pct, t.vram_free_mb, t.vram_total_mb) {
            (Some(u), Some(f), Some(tot)) => format!("{u:.0} % · {:.1}/{:.1} GB VRAM ledigt", f as f64 / 1024.0, tot as f64 / 1024.0),
            _ => "saknar mätvärde".into(),
        };
        let disk_s = t.disk_busy_pct.map(|d| format!("{d:.0} %")).unwrap_or_else(|| "saknar mätvärde".into());
        let k_s = t.k_free_gb.map(|g| format!("{g:.1} GB ledigt")).unwrap_or_else(|| "saknar mätvärde".into());
        let ui_s = t.ui_latency_ms.map(|ms| format!("{ms} ms")).unwrap_or_else(|| "saknar mätvärde".into());
        ui.label(small(format!(
            "CPU: {cpu_s} (Anton: {jcpu_s}) · RAM: {ram_s} · GPU: {gpu_s} · Disk-I/O: {disk_s} · Datadisk: {k_s}"
        )));
        ui.label(small(format!(
            "Temperatur: CPU {} · GPU {} · Kötid: {} ms · UI: {}",
            res.cpu_temp_label, res.gpu_temp_label, t.queue_wait_ms, ui_s
        )));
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
        if !busy_agents.is_empty() {
            ui.add_space(6.0);
            for (mid, mname, tname) in busy_agents {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{tname} / {mname}")).size(14.0).color(pal().ink));
                    if ui.add(secondary("Stoppa agent")).on_hover_text("Avbryter bara denna agents pågående tur").clicked() {
                        stop_member = Some((mid, mname));
                    }
                });
            }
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
        let r = app.sup.owner_stop(&mid);
        if app.act(r).is_some() {
            app.toast_info(format!("Stoppade agenten {mname}"));
        }
    }

    let snap = app.services.sys.lock().unwrap().clone();
    let Some(s) = snap else {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(16.0).color(pal().accent_ink));
            ui.label(RichText::new("Läser av datorn…").size(14.0).color(pal().ink2));
        });
        return;
    };
    let warn = s.warnings(app.prefs.disk_warn_gb, app.prefs.ram_warn_pct);
    if !warn.is_empty() {
        for w in &warn {
            ui.colored_label(pal().ochre, format!("\u{E4E0}  {w}"));
        }
        ui.add_space(8.0);
    }
    section(ui, "Diskar och minne", |ui| {
        let bar = |ui: &mut egui::Ui, label: &str, used: f64, total: f64, warn: bool| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(label).size(16.0).color(pal().ink));
                let w = (ui.available_width() - 200.0).max(120.0);
                let (r, _) = ui.allocate_exact_size(egui::vec2(w, 10.0), egui::Sense::hover());
                let frac = if total > 0.0 { (used / total).clamp(0.0, 1.0) as f32 } else { 0.0 };
                ui.painter().rect_filled(r, egui::CornerRadius::same(4), pal().sunken);
                let fill = egui::Rect::from_min_size(r.min, egui::vec2(r.width() * frac, r.height()));
                ui.painter().rect_filled(fill, egui::CornerRadius::same(4), if warn { pal().ochre } else { pal().accent_ink });
                ui.label(RichText::new(format!("{:.0} av {:.0} GB", used, total)).size(14.0).color(pal().ink2));
            });
            ui.add_space(6.0);
        };
        for d in &s.drives {
            bar(ui, &format!("{} ", d.letter), d.total_gb - d.free_gb, d.total_gb, d.free_gb < app.prefs.disk_warn_gb as f64);
        }
        bar(ui, "RAM", s.ram_used_gb, s.ram_total_gb, s.ram_pct() > app.prefs.ram_warn_pct as f64);
        for g in &s.gpus {
            bar(ui, "GPU", g.mem_used_mb / 1024.0, g.mem_total_mb / 1024.0, false);
            ui.label(small(format!("{} · {:.0} % upptagen · {:.0} °C", g.name, g.util_pct, g.temp_c)));
        }
        false
    });
    let mut action: Option<usize> = None;
    section(ui, "Städa", |ui| {
        for (i, (label, help)) in jarvis_core::syswatch::CLEANUPS.iter().enumerate() {
            row(ui, label, help, |ui| {
                if ui.add(secondary("Städa")).clicked() {
                    action = Some(i);
                }
                false
            });
        }
        false
    });
    if let Some(i) = action {
        match jarvis_core::syswatch::cleanup(i) {
            Ok(m) => app.toast(m),
            Err(e) => app.toast_err(e.to_string()),
        }
    }
    let mut kill: Option<(u32, String)> = None;
    section(ui, "Program", |ui| {
        if !s.hung.is_empty() {
            ui.label(RichText::new("Svarar inte").size(16.0).color(pal().ochre));
            for p in &s.hung {
                ui.horizontal(|ui| {
                    ui.label(format!("{} · {:.0} MB", p.name, p.mb));
                    if ui.add(secondary("Stäng")).clicked() {
                        kill = Some((p.pid, p.name.clone()));
                    }
                });
            }
            ui.add_space(8.0);
        }
        ui.label(RichText::new("Använder mest minne").size(16.0).color(pal().ink));
        egui::Grid::new("procs").num_columns(3).spacing([18.0, 6.0]).show(ui, |ui| {
            for p in s.top.iter().take(10) {
                ui.label(&p.name);
                ui.label(RichText::new(format!("{:.0} MB", p.mb)).color(pal().ink2));
                if ui.add(ghost("Stäng")).on_hover_text("Avslutar programmet direkt. Osparat försvinner.").clicked() {
                    kill = Some((p.pid, p.name.clone()));
                }
                ui.end_row();
            }
        });
        false
    });
    if let Some((pid, name)) = kill {
        match jarvis_core::syswatch::kill(pid, &name) {
            Ok(()) => app.toast(format!("{name} är stängt")),
            Err(e) => app.toast_err(e.to_string()),
        }
    }
    let p = &mut app.prefs;
    let changed = section(ui, "Bevakning", |ui| {
        let mut c = false;
        c |= row(ui, "Håll koll på datorn", "Anton tittar varje minut och säger till när något håller på att ta slut.", |ui| toggle(ui, &mut p.pc_watch));
        c |= row(ui, "Varna under", "Ledigt utrymme på en disk.", |ui| ui.add(egui::Slider::new(&mut p.disk_warn_gb, 5..=200).suffix(" GB")).changed());
        c |= row(ui, "Varna över", "Använt minne.", |ui| ui.add(egui::Slider::new(&mut p.ram_warn_pct, 50..=99).suffix(" %")).changed());
        c
    });
    if changed {
        app.save_prefs();
    }
}

pub fn connections(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let team_names: Vec<String> = app.snap.teams.iter().map(|t| t.team().name.clone()).collect();
    let data_dir = app.data_dir.clone();
    let ios_link = crate::iphone::link(app);
    let mut ios_check = false;
    let p = &mut app.prefs;
    let mut changed = false;
    let mut test_push = false;
    changed |= collapsible_section(ui, "agent-tools", "Tjänster och behörigheter", "", false, |ui| {
        ui.label("Gäller Antons inbyggda agentverktyg i alla projekt. Separata program och externa verktyg har egna behörigheter.");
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
        ui.strong("Bara i huvudchatten");
        ui.label("Anton kan läsa status på begäran. Spara nycklarna under API-nycklar med delning avstängd. Spotify kräver en giltig åtkomsttoken. GitHub räknar upp till 100 olästa notiser.");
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
        ui.strong("Genvägar på datorn");
        ui.label("Tillåt Anton att öppna valda sidor eller Windows-program från huvudchatten.");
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
        c |= row(ui, "Styr Anton från telefonen", "Se vad teamen gör, godkänn, svara och prata med Anton var du än är. Går via Tailscale, ett gratis privat nät mellan dina enheter, så inget ligger öppet på internet.", |ui| {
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
    if p.mobile_on {
        let ios_sum = if crate::iphone::installed(&data_dir).is_some() { "Hämtad" } else { "Ej hämtad" };
        collapsible_section(ui, "iphone", "iPhone-appen", ios_sum, false, |ui| {
            ios_check = iphone_app(ui, &data_dir, ios_link.as_ref());
            false
        });
    }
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
            ui.label(RichText::new("Så kopplar du telefonen:").size(16.0).color(pal().ink));
            ui.label(RichText::new("1. Installera ntfy (App Store eller Google Play).").size(14.0).color(pal().ink2));
            ui.label(RichText::new("2. Tryck + och prenumerera på kanalen nedan. Den är hemlig, dela den inte.").size(14.0).color(pal().ink2));
            ui.label(RichText::new(format!("3. Vill du skriva till Anton: prenumerera också på {}-svar och skriv där.", p.phone_topic)).size(14.0).color(pal().ink2));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = S2;
                ui.label(RichText::new(&p.phone_topic).monospace().size(16.0).color(pal().accent_ink));
                if ui.add(secondary("\u{E196} Kopiera")).clicked() {
                    ui.ctx().copy_text(p.phone_topic.clone());
                }
                test_push = ui.add(secondary("Skicka en testnotis")).clicked();
            });
            qr(ui, &format!("https://ntfy.sh/{}", p.phone_topic));
            ui.add_space(10.0);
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
        c |= row(ui, "Din adress", "Anton skickar från den och alltid till den.", |ui| text(ui, &mut p.smtp_user, "namn@example.org", 360.0));
        c |= row(ui, "Fler mottagare", "Adresser agenterna också får mejla, med komma emellan.", |ui| text(ui, &mut p.mail_to_owner, "", 360.0));
        c
    });
    let game_sum = if p.handover_on || !p.game_lock_file.trim().is_empty() { "Aktiv" } else { "Av" };
    changed |= collapsible_section(ui, "game", "Spel och överlämningar", game_sum, false, |ui| {
        let mut c = row(ui, "Spellåset", "Filen som agenterna låser innan de startar ett spel, så att bara ett automatiskt test körs åt gången.", |ui| text(ui, &mut p.game_lock_file, "", 360.0));
        c |= row(ui, "Läs överlämningar", "När en anteckning i mappen är ny eller ändrad får teamets lead veta det och tar hand om den.", |ui| toggle(ui, &mut p.handover_on));
        if p.handover_on {
            c |= row(ui, "Mapp", "", |ui| text(ui, &mut p.handover_dir, "Välj en mapp med överlämningar", 360.0));
            c |= row(ui, "Till teamet", "Automatiskt: teamet som hör till mappens projekt.", |ui| {
                let shown = if p.handover_team.is_empty() { "Automatiskt".to_string() } else { p.handover_team.clone() };
                let mut c = false;
                egui::ComboBox::from_id_salt("handover-team").selected_text(shown).width(240.0).show_ui(ui, |ui| {
                    c |= ui.selectable_value(&mut p.handover_team, String::new(), "Automatiskt").changed();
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
    if ios_check {
        crate::iphone::check_now(data_dir);
    }
    if test_push {
        let topic = app.prefs.phone_topic.clone();
        match jarvis_core::connect::phone_push(&topic, "Anton", "Telefonen är kopplad. Här hamnar allt som behöver dig.", &[]) {
            Ok(()) => app.toast("Testnotisen är skickad"),
            Err(e) => app.toast_err(e.to_string()),
        }
    }
    if changed {
        app.save_prefs();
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
        ui.add(egui::Label::new(RichText::new(t).size(14.0).color(pal().ink2)).wrap());
    };
    let mut check_again = false;
    match &st.tailscale {
        Tailscale::Unknown | Tailscale::Checking => {
            ui.label(RichText::new("Letar efter Tailscale…").size(14.0).color(pal().ink2));
        }
        Tailscale::NotInstalled => {
            ui.colored_label(pal().ochre, "Tailscale behövs, en gång.");
            step(ui, "1. Installera Tailscale på datorn och logga in.");
            step(ui, "2. Installera Tailscale i telefonen och logga in med samma konto.");
            ui.horizontal(|ui| {
                ui.hyperlink_to("Hämta Tailscale", "https://tailscale.com/download");
                check_again = ui.add(secondary("Kolla igen")).clicked();
            });
        }
        Tailscale::LoggedOut => {
            ui.colored_label(pal().ochre, "Tailscale är installerat men inte inloggat. Logga in via ikonen vid klockan.");
            check_again = ui.add(secondary("Kolla igen")).clicked();
        }
        Tailscale::NeedsHttps(link) => {
            ui.colored_label(pal().ochre, "Slå på HTTPS en gång i Tailscale, så fungerar mikrofonen och hemskärmsappen.");
            ui.horizontal(|ui| {
                ui.hyperlink_to("Öppna Tailscale och slå på HTTPS", link);
                check_again = ui.add(secondary("Kolla igen")).clicked();
            });
        }
        Tailscale::Failed(e) => {
            ui.colored_label(pal().red, format!("Tailscale: {e}"));
            check_again = ui.add(secondary("Försök igen")).clicked();
        }
        Tailscale::Ready(url) => {
            let link = crate::mobile::phone_link(url, &p.mobile_token);
            ui.colored_label(pal().green, "Klart att koppla telefonen.");
            step(ui, "1. Tailscale ska vara igång i telefonen.");
            step(ui, "2. Skanna koden med kameran och öppna länken.");
            step(ui, "3. Safari: Dela › Lägg till på hemskärmen. Nu är Anton en app.");
            ui.add_space(6.0);
            qr(ui, &link);
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = S2;
                ui.label(RichText::new(url).monospace().size(14.0).color(pal().accent_ink));
                if ui.add(secondary("\u{E196} Kopiera länken")).clicked() {
                    ui.ctx().copy_text(link.clone());
                }
                if ui.add(secondary("Byt nyckel")).on_hover_text("Gamla länkar och hemskärmsikoner slutar fungera").clicked() {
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

/// The native iPhone app: which build this PC has, and the SideStore source to add once.
/// Returns true when the owner asks for a new version.
fn iphone_app(ui: &mut egui::Ui, data_dir: &std::path::Path, link: Option<&(String, String)>) -> bool {
    let mut check = false;
    ui.add(egui::Label::new(RichText::new("En riktig app i stället för hemskärmslänken. Lägg till källan nedan i SideStore en gång, så hämtar telefonen nya versioner härifrån via Tailscale.").size(14.0).color(pal().ink2)).wrap());
    ui.add_space(8.0);
    let have = crate::iphone::installed(data_dir).unwrap_or_else(|| "Ingen hämtad än".into());
    row(ui, "Version på datorn", "", |ui| {
        ui.label(RichText::new(have).size(16.0).color(pal().ink));
        false
    });
    let st = crate::iphone::status().lock().unwrap().clone();
    if let Some(b) = st.busy {
        ui.label(RichText::new(b).size(14.0).color(pal().ink2));
    } else if let Some(e) = &st.error {
        ui.colored_label(pal().red, e);
    } else if let Some(m) = &st.message {
        ui.label(RichText::new(m).size(14.0).color(pal().ink2));
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = S2;
        check = ui.add_enabled(st.busy.is_none(), secondary("Leta efter ny version")).clicked();
        if ui.add_enabled(st.busy.is_none(), secondary("Bygg ny version")).on_hover_text("Startar ett nytt bygge av appen på GitHub").clicked() {
            crate::iphone::build_now();
        }
    });
    ui.add_space(10.0);
    match link {
        Some((base, key)) => {
            let src = jarvis_core::ios::source_url(base, key);
            ui.label(RichText::new("Källa för SideStore: skanna eller kopiera, och lägg till under Sources.").size(14.0).color(pal().ink2));
            ui.add_space(6.0);
            qr(ui, &src);
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = S2;
                // The key stays out of sight; the code and the copy button carry it.
                ui.label(RichText::new(format!("{}/ios/source.json", base.trim_end_matches('/'))).monospace().size(14.0).color(pal().accent_ink));
                if ui.add(secondary("\u{E196} Kopiera källan")).clicked() {
                    ui.ctx().copy_text(src.clone());
                }
            });
        }
        None => {
            ui.label(RichText::new("Källan visas här när Tailscale är klart ovan.").size(14.0).color(pal().ink2));
        }
    }
    check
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
/// must never show as "$-0.00".
fn usd(v: f64) -> String {
    format!("${:.2}", v + 0.0)
}

pub fn budget(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let month = jarvis_core::store::this_month();
    let rows = app.store.spend(&month).unwrap_or_default();
    let is_paid_api = |provider: &str| Provider::parse(provider) == Some(Provider::OpenCode);
    let paid_spend: f64 = rows.iter().filter(|r| is_paid_api(&r.provider)).map(|r| r.cost_usd).sum();
    let sub_value: f64 = rows.iter().filter(|r| !is_paid_api(&r.provider)).map(|r| r.cost_usd).sum();
    let p = &mut app.prefs;
    let state = jarvis_core::supervisor::budget_state(&app.store, p);
    let intro = if paid_spend > 0.0001 {
        format!("Claude, ChatGPT och Gemini ingår i dina abonnemang. DeepSeek/OpenRouter betalas per användning: {} den här månaden.", usd(paid_spend))
    } else {
        "Du betalar inget extra – allt går via dina abonnemang. Siffrorna visar bara vad det hade kostat med API, som jämförelse.".into()
    };
    ui.add(egui::Label::new(RichText::new(intro).size(14.0).color(if paid_spend > 0.0001 { pal().ink } else { pal().ink2 })).wrap());
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("API-värde: {}", usd(sub_value))).font(semibold(24.0)).color(pal().ink2));
        if paid_spend > 0.0001 {
            ui.add_space(14.0);
            ui.label(RichText::new(format!("Kostnad: {}", usd(paid_spend))).font(semibold(20.0)).color(pal().ink));
        }
        ui.label(RichText::new(if p.budget_month_usd > 0.0 { format!("av ${:.0} den här månaden", p.budget_month_usd) } else { "den här månaden".into() }).size(14.0).color(pal().ink3));
    });
    match state {
        jarvis_core::supervisor::Budget::Tight => {
            ui.colored_label(pal().ochre, "Över 80 % av budgeten: andra team än Anton kör nu billigare modeller.");
        }
        jarvis_core::supervisor::Budget::Out => {
            ui.colored_label(pal().red, "Budgeten är slut: andra team än Anton väntar tills du höjer den.");
        }
        _ => {}
    }
    ui.add_space(10.0);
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
            ui.label(RichText::new("Inget använt den här månaden än.").size(14.0).color(pal().ink2));
            return false;
        }
        egui::Grid::new("spend").num_columns(5).spacing([22.0, 8.0]).striped(true).show(ui, |ui| {
            let last_col = if paid_spend > 0.0001 { "API-värde / Kostnad" } else { "API-värde" };
            for h in ["Team", "Motor", "Modell", "Tokens", last_col] {
                ui.label(RichText::new(h).size(14.0).color(pal().ink3));
            }
            ui.end_row();
            for r in &rows {
                ui.label(&r.team);
                ui.label(Provider::parse(&r.provider).map(|p| p.label()).unwrap_or(&r.provider));
                ui.label(RichText::new(crate::dialogs::friendly_model(&r.model)).size(14.0).color(pal().ink));
                ui.label(RichText::new(format!("{:.1} M", r.tokens as f64 / 1e6)).color(pal().ink2));
                if is_paid_api(&r.provider) {
                    ui.label(RichText::new(format!("{} · Kostnad (betalas per användning)", usd(r.cost_usd))).color(pal().ink));
                } else {
                    ui.label(RichText::new(format!("{} · API-värde (ingår i abonnemang)", usd(r.cost_usd))).color(pal().ink2));
                }
                ui.end_row();
            }
        });
        false
    });
    let accounts = app.store.accounts().unwrap_or_default();
    if !accounts.is_empty() {
        section(ui, "Konton", |ui| {
            for a in &accounts {
                let used: f64 = rows.iter().filter(|r| r.account == a.id).map(|r| r.cost_usd).sum();
                let (kind, color) = if a.provider == Provider::OpenCode {
                    ("Kostnad (betalas per användning)", pal().ink)
                } else {
                    ("API-värde (ingår i abonnemang)", pal().ink2)
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&a.name).size(16.0));
                    ui.label(RichText::new(format!("{} · {kind} {} den här månaden", a.provider.label(), usd(used))).size(14.0).color(color));
                });
            }
            ui.label(small("När ett konto når sin gräns byter Anton själv till nästa konto för samma motor."));
            false
        });
    }
    if std::mem::take(&mut changed) {
        app.save_prefs();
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
}
