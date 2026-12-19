//! Every dialog has a primary action and a way out (Cancel / Esc).

use crate::app::{ConfirmAction, Dialog, JarvisApp, Route};
use crate::language::Words;
use crate::theme::{self, *};
use egui::{RichText, Stroke};
use jarvis_core::model::*;
use jarvis_core::portable::{self, PortableMember};
use jarvis_core::supervisor::{LaunchOptions, LeadOverride};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Blank,
    Template,
    Kit,
    Json,
    AgentTeams,
}

pub struct NewTeamState {
    /// 0 = where the team comes from, name and folder; 1 = check the lead and members.
    pub step: u8,
    pub source: Source,
    pub name: String,
    pub description: String,
    pub project: String,
    pub permission_mode: PermissionMode,
    pub lead_provider: Provider,
    pub lead_model: String,
    pub lead_effort: Effort,
    pub lead_account: Option<String>,
    pub lead_prompt: String,
    pub members: Vec<PortableMember>,
    pub template_id: String,
    pub kit_path: String,
    pub kit_profile: String,
    pub json_text: String,
    pub at_team: usize,
    pub found: Vec<jarvis_core::migrate::FoundTeam>,
    pub error: Option<String>,
    pub warnings: Vec<String>,
}

pub struct MemberDraft {
    pub member: Member,
    pub is_new: bool,
    pub provider_before: Provider,
}

pub struct RelaunchState {
    pub team_id: String,
    pub provider: Provider,
    pub model: String,
    pub effort: Effort,
    pub account: Option<String>,
    pub fresh: bool,
    pub was_launched: bool,
}

pub struct TaskDraft {
    pub task: Task,
    pub is_new: bool,
    pub comment: String,
}

// ---------------- openers ----------------

pub fn open_new_team(app: &mut JarvisApp) {
    let src = if app.agent_kit_path().is_empty() { Source::Template } else { Source::Kit };
    open_new_team_with(app, src);
}

pub fn open_new_team_with(app: &mut JarvisApp, source: Source) {
    let kit_path = app.agent_kit_path();
    let mut st = NewTeamState {
        step: 0,
        source,
        name: String::new(),
        description: String::new(),
        project: app.snap.projects.first().map(|p| p.path.clone()).unwrap_or_default(),
        permission_mode: PermissionMode::Auto,
        lead_provider: Provider::Claude,
        lead_model: "claude-opus-5-5".into(),
        lead_effort: Effort::High,
        lead_account: None,
        lead_prompt: String::new(),
        members: vec![],
        template_id: "builtin-dev".into(),
        kit_path: kit_path.clone(),
        kit_profile: String::new(),
        json_text: "[\n  {\"name\": \"developer\", \"workflow\": \"You implement tasks.\", \"providerId\": \"claude\", \"model\": \"claude-sonnet-5-5\"}\n]".into(),
        at_team: 0,
        found: jarvis_core::migrate::find_agent_teams_teams(&jarvis_core::migrate::claude_dir()),
        error: None,
        warnings: vec![],
    };
    if !kit_path.is_empty() {
        st.kit_profile = jarvis_core::portable::list_kit_profiles(std::path::Path::new(&kit_path)).into_iter().next().unwrap_or_default();
    }
    apply_source(app, &mut st);
    app.dialog = Some(Dialog::NewTeam(st));
}

pub fn open_new_member(app: &mut JarvisApp, team_id: &str) {
    let n = app.snap.team(team_id).map(|t| t.members.len()).unwrap_or(0);
    let mut m = Member::new(team_id, &format!("agent-{}", n + 1), false);
    m.position = n as i64 + 1;
    m.model = "claude-sonnet-5-5".into();
    app.dialog = Some(Dialog::EditMember(MemberDraft { provider_before: m.provider, member: m, is_new: true }));
}

pub fn open_edit_member(app: &mut JarvisApp, m: &Member) {
    app.dialog = Some(Dialog::EditMember(MemberDraft { member: m.clone(), is_new: false, provider_before: m.provider }));
}

pub fn open_relaunch(app: &mut JarvisApp, team_id: &str) {
    let Some(tv) = app.snap.team(team_id) else { return };
    let Some(lead) = tv.lead() else { return };
    app.dialog = Some(Dialog::Relaunch(RelaunchState {
        team_id: team_id.to_string(),
        provider: lead.provider,
        model: lead.model.clone(),
        effort: lead.effort,
        account: lead.account_id.clone(),
        fresh: false,
        was_launched: tv.launched,
    }));
}

pub fn open_new_task(app: &mut JarvisApp, team_id: &str) {
    let now = now_ms();
    app.dialog = Some(Dialog::Task(TaskDraft {
        task: Task {
            id: String::new(),
            team_id: team_id.to_string(),
            number: 0,
            title: String::new(),
            description: String::new(),
            status: TaskStatus::Todo,
            assignee: None,
            created_by: USER.into(),
            created_at: now,
            updated_at: now,
            checkout_by: None,
            checkout_at: None,
        },
        is_new: true,
        comment: String::new(),
    }));
}

pub fn open_task(app: &mut JarvisApp, t: &Task) {
    app.dialog = Some(Dialog::Task(TaskDraft { task: t.clone(), is_new: false, comment: String::new() }));
}

// ---------------- widgets ----------------

pub fn friendly_model(id: &str) -> String {
    match id.trim() {
        "claude-opus-5-5" | "opus" => "Claude Opus 5.5 (mest noggrann)".into(),
        "claude-sonnet-5-5" | "sonnet" => "Claude Sonnet 5.5 (balanserad)".into(),
        "claude-haiku-5-5" | "claude-haiku-4-5" | "haiku" => "Claude Haiku (snabbast)".into(),
        "gpt-6.3-astra" => "GPT-6.3 Astra (mest noggrann)".into(),
        "gpt-6.3" => "GPT-6.3 (balanserad)".into(),
        "gpt-6.3-mini" => "GPT-6.3 Mini (snabbast)".into(),
        "deepseek/deepseek-flash" => "DeepSeek Flash (snabb)".into(),
        "opencode-go/deepseek-v4.1-flash" => "DeepSeek V4.1 Flash (OpenCode Go)".into(),
        "opencode-go/deepseek-v4-pro" | "deepseek/deepseek-v4-pro" => "DeepSeek (äldre val, körs med Flash)".into(),
        "opencode/deepseek-v4.1-flash-free" => "DeepSeek Flash (gratis)".into(),
        "openrouter/anthropic/claude-sonnet-5-5" => "Claude Sonnet via OpenRouter".into(),
        "gemini-4-neon-high" => "Gemini 4 Neon · hög".into(),
        "gemini-4-neon-medium" => "Gemini 4 Neon · normal".into(),
        "gemini-4-neon-xhigh" => "Gemini 4 Neon · max".into(),
        "gemini-4-neon-low" => "Gemini 4 Neon · lätt".into(),
        other if other.is_empty() => "Välj modell…".into(),
        other => other.to_string(),
    }
}

fn friendly_role(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "developer" => "Utvecklare".into(),
        "senior-developer" => "Senior utvecklare".into(),
        "senior-codex" => "Senior utvecklare (Codex)".into(),
        "reviewer" => "Granskare".into(),
        "reviewer-claude" => "Granskare (Claude)".into(),
        "reviewer-codex" => "Granskare (Codex)".into(),
        "qa" | "qa-engineer" | "tester" => "Testare".into(),
        "helper" => "Hjälpare".into(),
        "researcher" => "Utredare".into(),
        "writer" => "Skribent".into(),
        _ => name.to_string(),
    }
}

fn effort_short(e: Effort) -> Option<&'static str> {
    match e {
        Effort::Default => None,
        Effort::Low => Some("snabb"),
        Effort::Medium => Some("normal"),
        Effort::High | Effort::XHigh => Some("noggrann"),
        Effort::Max => Some("max"),
    }
}

pub fn provider_picker(ui: &mut egui::Ui, p: &mut Provider) -> bool {
    let before = *p;
    let opts: Vec<(Provider, &str)> = Provider::ALL.iter().map(|opt| (*opt, opt.label())).collect();
    crate::prefs_ui::segmented(ui, p, &opts);
    *p != before
}

pub fn model_picker(ui: &mut egui::Ui, id: &str, p: Provider, model: &mut String) {
    let suggested = p.suggested_models();
    let custom_id = egui::Id::unique(("model-custom", id));
    let is_known = suggested.iter().any(|s| *s == model.as_str());
    let mut custom = ui.data(|d| d.get_temp::<bool>(custom_id).unwrap_or(!is_known && !model.is_empty()));
    if !is_known && !model.is_empty() {
        custom = true;
    }
    let selected_label = if custom {
        "Annan modell…".to_string()
    } else {
        friendly_model(model)
    };
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt(("models", id)).selected_text(selected_label).width(260.0).show_ui(ui, |ui| {
            for s in suggested {
                if ui.selectable_label(!custom && model.as_str() == *s, friendly_model(s)).clicked() {
                    *model = (*s).to_string();
                    custom = false;
                }
            }
            ui.separator();
            if ui.selectable_label(custom, "Annan modell…").clicked() {
                custom = true;
            }
        });
        if custom {
            let resp = ui.add(egui::TextEdit::singleline(model).desired_width(220.0).hint_text("t.ex. claude-sonnet-5-5"));
            crate::text_menu::attach(resp, &mut *model);
        }
    });
    ui.data_mut(|d| d.insert_temp(custom_id, custom));
}

pub fn effort_picker(ui: &mut egui::Ui, e: &mut Effort) {
    // Four clear choices keep cognitive load low while preserving existing stored values until changed.
    let mut bucket = match *e {
        Effort::Low => Effort::Low,
        Effort::High | Effort::XHigh => Effort::High,
        Effort::Max => Effort::Max,
        _ => Effort::Default,
    };
    let before = bucket;
    crate::prefs_ui::segmented(
        ui,
        &mut bucket,
        &[
            (Effort::Default, "Standard"),
            (Effort::Low, "Snabb"),
            (Effort::High, "Noggrann"),
            (Effort::Max, "Max"),
        ],
    );
    if bucket != before {
        *e = bucket;
    }
}

pub fn account_picker(ui: &mut egui::Ui, id: &str, accounts: &[Account], p: Provider, acc: &mut Option<String>) {
    let label = acc
        .as_ref()
        .and_then(|a| accounts.iter().find(|x| &x.id == a))
        .map(|a| a.name.clone())
        .unwrap_or_else(|| "Standard (din vanliga inloggning)".into());
    egui::ComboBox::from_id_salt(("acc", id)).selected_text(label).width(260.0).show_ui(ui, |ui| {
        ui.selectable_value(acc, None, "Standard (din vanliga inloggning)");
        for a in accounts.iter().filter(|a| a.provider == p) {
            ui.selectable_value(acc, Some(a.id.clone()), format!("\u{E4C2} {}", a.name));
        }
    });
    if let Some(a) = acc.as_ref().and_then(|a| accounts.iter().find(|x| &x.id == a)) {
        if a.provider != p {
            ui.colored_label(pal().ochre, format!("Kontot är för {}. Välj ett annat.", a.provider.label()));
        }
    }
}

fn field(ui: &mut egui::Ui, label: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(label).size(12.0).color(pal().ink2));
}

fn modal<R>(ctx: &egui::Context, id: &str, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> (R, bool) {
    let resp = egui::Modal::new(egui::Id::unique(("modal", id)))
        .backdrop_color(egui::Color32::from_black_alpha(if theme::is_dark() {170} else {102}))
        .frame(egui::Frame::new().fill(pal().raised).stroke(egui::Stroke::new(1.0, pal().rule)).shadow(egui::Shadow { offset: [0, 14], blur: 38, spread: 0, color: egui::Color32::from_black_alpha(62) }).corner_radius(egui::CornerRadius::same(theme::R_LG)).inner_margin(egui::Margin::same(24)))
        .show(ctx, |ui| {
            ui.set_width(width);
            // Dialogs rise into place instead of blinking on.
            crate::motion::enter(ui, egui::Id::unique(("modal-in", id)), 0, 14.0, add)
        });
    let close = resp.should_close();
    (resp.inner, close)
}

fn footer_danger(ui: &mut egui::Ui, words: Words, danger_label: &str, enabled: bool) -> (bool, bool) {
    let mut ok = false;
    let mut cancel = false;
    ui.add_space(10.0);
    ui.separator();
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if enabled {
                if ui.add(danger(danger_label)).clicked() {
                    ok = true;
                }
            } else {
                let b = egui::Button::new(RichText::new(danger_label).color(pal().ink3))
                    .fill(pal().sunken)
                    .stroke(Stroke::new(1.0, pal().rule))
                    .corner_radius(egui::CornerRadius::same(R_SM))
                    .min_size(egui::vec2(0.0, 34.0));
                ui.add_enabled(false, b).on_disabled_hover_text(words.text("Fix the errors in the list first."));
            }
            if !enabled {
                ui.label(small(words.text("Fix the errors in the list first.")));
            }
            if ui.add(secondary(words.text("Cancel"))).clicked() {
                cancel = true;
            }
        });
    });
    (ok, cancel)
}

fn footer(ui: &mut egui::Ui, words: Words, primary_label: &str, enabled: bool) -> (bool, bool) {
    footer_why(ui, words, primary_label, enabled, words.text("Complete the missing fields above."))
}

fn footer_why(ui: &mut egui::Ui, words: Words, primary_label: &str, enabled: bool, reason: &str) -> (bool, bool) {
    footer_with_why(ui, words, primary_label, enabled, reason, |_| {})
}

/// Footer with something extra at the far left, such as a delete button, kept well away
/// from Spara so it is never hit by mistake. When the primary button is disabled, the
/// reason is shown inline next to it so the user never has to guess.
fn footer_with_why(ui: &mut egui::Ui, words: Words, primary_label: &str, enabled: bool, reason: &str, left: impl FnOnce(&mut egui::Ui)) -> (bool, bool) {
    let mut ok = false;
    let mut cancel = false;
    ui.add_space(10.0);
    ui.separator();
    ui.horizontal(|ui| {
        left(ui);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary_when(ui, enabled, primary_label, reason).clicked() {
                ok = true;
            }
            if ui.add(secondary(words.text("Cancel"))).clicked() {
                cancel = true;
            }
            if !enabled && !reason.is_empty() {
                ui.label(RichText::new(reason).size(12.0).color(pal().ink2));
            }
        });
    });
    (ok, cancel)
}

// ---------------- dispatcher ----------------

pub fn show(app: &mut JarvisApp, ctx: &egui::Context) {
    let Some(dialog) = app.dialog.take() else { return };
    let keep = match dialog {
        Dialog::NewTeam(st) => new_team(app, ctx, st),
        Dialog::Launch { team_id, brief, problems } => launch(app, ctx, team_id, brief, problems),
        Dialog::Relaunch(st) => relaunch(app, ctx, st),
        Dialog::EditMember(d) => edit_member(app, ctx, d),
        Dialog::MembersJson { team_id, text, error } => members_json(app, ctx, team_id, text, error),
        Dialog::EditTeam(t) => edit_team(app, ctx, t),
        Dialog::Task(d) => task(app, ctx, d),
        // The owner turned confirmations off: do it at once.
        Dialog::Confirm { action, .. } if !app.prefs.confirm_deletes => {
            app.confirm(action);
            None
        }
        Dialog::Confirm { title, body, action } => confirm(app, ctx, title, body, action),
        Dialog::AddAccount { name, provider } => crate::settings::add_account_dialog(app, ctx, name, provider),
        Dialog::AddKey { name, value, share } => crate::settings::add_key_dialog(app, ctx, name, value, share),
        Dialog::SaveTemplate { team_id, name, description } => save_template(app, ctx, team_id, name, description),
        Dialog::Diagnostics { team_id } => diagnostics(app, ctx, team_id),
        Dialog::Shortcuts => shortcuts(ctx),
    };
    if let Some(d) = keep {
        if app.dialog.is_none() {
            app.dialog = Some(d);
        }
    }
}

// ---------------- new team ----------------

fn apply_source(app: &JarvisApp, st: &mut NewTeamState) {
    st.error = None;
    st.warnings.clear();
    match st.source {
        Source::Blank => {
            st.members.clear();
            st.lead_prompt.clear();
        }
        Source::Template => {
            if let Some(t) = app.snap.templates.iter().find(|t| t.id == st.template_id) {
                st.members = t.members.clone();
                st.lead_prompt = t.lead_prompt.clone();
                if t.id == "builtin-go-review" {
                    st.lead_provider = jarvis_core::adaptive::default_service(&app.store);
                    let (model,effort) = jarvis_core::adaptive::ceiling(st.lead_provider);
                    st.lead_model = model.into();
                    st.lead_effort = effort;
                    if let Some(review) = st.members.iter_mut().find(|m| m.name == "reviewer") {
                        review.provider_id = Some(st.lead_provider.as_str().into());
                        review.model = Some(model.into());
                        review.effort = Some(effort.as_str().into());
                    }
                    st.lead_account = None;
                }
                if st.name.is_empty() || app.snap.templates.iter().any(|x| x.name == st.name) {
                    st.name = t.name.clone();
                }
            }
        }
        Source::Kit => {
            if st.kit_profile.is_empty() {
                st.members.clear();
                return;
            }
            match portable::load_kit_profile(std::path::Path::new(&st.kit_path), &st.kit_profile) {
                Ok(p) => {
                    st.members = p.members;
                    st.lead_prompt = p.lead_prompt;
                    st.warnings = p.warnings;
                    st.name = p.name;
                }
                Err(e) => {
                    st.members.clear();
                    st.error = Some(format!("{e:#}"));
                }
            }
        }
        Source::Json => match portable::parse_members_json(&st.json_text) {
            Ok(m) => st.members = m.into_iter().filter(|m| !m.is_lead()).collect(),
            Err(e) => {
                st.members.clear();
                st.error = Some(format!("{e:#}"));
            }
        },
        Source::AgentTeams => {
            if let Some(f) = st.found.get(st.at_team).cloned() {
                st.members = f.members;
                st.name = f.name;
                st.project = f.project_path;
                if let Some(p) = f.lead.provider_id.as_deref().and_then(Provider::parse) {
                    st.lead_provider = p;
                }
                if let Some(m) = f.lead.model {
                    st.lead_model = m;
                }
                if let Some(e) = f.lead.effort {
                    st.lead_effort = Effort::parse(&e);
                }
            } else {
                st.members.clear();
            }
        }
    }
}

fn new_team(app: &mut JarvisApp, ctx: &egui::Context, mut st: NewTeamState) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let mut reapply = false;
    let mut create = false;
    let mut cancel = false;
    let accounts = app.snap.accounts.clone();
    let templates = app.snap.templates.clone();
    let projects = app.snap.projects.clone();
    let (_, close) = modal(ctx, "new-team", 720.0, |ui| {
        ui.label(heading("Nytt team"));
        ui.label(small(if st.step == 0 { "Steg 1 av 2 · Varifrån kommer teamet, och var ska det jobba?" } else { "Steg 2 av 2 · Kolla leaden och medlemmarna. Allt går att ändra efteråt." }));
        ui.add_space(6.0);
        if st.step == 0 {
            let before = st.source;
            ui.horizontal_wrapped(|ui| {
                crate::prefs_ui::segmented(
                    ui,
                    &mut st.source,
                    &[
                        (Source::Template, "Från mall"),
                        (Source::Blank, "Tomt team"),
                        (Source::Kit, "Egna profiler"),
                    ],
                );
            });
            let more_id = egui::Id::unique("nt-more-import");
            let mut show_more = ui.data(|d| d.get_temp::<bool>(more_id).unwrap_or(matches!(st.source, Source::AgentTeams | Source::Json)));
            ui.add_space(4.0);
            if ui.add(ghost(if show_more { "Dölj importval" } else { "Importera från annat verktyg eller fil…" }).min_size(egui::vec2(0.0, 28.0))).clicked() {
                show_more = !show_more;
                ui.data_mut(|d| d.insert_temp(more_id, show_more));
            }
            if show_more {
                ui.horizontal_wrapped(|ui| {
                    crate::prefs_ui::segmented(
                        ui,
                        &mut st.source,
                        &[
                            (Source::AgentTeams, "Agent Teams AI"),
                            (Source::Json, "Klistra in lista"),
                        ],
                    );
                });
            }
            if st.source != before {
                reapply = true;
            }
        }
        ui.add_space(6.0);
        egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.62).show(ui, |ui| {
            if st.step == 0 {
                match st.source {
                    Source::Template => {
                        field(ui, "Mall");
                        for t in &templates {
                            let sel = st.template_id == t.id;
                            let fill = if sel { pal().sunken } else { pal().page };
                            let stroke = if sel { pal().border } else { pal().rule };
                            let resp = egui::Frame::new()
                                .fill(fill)
                                .stroke(Stroke::new(1.0, stroke))
                                .corner_radius(egui::CornerRadius::same(R_SM))
                                .inner_margin(egui::Margin::symmetric(12, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(&t.name).font(medium(14.0)).color(pal().ink));
                                        ui.label(RichText::new(&t.description).size(12.0).color(pal().ink2));
                                    });
                                })
                                .response
                                .interact(egui::Sense::click());
                            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                st.template_id = t.id.clone();
                                st.name = t.name.clone();
                                reapply = true;
                            }
                            ui.add_space(4.0);
                        }
                    }
                    Source::Kit => {
                        field(ui, "Mapp med profiler");
                        ui.horizontal(|ui| {
                            let resp = ui.add(egui::TextEdit::singleline(&mut st.kit_path).desired_width(420.0));
                            let resp = crate::text_menu::attach(resp, &mut st.kit_path);
                            if resp.lost_focus() || (resp.changed() && !resp.has_focus()) {
                                reapply = true;
                            }
                            if ui.add(secondary("Välj…")).clicked() {
                                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                                    st.kit_path = p.display().to_string();
                                    st.kit_profile = portable::list_kit_profiles(&p).into_iter().next().unwrap_or_default();
                                    reapply = true;
                                }
                            }
                        });
                        let profiles = portable::list_kit_profiles(std::path::Path::new(&st.kit_path));
                        if profiles.is_empty() {
                            ui.colored_label(pal().ochre, "Hittade inga profiler i mappen. Välj mappen där dina teamprofiler ligger.");
                        } else {
                            field(ui, "Profil");
                            ui.horizontal_wrapped(|ui| {
                                let mut idx = profiles.iter().position(|p| *p == st.kit_profile).unwrap_or(0);
                                let opts: Vec<(usize, &str)> = profiles.iter().enumerate().map(|(i, p)| (i, p.as_str())).collect();
                                if crate::prefs_ui::segmented(ui, &mut idx, &opts) {
                                    st.kit_profile = profiles[idx].clone();
                                    reapply = true;
                                }
                            });
                        }
                    }
                    Source::AgentTeams => {
                        if st.found.is_empty() {
                            ui.colored_label(pal().ochre, "Hittade inga sparade team från Agent Teams AI på den här datorn.");
                        } else {
                            field(ui, "Team från Agent Teams AI");
                            let names: Vec<String> = st.found.iter().map(|f| format!("{}  ({} medlemmar)", f.name, f.members.len())).collect();
                            for (i, n) in names.iter().enumerate() {
                                if ui.selectable_label(st.at_team == i, n).clicked() {
                                    st.at_team = i;
                                    reapply = true;
                                }
                            }
                        }
                    }
                    Source::Json => {
                        field(ui, "Klistra in en sparad medlemslista");
                        let resp = ui.add(egui::TextEdit::multiline(&mut st.json_text).code_editor().desired_rows(8).desired_width(f32::INFINITY));
                        if crate::text_menu::attach(resp, &mut st.json_text).changed() {
                            reapply = true;
                        }
                    }
                    Source::Blank => {}
                }
                if let Some(e) = &st.error {
                    ui.colored_label(pal().red, e);
                }
                for w in &st.warnings {
                    ui.colored_label(pal().ochre, w);
                }
                ui.add_space(6.0);
                ui.separator();
                egui::Grid::new("nt-grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                    ui.label(RichText::new("Namn").color(pal().ink2));
                    let resp = ui.add(egui::TextEdit::singleline(&mut st.name).desired_width(320.0).hint_text("t.ex. Webbappen"));
                    crate::text_menu::attach(resp, &mut st.name);
                    ui.end_row();
                    ui.label(RichText::new("Projektmapp").color(pal().ink2));
                    ui.horizontal(|ui| {
                        let resp = ui.add(egui::TextEdit::singleline(&mut st.project).desired_width(320.0).hint_text("mappen agenterna jobbar i"));
                        crate::text_menu::attach(resp, &mut st.project);
                        if ui.add(secondary("Välj…")).clicked() {
                            if let Some(p) = rfd::FileDialog::new().pick_folder() {
                                st.project = p.display().to_string();
                            }
                        }
                        if !projects.is_empty() {
                            egui::ComboBox::from_id_salt("recent-proj").selected_text("Senaste").width(90.0).show_ui(ui, |ui| {
                                for p in &projects {
                                    ui.selectable_value(&mut st.project, p.path.clone(), &p.path);
                                }
                            });
                        }
                    });
                    ui.end_row();
                    ui.label(RichText::new("Behörighet").color(pal().ink2));
                    ui.vertical(|ui| {
                        let perm_opts: Vec<(PermissionMode, &str)> = PermissionMode::ALL.iter().map(|m| (*m, m.label())).collect();
                        crate::prefs_ui::segmented(ui, &mut st.permission_mode, &perm_opts);
                        ui.label(small(st.permission_mode.help()));
                    });
                    ui.end_row();
                });
            } else {
                ui.label(theme::title("Lead"));
                provider_picker(ui, &mut st.lead_provider).then(|| st.lead_model = st.lead_provider.default_model().to_string());
                ui.add_space(4.0);
                let lp = st.lead_provider;
                model_picker(ui, "nt-lead", lp, &mut st.lead_model);
                ui.add_space(8.0);
                ui.label(theme::title(format!("Medlemmar ({})", st.members.len())));
                if st.members.is_empty() {
                    ui.label(small("Inga medlemmar. Leaden jobbar själv (solo). Du kan lägga till fler sen."));
                }
                for m in &st.members {
                    let p = m.provider_id.as_deref().and_then(Provider::parse).unwrap_or_default();
                    let raw_model = m.model.as_deref().unwrap_or_else(|| p.default_model());
                    let role = friendly_role(&m.name);
                    let eff = m.effort.as_deref().and_then(|e| effort_short(Effort::parse(e)));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&role).font(medium(14.0)).color(pal().ink));
                        ui.label(RichText::new(p.label()).size(12.0).color(pal().ink2));
                        ui.label(small(friendly_model(raw_model)));
                        if let Some(el) = eff {
                            ui.label(small(format!("· {el}")));
                        }
                    });
                }
                ui.add_space(8.0);
                // Rarely changed: tucked away so the common path stays short.
                egui::CollapsingHeader::new(RichText::new("Avancerat").color(pal().ink2)).show(ui, |ui| {
                    field(ui, "Leadens noggrannhet");
                    effort_picker(ui, &mut st.lead_effort);
                    field(ui, "Konto");
                    account_picker(ui, "nt-lead", &accounts, lp, &mut st.lead_account);
                    field(ui, "Leadens instruktioner");
                    let resp = ui.add(egui::TextEdit::multiline(&mut st.lead_prompt).desired_rows(5).desired_width(f32::INFINITY).hint_text("Valfritt. Beskriv kort hur leaden ska jobba."));
                    crate::text_menu::attach(resp, &mut st.lead_prompt);
                });
            }
        });
        let valid = !st.name.trim().is_empty() && st.error.is_none();
        let why = if st.name.trim().is_empty() { words.text("Enter a team name.") } else { words.text("Fix the error above first.") };
        if st.step == 0 {
            let (ok, c) = footer_why(ui, words, &format!("{} \u{E06C}", words.text("Next")), valid, why);
            if ok {
                st.step = 1;
            }
            cancel = c;
        } else {
            let mut back = false;
            let (ok, c) = footer_with_why(ui, words, words.text("Create team"), valid, why, |ui| {
                back = ui.add(secondary(&format!("\u{E138} {}", words.text("Back")))).clicked();
            });
            if back {
                st.step = 0;
            }
            create = ok;
            cancel = c;
        }
    });
    if reapply {
        apply_source(app, &mut st);
    }
    if cancel || close {
        return None;
    }
    if create {
        match create_team_from(app, &st) {
            Ok(id) => {
                app.toast(format!("Teamet {} är skapat", st.name.trim()));
                app.go(Route::Team(id.clone()));
                app.dirty = true;
                return None;
            }
            Err(e) => st.error = Some(format!("{e:#}")),
        }
    }
    Some(Dialog::NewTeam(st))
}

fn create_team_from(app: &mut JarvisApp, st: &NewTeamState) -> anyhow::Result<String> {
    let team = Team {
        id: new_id(),
        name: st.name.trim().to_string(),
        description: st.description.clone(),
        project_path: st.project.trim().to_string(),
        permission_mode: st.permission_mode,
        isolate_plugins: false,
        created_at: now_ms(),
    };
    let mut lead = Member::new(&team.id, "lead", true);
    lead.provider = st.lead_provider;
    lead.model = st.lead_model.trim().to_string();
    lead.effort = st.lead_effort;
    lead.account_id = st.lead_account.clone();
    lead.prompt = st.lead_prompt.clone();
    let mut members = vec![lead];
    for (i, p) in st.members.iter().enumerate() {
        let (mut m, w) = p.to_member(&team.id, i as i64 + 1);
        if let Some(w) = w {
            app.toast_info(w);
        }
        // Map an account name from JSON to a local account, if one matches.
        if let Some(name) = &p.account {
            m.account_id = app.snap.accounts.iter().find(|a| &a.name == name && a.provider == m.provider).map(|a| a.id.clone());
        }
        if m.name.eq_ignore_ascii_case("lead") {
            m.name = format!("{}-member", m.name);
        }
        members.push(m);
    }
    app.store.create_team(&team, &members)?;
    app.store.touch_project(&team.project_path)?;
    if st.source == Source::Kit {
        app.store.set_meta("agent_kit_path", &st.kit_path)?;
    }
    Ok(team.id)
}

// ---------------- launch / relaunch ----------------

fn launch(app: &mut JarvisApp, ctx: &egui::Context, team_id: String, mut brief: String, problems: Vec<String>) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let name = app.snap.team(&team_id).map(|t| t.team().name.clone()).unwrap_or_default();
    let mut go = false;
    let mut cancel = false;
    let mut fix_team = false;
    let (_, close) = modal(ctx, "launch", 560.0, |ui| {
        ui.label(heading(format!("Starta {name}")));
        if !problems.is_empty() {
            ui.add_space(6.0);
            egui::Frame::new().fill(theme::mix(pal().raised, pal().red, 0.08)).stroke(Stroke::new(1.0, theme::alpha(pal().red, 0.4))).corner_radius(egui::CornerRadius::same(theme::R_SM)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                ui.label(RichText::new(words.text("Fix these issues before starting.")).strong().color(pal().red));
                for p in &problems {
                    ui.label(format!("• {p}"));
                }
                ui.horizontal(|ui| {
                    if ui.add(secondary(words.text("Open team settings"))).clicked() {
                        fix_team = true;
                    }
                    if ui.add(secondary(words.text("Open providers"))).clicked() {
                        app.go(Route::Settings(crate::app::SettingsTab::Providers));
                        cancel = true;
                    }
                });
            });
        }
        field(ui, "Uppdrag till leaden (valfritt, du kan också skriva i chatten sen)");
        let resp = ui.add(egui::TextEdit::multiline(&mut brief).desired_rows(5).desired_width(f32::INFINITY).hint_text("Vad ska teamet åstadkomma? Vem ska prata med vem? Vad vill du bli tillfrågad om?"));
        crate::text_menu::attach(resp, &mut brief);
        let (ok, c) = footer_why(ui, words, &format!("\u{E3D0}  {}", words.text("Start team")), problems.is_empty(), words.text("Fix these issues before starting."));
        go = ok;
        cancel |= c;
    });
    if fix_team {
        if let Some(t) = app.snap.team(&team_id) {
            return Some(Dialog::EditTeam(t.team().clone()));
        }
    }
    if cancel || close {
        return None;
    }
    if go {
        let opts = LaunchOptions { brief: Some(brief.clone()).filter(|b| !b.trim().is_empty()), ..Default::default() };
        if app.launch(&team_id, opts) {
            app.go(Route::Team(team_id));
            return None;
        }
        let problems = app.sup.preflight(&team_id).unwrap_or_default();
        return Some(Dialog::Launch { team_id, brief, problems });
    }
    Some(Dialog::Launch { team_id, brief, problems })
}

fn relaunch(app: &mut JarvisApp, ctx: &egui::Context, mut st: RelaunchState) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let accounts = app.snap.accounts.clone();
    let mut go = false;
    let mut cancel = false;
    let (_, close) = modal(ctx, "relaunch", 560.0, |ui| {
        ui.label(heading(if st.was_launched { "Starta om teamet" } else { "Starta med annan lead" }));
        ui.label(small("Välj leadens motor och modell. Medlemmarna behåller sina inställningar."));
        ui.add_space(6.0);
        field(ui, "Motor");
        if provider_picker(ui, &mut st.provider) {
            st.model = st.provider.default_model().to_string();
            st.account = None;
        }
        let p = st.provider;
        field(ui, "Modell");
        model_picker(ui, "rl", p, &mut st.model);
        field(ui, "Noggrannhet");
        effort_picker(ui, &mut st.effort);
        field(ui, "Konto");
        account_picker(ui, "rl", &accounts, p, &mut st.account);
        ui.add_space(6.0);
        ui.checkbox(&mut st.fresh, words.text("Start new conversations for all agents"));
        ui.label(small(words.text("Otherwise, agents resume their conversations. Changing the lead’s provider or model starts a new conversation for the lead.")));
        let action = if st.was_launched {
            format!("\u{E036}  {}", words.text("Restart"))
        } else {
            format!("\u{E3D0}  {}", words.text("Start"))
        };
        let (ok, c) = footer_why(ui, words, &action, !st.model.trim().is_empty(), words.text("Select a model first."));
        go = ok;
        cancel = c;
    });
    if cancel || close {
        return None;
    }
    if go {
        let lead = app.snap.team(&st.team_id).and_then(|t| t.lead().cloned());
        let changed = lead.map(|l| l.provider != st.provider || l.model.trim() != st.model.trim() || l.effort != st.effort || l.account_id != st.account).unwrap_or(true);
        let opts = LaunchOptions {
            lead: changed.then(|| LeadOverride { provider: st.provider, model: st.model.clone(), effort: st.effort, account_id: st.account.clone() }),
            fresh_sessions: st.fresh,
            brief: None,
        };
        if app.check_stopping(&st.team_id) { return Some(Dialog::Relaunch(st)); }
        let r = app.sup.relaunch(&st.team_id, opts);
        match r {
            Ok(rep) => {
                app.toast(if st.was_launched { "Teamet startades om" } else { "Teamet är igång" });
                for w in rep.warnings {
                    app.toast_info(w);
                }
                app.dirty = true;
                return None;
            }
            Err(e) => {
                app.toast_err(format!("{e:#}"));
                app.dirty = true;
            }
        }
    }
    Some(Dialog::Relaunch(st))
}

// ---------------- members ----------------

fn edit_member(app: &mut JarvisApp, ctx: &egui::Context, mut d: MemberDraft) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let direct = d.member.team_id == jarvis_core::assistant::ID;
    let accounts = app.snap.accounts.clone();
    let launched = app.sup.is_launched(&d.member.team_id);
    let mut save = false;
    let mut cancel = false;
    let mut delete = false;
    let (_, close) = modal(ctx, "member", 620.0, |ui| {
        ui.label(heading(if d.is_new { "Ny medlem".to_string() } else { format!("Redigera {}", d.member.name) }));
        if direct {
            ui.label(small("Huvudchatten är din egen konversation med Anton. Här väljer du hur han ska arbeta."));
        } else if launched {
            ui.label(small("Teamet kör. Ändringar gäller från agentens nästa tur — ingen omstart behövs."));
        }
        egui::Grid::new("member-grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
            ui.label(RichText::new("Namn").color(pal().ink2));
            if direct {
                ui.label(RichText::new("Anton").strong());
            } else if d.member.is_lead {
                ui.label(RichText::new("lead").strong()).on_hover_text("Leaden heter alltid lead, så att agenterna hittar den.");
            } else {
                let resp = ui.add(egui::TextEdit::singleline(&mut d.member.name).desired_width(260.0));
                crate::text_menu::attach(resp, &mut d.member.name);
            }
            ui.end_row();
            ui.label(RichText::new("Motor").color(pal().ink2));
            if provider_picker(ui, &mut d.member.provider) {
                d.member.model = d.member.provider.default_model().to_string();
                d.member.account_id = None;
            }
            ui.end_row();
            ui.label(RichText::new("Modell").color(pal().ink2));
            let p = d.member.provider;
            model_picker(ui, "m", p, &mut d.member.model);
            ui.end_row();
            ui.label(RichText::new("Noggrannhet").color(pal().ink2));
            effort_picker(ui, &mut d.member.effort);
            ui.end_row();
            ui.label(RichText::new("Konto").color(pal().ink2));
            account_picker(ui, "m", &accounts, p, &mut d.member.account_id);
            ui.end_row();
            if !direct {
                ui.label(RichText::new("Arbetskopia").color(pal().ink2));
                ui.checkbox(&mut d.member.worktree, "Egen arbetskopia av projektet (egen gren, krockar inte med de andra)");
                ui.end_row();
            }
        });
        field(ui, if direct { "Egna instruktioner till Anton" } else { "Roll och instruktioner" });
        let hint = if direct { "Vad vill du att Anton ska tänka på när han fattar beslut?" } else { "Beskriv kort vad agenten ansvarar för." };
        let resp = ui.add(egui::TextEdit::multiline(&mut d.member.prompt).desired_rows(9).desired_width(f32::INFINITY).hint_text(hint));
        crate::text_menu::attach(resp, &mut d.member.prompt);
        let can_save = !d.member.name.trim().is_empty() && !d.member.model.trim().is_empty();
        let why = if d.member.name.trim().is_empty() { words.text("Enter a name.") } else { words.text("Select a model first.") };
        let (ok, c) = footer_with_why(ui, words, if d.is_new { words.text("Add") } else { words.text("Save") }, can_save, why, |ui| {
            if !direct && !d.is_new && !d.member.is_lead && ui.add(ghost(&format!("\u{E4A6} {}", words.text("Remove member")))).clicked() {
                delete = true;
            }
        });
        save = ok;
        cancel = c;
    });
    if delete {
        return Some(Dialog::Confirm {
            title: words.text("Remove {member}?").replace("{member}", &d.member.name),
            body: words.text("The agent leaves the team. Its messages stay in the chat.").into(),
            action: ConfirmAction::DeleteMember(d.member.id.clone()),
        });
    }
    if cancel || close {
        return None;
    }
    if save {
        if direct {
            let r = jarvis_core::assistant::configure(&mut app.store, &d.member);
            if app.act(r).is_some() {
                app.toast("Antons inställningar har sparats");
                return None;
            }
            return Some(Dialog::EditMember(d));
        }
        let r = if d.is_new { app.store.add_member(&d.member) } else { app.store.update_member(&d.member) };
        match r {
            Ok(()) => {
                if !d.is_new && d.provider_before != d.member.provider {
                    // A new runtime cannot resume the old conversation.
                    let _ = app.store.update_runtime(&d.member.id, |r| r.session_id = None);
                }
                app.toast(if d.is_new { "Medlemmen är tillagd" } else { words.text("Saved") });
                app.dirty = true;
                return None;
            }
            Err(e) => app.toast_err(format!("{e:#}")),
        }
    }
    Some(Dialog::EditMember(d))
}

fn members_json(app: &mut JarvisApp, ctx: &egui::Context, team_id: String, mut text: String, mut error: Option<String>) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let mut apply = false;
    let mut cancel = false;
    let mut copy = false;
    let mut import = false;
    let (_, close) = modal(ctx, "members-json", 720.0, |ui| {
        ui.label(heading(words.text("Members as JSON")));
        ui.label(small(words.text("Agent Teams AI fields include {fields}. Check for private instructions before sharing.")
            .replace("{fields}", "name, role, workflow, model, effort, providerId")));
        egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.55).show(ui, |ui| {
            let resp = ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_rows(18).desired_width(f32::INFINITY));
            if crate::text_menu::attach(resp, &mut text).changed() {
                error = portable::parse_members_json(&text).err().map(|e| format!("{e:#}"));
            }
        });
        if let Some(e) = &error {
            ui.colored_label(pal().red, e);
        } else {
            ui.colored_label(pal().green, format!("\u{E182} {}", words.text("Valid JSON")));
        }
        ui.horizontal_wrapped(|ui| {
            if ui.add(secondary(&format!("\u{E196} {}", words.text("Copy")))).clicked() {
                copy = true;
            }
            if ui.add(secondary(&format!("\u{E256} {}", words.text("Load from file…")))).clicked() {
                import = true;
            }
            if ui.add(secondary(&format!("\u{E248} {}", words.text("Save to file…")))).clicked() {
                if let Some(p) = rfd::FileDialog::new().set_file_name("members.json").save_file() {
                    if let Err(e) = std::fs::write(p, &text) {
                        app.toast_err(format!("{} {e}", words.text("Could not save the JSON file.")));
                    }
                }
            }
        });
        ui.colored_label(pal().ochre, words.text("This replaces every member except the lead with the list above. You cannot undo this."));
        let (ok, c) = footer_danger(ui, words, words.text("Replace members"), error.is_none());
        apply = ok;
        cancel = c;
    });
    if copy {
        ctx.copy_text(text.clone());
        app.toast(words.text("Copied"));
    }
    if import {
        if let Some(p) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file() {
            match std::fs::read_to_string(p) {
                Ok(t) => {
                    error = portable::parse_members_json(&t).err().map(|e| format!("{e:#}"));
                    text = t;
                }
                Err(e) => error = Some(format!("{} {e}", words.text("Could not read the JSON file."))),
            }
        }
    }
    if cancel || close {
        return None;
    }
    if apply {
        match portable::parse_members_json(&text).and_then(|m| app.store.replace_members(&team_id, &m)) {
            Ok(w) => {
                app.toast(words.text("Members updated."));
                for x in w {
                    app.toast_info(x);
                }
                app.dirty = true;
                return None;
            }
            Err(e) => error = Some(format!("{e:#}")),
        }
    }
    Some(Dialog::MembersJson { team_id, text, error })
}

// ---------------- team settings ----------------

fn edit_team(app: &mut JarvisApp, ctx: &egui::Context, mut t: Team) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let mut save = false;
    let mut cancel = false;
    let (_, close) = modal(ctx, "edit-team", 600.0, |ui| {
        ui.label(heading("Teaminställningar"));
        egui::Grid::new("team-grid").num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
            ui.label(RichText::new("Namn").color(pal().ink2));
            let resp = ui.add(egui::TextEdit::singleline(&mut t.name).desired_width(300.0));
            crate::text_menu::attach(resp, &mut t.name);
            ui.end_row();
            ui.label(RichText::new("Beskrivning").color(pal().ink2));
            let resp = ui.add(egui::TextEdit::singleline(&mut t.description).desired_width(300.0));
            crate::text_menu::attach(resp, &mut t.description);
            ui.end_row();
            ui.label(RichText::new("Projektmapp").color(pal().ink2));
            ui.horizontal(|ui| {
                let resp = ui.add(egui::TextEdit::singleline(&mut t.project_path).desired_width(300.0));
                crate::text_menu::attach(resp, &mut t.project_path);
                if ui.add(secondary("Välj…")).clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        t.project_path = p.display().to_string();
                    }
                }
            });
            ui.end_row();
            ui.label(RichText::new("Behörighet").color(pal().ink2));
            ui.vertical(|ui| {
                for m in PermissionMode::ALL {
                    ui.radio_value(&mut t.permission_mode, m, m.label());
                }
                ui.label(small(t.permission_mode.help()));
                ui.label(small("Codex kan inte fråga i bakgrundsläge: med \"Fråga mig\" kör Codex i en sandlåda som bara får skriva i projektet."));
            });
            ui.end_row();
            // Saved right away: GitHub watch and the planning rhythm.
            let mut w = jarvis_core::github::Watch::load(&app.store, &t.id);
            let before = w;
            ui.label(RichText::new("GitHub").color(pal().ink2));
            ui.vertical(|ui| {
                ui.checkbox(&mut w.on, "Bevaka issues och pull requests");
                ui.label(small("Anton kollar repot i projektmappen var 5:e minut och skickar nya issues och PRs till issue-fixer (eller leaden) så de löses."));
            });
            ui.end_row();
            ui.label(RichText::new("Plan").color(pal().ink2));
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("plan-hours")
                        .selected_text(if w.plan_hours == 0 { "Aldrig".to_string() } else { format!("Var {}:e timme", w.plan_hours) })
                        .show_ui(ui, |ui| {
                            for h in [0u32, 2, 4, 6, 12, 24] {
                                let label = if h == 0 { "Aldrig".to_string() } else { format!("Var {h}:e timme") };
                                ui.selectable_value(&mut w.plan_hours, h, label);
                            }
                        });
                    if ui.add(secondary("Gör en plan nu")).clicked() {
                        let r = app.store.set_meta(&jarvis_core::github::plan_key(&t.id), "0");
                        app.act(r);
                        app.toast(if app.sup.is_launched(&t.id) { "Leaden gör en plan nu" } else { "Leaden gör en plan när teamet startar" });
                    }
                });
                ui.label(small("Leaden går igenom issues, PRs, tavlan och vad som ändrats sen senaste release, och skickar dig: Nu, Behöver fixas, Redo att släppa."));
            });
            ui.end_row();
            if w != before {
                let r = w.save(&app.store, &t.id);
                app.act(r);
            }
        });
        let (ok, c) = footer(ui, words, words.text("Save"), !t.name.trim().is_empty());
        save = ok;
        cancel = c;
    });
    if cancel || close {
        return None;
    }
    if save {
        match app.store.update_team(&t) {
            Ok(()) => {
                let _ = app.store.touch_project(&t.project_path);
                app.toast(words.text("Saved"));
                app.dirty = true;
                return None;
            }
            Err(e) => app.toast_err(format!("{e:#}")),
        }
    }
    Some(Dialog::EditTeam(t))
}

fn save_template(app: &mut JarvisApp, ctx: &egui::Context, team_id: String, mut name: String, mut description: String) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let mut save = false;
    let mut cancel = false;
    let (_, close) = modal(ctx, "save-template", 480.0, |ui| {
        ui.label(heading(words.text("Save as template")));
        ui.label(small(words.text("The template includes roles, models and instructions. Tasks and chat stay with the team.")));
        field(ui, words.text("Name"));
        let resp = ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
        crate::text_menu::attach(resp, &mut name);
        field(ui, words.text("Description"));
        let resp = ui.add(egui::TextEdit::singleline(&mut description).desired_width(f32::INFINITY));
        crate::text_menu::attach(resp, &mut description);
        let (ok, c) = footer_why(ui, words, words.text("Save template"), !name.trim().is_empty(), words.text("Enter a name."));
        save = ok;
        cancel = c;
    });
    if cancel || close {
        return None;
    }
    if save {
        if let Some(tv) = app.snap.team(&team_id).cloned() {
            let t = Template {
                id: new_id(),
                name: name.clone(),
                description: description.clone(),
                builtin: false,
                lead_prompt: tv.lead().map(|l| l.prompt.clone()).unwrap_or_default(),
                members: tv.members.iter().filter(|m| !m.is_lead).map(|m| PortableMember::from_member(m, None)).collect(),
            };
            if app.act(app.store.save_template(&t)).is_some() {
                app.toast(words.text("Template saved."));
                return None;
            }
        }
    }
    Some(Dialog::SaveTemplate { team_id, name, description })
}

// ---------------- tasks ----------------

fn task(app: &mut JarvisApp, ctx: &egui::Context, mut d: TaskDraft) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let members: Vec<String> = app.snap.team(&d.task.team_id).map(|t| t.members.iter().map(|m| m.name.clone()).collect()).unwrap_or_default();
    let comments = if d.is_new { vec![] } else { app.store.comments(&d.task.id).unwrap_or_default() };
    let mut save = false;
    let mut cancel = false;
    let mut delete = false;
    let mut add_comment = false;
    let (_, close) = modal(ctx, "task", 620.0, |ui| {
        ui.label(heading(if d.is_new { "Ny uppgift".to_string() } else { format!("Uppgift #{}", d.task.number) }));
        field(ui, "Titel");
        let resp = ui.add(egui::TextEdit::singleline(&mut d.task.title).desired_width(f32::INFINITY).hint_text("Vad ska göras?"));
        crate::text_menu::attach(resp, &mut d.task.title);
        field(ui, "Beskrivning");
        let resp = ui.add(egui::TextEdit::multiline(&mut d.task.description).desired_rows(5).desired_width(f32::INFINITY).hint_text("Klart när…"));
        crate::text_menu::attach(resp, &mut d.task.description);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Status").color(pal().ink2));
            let options: Vec<(TaskStatus, &str)> = TaskStatus::ALL.iter().map(|s| (*s, s.label())).collect();
            crate::prefs_ui::segmented(ui, &mut d.task.status, &options);
        });
        ui.horizontal(|ui| {
            let owner = ui.label(RichText::new("Ägare").color(pal().ink2));
            egui::ComboBox::from_id_salt("task-owner").selected_text(d.task.assignee.clone().unwrap_or_else(|| "Ingen".into())).show_ui(ui, |ui| {
                ui.selectable_value(&mut d.task.assignee, None, "Ingen");
                for m in &members {
                    ui.selectable_value(&mut d.task.assignee, Some(m.clone()), m);
                }
            }).response.labelled_by(owner.id);
            if d.is_new {
                ui.label(small("Ägaren får ett meddelande om uppgiften."));
            }
        });
        if !d.is_new {
            ui.add_space(6.0);
            ui.label(theme::title(format!("Kommentarer ({})", comments.len())));
            egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                for c in &comments {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&c.author).strong().color(name_color(&c.author)));
                        ui.label(small(theme::ago(c.created_at)));
                        ui.label(&c.text);
                    });
                }
            });
            ui.horizontal(|ui| {
                let resp = ui.add(egui::TextEdit::singleline(&mut d.comment).desired_width(440.0).hint_text("Skriv en kommentar…"));
                crate::text_menu::attach(resp, &mut d.comment);
                if ui.add_enabled(!d.comment.trim().is_empty(), secondary("Kommentera")).clicked() {
                    add_comment = true;
                }
            });
            ui.label(small(format!("Skapad av {} · uppdaterad {}", d.task.created_by, theme::ago(d.task.updated_at))));
        }
        let is_new = d.is_new;
        let (ok, c) = footer_with_why(
            ui,
            words,
            if is_new { words.text("Create") } else { words.text("Save") },
            !d.task.title.trim().is_empty(),
            words.text("Enter a title first."),
            |ui| {
                if !is_new && ui.add(egui::Button::new(RichText::new(format!("\u{E4A6} {}", words.text("Delete task"))).color(pal().red)).frame(false)).clicked() {
                    delete = true;
                }
            },
        );
        save = ok;
        cancel = c;
    });
    if add_comment {
        if app.act(app.store.add_comment(&d.task.id, USER, &d.comment)).is_some() {
            d.comment.clear();
        }
    }
    if delete {
        return Some(Dialog::Confirm {
            title: words.text("Delete task #{number}?").replace("{number}", &d.task.number.to_string()),
            body: words.text("This deletes the task and all its comments.").into(),
            action: ConfirmAction::DeleteTask(d.task.id.clone()),
        });
    }
    if cancel || close {
        return None;
    }
    if save {
        if d.is_new {
            app.create_task(&d.task.team_id.clone(), &d.task.title.clone(), &d.task.description.clone(), d.task.assignee.clone());
            if d.task.status != TaskStatus::Todo {
                if let Ok(t) = app.store.tasks(&d.task.team_id) {
                    if let Some(last) = t.last() {
                        let _ = app.store.set_task_status(&last.id, d.task.status);
                    }
                }
            }
            return None;
        }
        if app.act(app.store.update_task(&d.task)).is_some() {
            app.toast(words.text("Saved"));
            return None;
        }
    }
    Some(Dialog::Task(d))
}

// ---------------- confirm / diagnostics ----------------

fn confirm(app: &mut JarvisApp, ctx: &egui::Context, title: String, body: String, action: ConfirmAction) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let button = match &action {
        ConfirmAction::DeleteTeam(_) => words.text("Delete team"),
        ConfirmAction::DeleteMember(_) => words.text("Remove member"),
        ConfirmAction::DeleteTask(_) => words.text("Delete task"),
        ConfirmAction::DeleteAccount(_) => words.text("Remove account"),
        ConfirmAction::DeleteKey(_) => words.text("Remove key"),
        ConfirmAction::DeleteTemplate(_) => words.text("Delete template"),
        ConfirmAction::ClearLogs(_) => words.text("Clear log"),
    };
    let mut yes = false;
    let mut no = false;
    let (_, close) = modal(ctx, "confirm", 440.0, |ui| {
        ui.label(heading(&title));
        ui.label(&body);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(danger(button)).clicked() {
                    yes = true;
                }
                if ui.add(secondary(words.text("Cancel"))).clicked() {
                    no = true;
                }
            });
        });
    });
    if yes {
        app.confirm(action);
        return None;
    }
    if no || close {
        return None;
    }
    Some(Dialog::Confirm { title, body, action })
}

pub fn diagnostics_text(app: &JarvisApp, team_id: &str) -> String {
    let Some(tv) = app.snap.team(team_id) else { return String::new() };
    let mut out = format!("Anton {} diagnostik för team {}\n", env!("CARGO_PKG_VERSION"), tv.team().name);
    out.push_str(&format!(
        "Projekt: {}\nIgång: {}\nBehörighet: {}\n\nKort läge:\n",
        tv.team().project_path,
        if tv.launched { "ja" } else { "nej" },
        tv.team().permission_mode.label(),
    ));
    // One readable line per agent first; the raw details for bug reports follow.
    let price_kind = |p: Provider| if p == Provider::OpenCode { "Kostnad (betalas per användning)" } else { "API-värde (ingår i abonnemang)" };
    for m in &tv.members {
        let rt = tv.rt(&m.id);
        let what = if let Some(e) = rt.last_error.as_deref().filter(|_| rt.status == jarvis_core::model::RunStatus::Error) { format!("fel: {}", jarvis_core::supervisor::humanize_error(e)) } else { rt.status.label().to_lowercase() };
        out.push_str(&format!("  {} {}: {} · {} turer · {} ${:.2}\n", if rt.status == jarvis_core::model::RunStatus::Error { "\u{E4F6}" } else { "·" }, m.name, what, rt.turns, price_kind(m.provider), rt.cost_usd));
    }
    out.push_str("\nDetaljer:\n");
    for m in &tv.members {
        let rt = tv.rt(&m.id);
        let cli = jarvis_core::providers::resolve_cli(jarvis_core::providers::binary_name(m.provider));
        out.push_str(&format!(
            "[{}]{}\n  motor: {} ({})\n  modell: {} · tankenivå: {}\n  konto: {}\n  läge: {} · process: {}\n  konversation: {}\n  turer: {} · tokens in/ut: {}/{} · {}: ${:.4}\n  i kö: {}\n  senaste fel: {}\n\n",
            m.name,
            if m.is_lead { " lead" } else { "" },
            m.provider.label(),
            cli.map(|c| c.program.display().to_string()).unwrap_or_else(|| "HITTAS INTE".into()),
            m.model,
            m.effort.label(),
            app.snap.account(&m.account_id).map(|a| a.name.clone()).unwrap_or_else(|| "Standard".into()),
            rt.status.label(),
            rt.pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
            rt.session_id.clone().unwrap_or_else(|| "-".into()),
            rt.turns,
            rt.input_tokens,
            rt.output_tokens,
            price_kind(m.provider),
            rt.cost_usd,
            tv.inbox.get(&m.id).copied().unwrap_or(0),
            rt.last_error.clone().unwrap_or_else(|| "-".into()),
        ));
    }
    out.push_str("Senaste fel i loggen:\n");
    for l in tv.logs.iter().rev().filter(|l| matches!(l.kind, LogKind::Error | LogKind::Stderr)).take(15) {
        out.push_str(&format!("  {} {} {}\n", theme::clock(l.created_at), l.member, jarvis_core::supervisor::one_line(&l.text, 200)));
    }
    out
}

/// F1: searchable plain-Swedish help and every keyboard shortcut Anton listens to.
fn shortcuts(ctx: &egui::Context) -> Option<Dialog> {
    let topics: [(&str, &str); 6] = [
        ("Hur funkar Anton?", "Skriv vad du vill få gjort på startsidan. Anton skapar uppgifter, sätter ett team på dem och hör av sig i Behöver dig när något kräver ditt OK."),
        ("Godkännanden", "När en agent vill göra något som kräver ditt OK hamnar det i Behöver dig. Tryck Tillåt eller Neka — eller Ctrl+Enter / Ctrl+Backsteg."),
        ("Stoppa eller försök igen", "Klicka Stoppa för att avbryta pågående arbete (inget raderas). Om en agent stannar visas Försök igen direkt i statusraden."),
        ("Kartan", "En liten prick är ett meddelande på väg, en ring som går runt betyder att agenten jobbar och siffran är meddelanden i kö."),
        ("Abonnemang & gränser", "Claude, ChatGPT och Gemini ingår i dina abonnemang. I Inställningar › Budget styr du när Anton växlar ner till lättare modeller."),
        ("Mobilappen", "I Inställningar › Kopplingar › Mobilappen kan du öppna samma chatt och godkännanden på mobilen."),
    ];
    let rows: [(&str, &str); 12] = [
        ("Ctrl+N", "Skriv till Anton"),
        ("Ctrl+K", "Sök i samtal och meddelanden"),
        ("Ctrl+H", "Till startsidan"),
        ("Ctrl+1 … 9", "Öppna team 1 till 9"),
        ("Alt+1 … 5", "Byt vy i teamet: Samtal, Uppgifter, Agenter, Karta, Logg"),
        ("Ctrl+Enter", "Tillåt det översta (eller den markerade raden i Behöver dig)"),
        ("Ctrl+Backsteg", "Neka det översta (eller det andra valet på raden)"),
        ("J / K", "Nästa / föregående rad i Behöver dig"),
        ("Enter", "Skicka"),
        ("Shift+Enter", "Ny rad"),
        ("Esc", "Stäng en dialog"),
        ("F1", "Den här hjälpen"),
    ];
    let q_id = egui::Id::unique("help-search");
    let mut query = ctx.data(|d| d.get_temp::<String>(q_id).unwrap_or_default());
    let mut done = false;
    let (_, close) = modal(ctx, "keys", 640.0, |ui| {
        ui.label(heading("Hjälp & kortkommandon"));
        ui.add_space(S2);
        let resp = ui.add(egui::TextEdit::singleline(&mut query).desired_width(f32::INFINITY).hint_text("Sök i hjälp och kortkommandon…"));
        crate::text_menu::attach(resp, &mut query);
        ui.add_space(S3);
        let q = query.trim().to_lowercase();
        let matched_topics: Vec<_> = topics
            .iter()
            .filter(|(t, b)| q.is_empty() || t.to_lowercase().contains(&q) || b.to_lowercase().contains(&q))
            .collect();
        let matched_rows: Vec<_> = rows
            .iter()
            .filter(|(k, w)| q.is_empty() || k.to_lowercase().contains(&q) || w.to_lowercase().contains(&q))
            .collect();
        egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.64).show(ui, |ui| {
            if matched_topics.is_empty() && matched_rows.is_empty() {
                ui.label(RichText::new("Inga träffar. Prova ett annat ord, t.ex. \"stoppa\", \"mobil\" eller \"Ctrl\".").size(14.0).color(pal().ink2));
                return;
            }
            if !matched_topics.is_empty() {
                ui.label(theme::title("Snabbhjälp"));
                ui.add_space(S1);
                for (title, body) in matched_topics {
                    ui.label(RichText::new(*title).font(medium(14.0)).color(pal().ink));
                    ui.label(RichText::new(*body).size(12.0).color(pal().ink2));
                    ui.add_space(6.0);
                }
            }
            if !matched_rows.is_empty() {
                ui.add_space(S1);
                ui.separator();
                ui.add_space(S1);
                ui.label(theme::title("Kortkommandon"));
                ui.add_space(S1);
                egui::Grid::new("keys-grid").num_columns(2).spacing([18.0, 6.0]).show(ui, |ui| {
                    for (k, what) in matched_rows {
                        ui.label(RichText::new(*k).font(medium(14.0)).color(pal().ink));
                        ui.label(RichText::new(*what).size(14.0).color(pal().ink2));
                        ui.end_row();
                    }
                });
            }
        });
        ui.add_space(S3);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(primary("Stäng")).clicked() {
                done = true;
            }
        });
    });
    if done || close {
        ctx.data_mut(|d| d.remove::<String>(q_id));
        None
    } else {
        ctx.data_mut(|d| d.insert_temp(q_id, query));
        Some(Dialog::Shortcuts)
    }
}

fn diagnostics(app: &mut JarvisApp, ctx: &egui::Context, team_id: String) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let text = diagnostics_text(app, &team_id);
    let tv = app.snap.team(&team_id).cloned();
    let mut done = false;
    let mut copy = false;
    let (_, close) = modal(ctx, "diag", 720.0, |ui| {
        ui.label(heading(words.text("Diagnostics")));
        ui.colored_label(pal().ochre, words.text("Review the report before sharing. It includes local paths, session IDs and recent errors."));
        ui.add_space(S2);
        egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.68).show(ui, |ui| {
            if let Some(tv) = &tv {
                egui::Frame::new()
                    .fill(pal().sunken)
                    .corner_radius(egui::CornerRadius::same(R_MD))
                    .inner_margin(egui::Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&tv.team().name).font(medium(14.0)).color(pal().ink));
                            ui.label(small("·"));
                            ui.label(small(if tv.launched { "Igång" } else { "Avstängt" }));
                            ui.label(small("·"));
                            ui.label(small(tv.team().permission_mode.label()));
                        });
                        if !tv.team().project_path.is_empty() {
                            ui.label(small(&tv.team().project_path));
                        }
                    });
                ui.add_space(S2);
                ui.label(theme::title(format!("Agenter ({})", tv.members.len())));
                ui.add_space(S1);
                for m in &tv.members {
                    let rt = tv.rt(&m.id);
                    let status = if tv.launched { rt.status } else { RunStatus::Offline };
                    let queued = tv.inbox.get(&m.id).copied().unwrap_or(0);
                    let spend = if m.provider == Provider::OpenCode {
                        format!("Kostnad (per användning): ${:.2}", rt.cost_usd)
                    } else {
                        "Ingår i abonnemang".to_string()
                    };
                    egui::Frame::new()
                        .fill(pal().raised)
                        .stroke(Stroke::new(1.0, pal().rule))
                        .corner_radius(egui::CornerRadius::same(R_MD))
                        .inner_margin(egui::Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 16.0), egui::Sense::hover());
                                ui.painter().circle_filled(r.center(), 3.5, status_color(status));
                                ui.label(RichText::new(&m.name).font(medium(14.0)).color(pal().ink));
                                ui.label(RichText::new(status.label()).size(12.0).color(if status == RunStatus::Error { pal().red } else { pal().ink2 }));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(small(format!("{} · {}", m.provider.label(), friendly_model(&m.model))));
                                });
                            });
                            ui.label(small(format!(
                                "{} turer · {} tokens · {}{}",
                                rt.turns,
                                theme::tokens(rt.input_tokens + rt.output_tokens),
                                spend,
                                if queued > 0 { format!(" · {queued} i kö") } else { String::new() }
                            )));
                            if status == RunStatus::Error {
                                if let Some(err) = rt.last_error.as_deref().filter(|e| !e.trim().is_empty()) {
                                    ui.label(RichText::new(jarvis_core::supervisor::humanize_error(err)).size(12.0).color(pal().red));
                                }
                            }
                        });
                    ui.add_space(S1);
                }
                ui.add_space(S2);
            }
            egui::CollapsingHeader::new(RichText::new(words.text("Technical report")).size(14.0).color(pal().ink2)).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(&text).monospace().size(12.0)).selectable(true));
            });
        });
        ui.add_space(S2);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(primary(words.text("Close"))).clicked() {
                    done = true;
                }
                if ui.add(secondary(&format!("\u{E196} {}", words.text("Copy report")))).clicked() {
                    copy = true;
                }
            });
        });
    });
    if copy {
        ctx.copy_text(text);
        app.toast(words.text("Report copied."));
    }
    if done || close {
        return None;
    }
    Some(Dialog::Diagnostics { team_id })
}

#[cfg(test)]
mod task_creation_tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};
    use jarvis_core::supervisor::Supervisor;
    use std::sync::Arc;

    const TEAM: &str = "board-fixture";

    fn draft(dir: &std::path::Path, triggers: &str) -> Harness<'static, JarvisApp> {
        let db = dir.join("jarvis.db");
        let resolver = Arc::new(|_| Some(jarvis_core::providers::CliCommand {
            program: "never-run-fixture".into(), prefix_args: vec![],
        }));
        let sup = Supervisor::new(db.clone(), dir.into(), "fixture".into(), resolver);
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.into(), sup).unwrap();
        app.prefs.ui_language = "en".into();
        let team = Team {
            id: TEAM.into(), name: TEAM.into(), description: String::new(),
            project_path: dir.display().to_string(), permission_mode: PermissionMode::Ask,
            isolate_plugins: false, created_at: now_ms(),
        };
        app.store.create_team(&team, &[Member::new(TEAM, "lead", true)]).unwrap();
        app.store.create_task(TEAM, "Existing", "", None, USER).unwrap();
        rusqlite::Connection::open(db).unwrap().execute_batch(triggers).unwrap();
        open_new_task(&mut app, TEAM);
        let Some(Dialog::Task(d)) = &mut app.dialog else { panic!("missing task editor") };
        d.task.title = "My draft".into();
        d.task.description = "Keep this text".into();
        d.task.status = TaskStatus::InProgress;
        Harness::builder()
            .with_size(egui::vec2(1100.0, 900.0))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app| show(app, ui.ctx()), app)
    }

    fn submit(h: &mut Harness<'static, JarvisApp>) {
        h.run_steps(16);
        h.get_by_label("Create").click();
        h.run_steps(6);
    }

    fn check_retry(h: &mut Harness<'static, JarvisApp>, dir: &std::path::Path, remove_triggers: &str) {
        let tasks = h.state().store.tasks(TEAM).unwrap();
        assert_eq!(tasks.len(), 1, "the failed draft must not be persisted");
        assert_eq!(tasks[0].status, TaskStatus::Todo, "existing work was moved");
        let Some(Dialog::Task(d)) = &h.state().dialog else { panic!("draft lost on error") };
        assert!(d.is_new);
        assert_eq!(d.task.title, "My draft");
        assert_eq!(d.task.description, "Keep this text");
        assert_eq!(d.task.status, TaskStatus::InProgress);
        rusqlite::Connection::open(dir.join("jarvis.db")).unwrap().execute_batch(remove_triggers).unwrap();
        submit(h);
        assert!(h.state().dialog.is_none());
        let tasks = h.state().store.tasks(TEAM).unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].status, TaskStatus::Todo);
        assert_eq!(tasks[1].title, "My draft");
        assert_eq!(tasks[1].status, TaskStatus::InProgress);
    }

    #[test]
    fn rejected_insert_does_not_move_previous_task_or_lose_the_draft() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = draft(dir.path(), "CREATE TRIGGER reject_insert BEFORE INSERT ON tasks
            BEGIN SELECT RAISE(ABORT, 'insert rejected'); END;");
        submit(&mut h);
        check_retry(&mut h, dir.path(), "DROP TRIGGER reject_insert;");
    }

    #[test]
    fn rejected_status_rolls_back_creation_and_allows_one_retry() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = draft(dir.path(), "CREATE TRIGGER reject_move BEFORE UPDATE OF status ON tasks
            WHEN NEW.status = 'in_progress' BEGIN SELECT RAISE(ABORT, 'move rejected'); END;
            CREATE TRIGGER reject_initial_status BEFORE INSERT ON tasks
            WHEN NEW.status = 'in_progress' BEGIN SELECT RAISE(ABORT, 'status rejected'); END;");
        submit(&mut h);
        check_retry(&mut h, dir.path(), "DROP TRIGGER reject_move; DROP TRIGGER reject_initial_status;");
    }

    #[test]
    fn another_insert_after_the_draft_never_receives_its_status() {
        let dir = tempfile::tempdir().unwrap();
        // Deterministically insert between the owner's INSERT and any later board read.
        let mut h = draft(dir.path(), "CREATE TRIGGER another_task AFTER INSERT ON tasks
            WHEN NEW.title = 'My draft' BEGIN
            INSERT INTO tasks(id, team_id, number, title, description, status, created_by, created_at, updated_at)
            VALUES('other', NEW.team_id, NEW.number + 1, 'Other', '', 'todo', 'lead', NEW.created_at, NEW.updated_at);
            END;");
        submit(&mut h);
        assert!(h.state().dialog.is_none());
        let tasks = h.state().store.tasks(TEAM).unwrap();
        assert_eq!(tasks.len(), 3);
        assert_eq!(tasks[0].status, TaskStatus::Todo);
        assert_eq!(tasks[1].title, "My draft");
        assert_eq!(tasks[1].status, TaskStatus::InProgress);
        assert_eq!(tasks[2].id, "other");
        assert_eq!(tasks[2].status, TaskStatus::Todo);
    }

    #[test]
    fn rejected_assignee_notification_rolls_back_the_draft_and_retries_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = draft(dir.path(), "CREATE TRIGGER reject_notification BEFORE INSERT ON inbox
            BEGIN SELECT RAISE(ABORT, 'notification rejected'); END;");
        // Only register a fixture team. The dialog harness never ticks the supervisor.
        h.state().sup.launch(TEAM, LaunchOptions::default()).unwrap();
        assert!(h.state().sup.is_launched(TEAM));
        let lead = h.state().store.lead(TEAM).unwrap();
        let Some(Dialog::Task(d)) = &mut h.state_mut().dialog else { panic!("missing editor") };
        d.task.assignee = Some(lead.name.clone());
        submit(&mut h);
        let Some(Dialog::Task(d)) = &h.state().dialog else { panic!("draft lost on inbox failure") };
        assert_eq!(d.task.assignee.as_deref(), Some(lead.name.as_str()));
        assert!(h.state().store.messages(TEAM, 10).unwrap().is_empty());
        assert!(h.state().store.pending_inbox(&lead.id).unwrap().is_empty());
        check_retry(&mut h, dir.path(), "DROP TRIGGER reject_notification;");
        let tasks = h.state().store.tasks(TEAM).unwrap();
        assert_eq!(tasks[1].assignee.as_deref(), Some(lead.name.as_str()));
        let messages = h.state().store.messages(TEAM, 10).unwrap();
        let inbox = h.state().store.pending_inbox(&lead.id).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(inbox.len(), 1);
        assert_eq!(messages[0].id, inbox[0].id);
        assert_eq!(messages[0].to, lead.name);
        assert!(messages[0].text.contains(&tasks[1].title));
    }
}
