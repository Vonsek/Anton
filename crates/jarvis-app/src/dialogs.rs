//! Every dialog looks the same: a title and a sentence about it, the contents, and the buttons at the
//! bottom right with the main action last. Only the contents scroll. Esc always leads out.

pub(crate) mod crop;
mod rights;
pub(crate) mod unsaved;

use crate::app::{ConfirmAction, Dialog, JarvisApp, Route};
use crate::language::{tr, tr_text, Words};
use crate::theme::{self, *};
use egui::{RichText, Stroke};
use jarvis_core::edits;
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
    /// What the dialog started from. Only fields that differ from this are saved.
    pub opened: Member,
    /// The owner used the account field, so the account is a choice and not where Anton moved it.
    pub account_picked: bool,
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
    /// What the dialog started from. Only fields that differ from this are saved.
    pub opened: Task,
    pub is_new: bool,
    pub comment: String,
    history: Box<CommentHistory>,
}

struct CommentReader {
    store: jarvis_core::store::Store,
    version: i64,
}

type CommentRead = anyhow::Result<(CommentReader, Option<Vec<TaskComment>>)>;

#[derive(Default)]
struct CommentHistory {
    reader: Option<CommentReader>,
    pending: Option<std::sync::mpsc::Receiver<CommentRead>>,
    next_check: Option<std::time::Instant>,
    result: Option<anyhow::Result<Vec<TaskComment>>>,
    page_end: Option<usize>,
    #[cfg(test)]
    reads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl CommentHistory {
    fn poll(&mut self, app: &JarvisApp, ctx: &egui::Context, task_id: &str) {
        use std::sync::mpsc::{self, TryRecvError};
        use std::time::{Duration, Instant};

        if let Some(pending) = &self.pending {
            match pending.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.result = Some(Err(anyhow::anyhow!("Comment reader stopped"))),
                Ok(Err(error)) => self.result = Some(Err(error)),
                Ok(Ok((reader, rows))) => {
                    self.reader = Some(reader);
                    if let Some(rows) = rows {
                        self.result = Some(Ok(rows));
                    }
                }
            }
            self.pending = None;
        }
        let now = Instant::now();
        if let Some(next) = self.next_check.filter(|next| *next > now) {
            ctx.request_repaint_after(next - now);
            return;
        }
        let interval = Duration::from_millis(500);
        self.next_check = Some(now + interval);
        ctx.request_repaint_after(interval);

        // Only one job owns the reader. Its data_version includes both UI and agent writes.
        let previous = self.reader.take();
        let path = app.store.path().to_owned();
        let id = task_id.to_owned();
        #[cfg(test)]
        let reads = self.reads.clone();
        let read = move || -> CommentRead {
            let mut reader = match previous {
                Some(reader) => reader,
                None => CommentReader {
                    store: jarvis_core::store::Store::open_reader(&path, Duration::from_millis(75))?,
                    version: 0,
                },
            };
            // Observe before reading so a concurrent commit invalidates the next check.
            let version = reader.store.data_version();
            if version != 0 && version == reader.version {
                return Ok((reader, None));
            }
            #[cfg(test)]
            reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let rows = reader.store.comments(&id)?;
            reader.version = version;
            Ok((reader, Some(rows)))
        };
        let (sender, receiver) = mpsc::channel();
        let repaint = ctx.clone();
        match app.sup.try_spawn_worker(std::thread::Builder::new(), move || {
            if sender.send(read()).is_ok() {
                repaint.request_repaint();
            }
        }) {
            Ok(()) => self.pending = Some(receiver),
            Err(error) => self.result = Some(Err(error.into())),
        }
    }
}

// ---------------- openers ----------------

#[cfg(test)]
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
        lead_model: OPUS.into(),
        lead_effort: Effort::High,
        lead_account: None,
        lead_prompt: String::new(),
        members: vec![],
        template_id: "builtin-dev".into(),
        kit_path: kit_path.clone(),
        kit_profile: String::new(),
        json_text: "[\n  {\"name\": \"developer\", \"workflow\": \"You implement tasks.\", \"providerId\": \"claude\", \"model\": \"claude-sonnet-5-6\"}\n]".into(),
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
    app.dialog = Some(Dialog::EditMember(MemberDraft { opened: m.clone(), member: m, is_new: true, account_picked: true }));
}

pub fn open_edit_member(app: &mut JarvisApp, m: &Member) {
    app.dialog = Some(Dialog::EditMember(MemberDraft { member: m.clone(), is_new: false, opened: m.clone(), account_picked: false }));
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
    let task = Task {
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
    };
    app.dialog = Some(Dialog::Task(TaskDraft {
        opened: task.clone(),
        task,
        is_new: true,
        comment: String::new(),
        history: Box::default(),
    }));
}

pub fn open_task(app: &mut JarvisApp, t: &Task) {
    app.dialog = Some(Dialog::Task(TaskDraft {
        task: t.clone(), opened: t.clone(), is_new: false, comment: String::new(),
        history: Box::default(),
    }));
}

// ---------------- widgets ----------------

pub fn friendly_model(id: &str) -> String {
    let name = match id.trim() {
        OPUS | "opus" => "Claude Opus 5.6 (mest noggrann)".into(),
        SONNET | "sonnet" => "Claude Sonnet 5.6 (balanserad)".into(),
        "claude-fable-5-2" => "Claude Fable 5.2".into(),
        "claude-opus-5-5" => "Claude Opus 5.5".into(),
        "claude-sonnet-5-5" => "Claude Sonnet 5.5".into(),
        "claude-haiku-5-5" | "claude-haiku-4-5" | "haiku" => "Claude Haiku (snabbast)".into(),
        "gpt-6.3-astra" => "GPT-6.3 Astra (mest noggrann)".into(),
        "gpt-6.3" => "GPT-6.3 (balanserad)".into(),
        "gpt-6.3-mini" => "GPT-6.3 Mini (snabbast)".into(),
        "deepseek/deepseek-flash" => "DeepSeek Flash (snabb)".into(),
        "opencode-go/deepseek-v4.1-flash" => "DeepSeek V4.1 Flash (OpenCode Go)".into(),
        "opencode-go/deepseek-v4-pro" | "deepseek/deepseek-v4-pro" => "DeepSeek (äldre val, körs med Flash)".into(),
        "opencode/deepseek-v4.1-flash-free" => "DeepSeek Flash (gratis)".into(),
        "openrouter/anthropic/claude-sonnet-5-6" => "Claude Sonnet 5.6 via OpenRouter".into(),
        "openrouter/anthropic/claude-sonnet-5-5" => "Claude Sonnet 5.5 via OpenRouter".into(),
        "gemini-4-neon-high" => "Gemini 4 Neon · hög".into(),
        "gemini-4-neon-medium" => "Gemini 4 Neon · normal".into(),
        "gemini-4-neon-xhigh" => "Gemini 4 Neon · max".into(),
        "gemini-4-neon-low" => "Gemini 4 Neon · lätt".into(),
        other if other.is_empty() => "Välj modell…".into(),
        other => other.to_string(),
    };
    crate::language::tr(&name).to_owned()
}

fn friendly_role(name: &str) -> String {
    let role = match name.to_ascii_lowercase().as_str() {
        "developer" => "Utvecklare",
        "senior-developer" => "Senior utvecklare",
        "senior-codex" => "Senior utvecklare (Codex)",
        "reviewer" => "Granskare",
        "reviewer-claude" => "Granskare (Claude)",
        "reviewer-codex" => "Granskare (Codex)",
        "qa" | "qa-engineer" | "tester" => "Testare",
        "helper" => "Hjälpare",
        "researcher" => "Utredare",
        "writer" => "Skribent",
        _ => return name.to_string(),
    };
    crate::language::tr(role).to_owned()
}

fn effort_short(e: Effort) -> Option<&'static str> {
    match e {
        Effort::Default => None,
        Effort::Low => Some(crate::language::tr("snabb")),
        Effort::Medium => Some("normal"),
        Effort::High | Effort::XHigh => Some(crate::language::tr("noggrann")),
        Effort::Max => Some("max"),
    }
}

pub fn provider_picker(ui: &mut egui::Ui, p: &mut Provider) -> bool {
    let before = *p;
    let opts: Vec<(Provider, &str)> = Provider::ALL.iter().map(|opt| (*opt, opt.label())).collect();
    crate::prefs_ui::segmented(ui, p, &opts);
    *p != before
}

fn model_picker(ui: &mut egui::Ui, id: &str, name: egui::Id, p: Provider, model: &mut String) {
    let suggested = p.suggested_models();
    let custom_id = egui::Id::unique(("model-custom", id));
    let is_known = suggested.iter().any(|s| *s == model.as_str());
    let mut custom = ui.data(|d| d.get_temp::<bool>(custom_id).unwrap_or(!is_known && !model.is_empty()));
    if !is_known && !model.is_empty() {
        custom = true;
    }
    let other = tr("Annan modell…");
    let selected_label = if custom { other.to_owned() } else { friendly_model(model) };
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt(("models", id)).selected_text(selected_label).width(300.0).show_ui(ui, |ui| {
            for s in suggested {
                if ui.selectable_label(!custom && model.as_str() == *s, friendly_model(s)).clicked() {
                    *model = (*s).to_string();
                    custom = false;
                }
            }
            ui.separator();
            if ui.selectable_label(custom, other).clicked() {
                custom = true;
            }
        }).response.labelled_by(name);
        if custom {
            let resp = ui.add(egui::TextEdit::singleline(model).desired_width(200.0)).labelled_by(name);
            crate::text_menu::attach(resp, &mut *model);
        }
    });
    ui.data_mut(|d| d.insert_temp(custom_id, custom));
}

fn effort_picker(ui: &mut egui::Ui, e: &mut Effort) {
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

fn account_picker(ui: &mut egui::Ui, id: &str, name: egui::Id, accounts: &[Account], p: Provider, acc: &mut Option<String>) -> bool {
    let mut picked = false;
    let usual = tr("Standard (din vanliga inloggning)");
    let label = acc
        .as_ref()
        .and_then(|a| accounts.iter().find(|x| &x.id == a))
        .map(|a| a.name.clone())
        .unwrap_or_else(|| usual.into());
    egui::ComboBox::from_id_salt(("acc", id)).selected_text(label).width(300.0).show_ui(ui, |ui| {
        picked |= ui.selectable_value(acc, None, usual).clicked();
        for a in accounts.iter().filter(|a| a.provider == p) {
            picked |= ui.selectable_value(acc, Some(a.id.clone()), format!("\u{E4C2} {}", a.name)).clicked();
        }
    }).response.labelled_by(name);
    if let Some(a) = acc.as_ref().and_then(|a| accounts.iter().find(|x| &x.id == a)) {
        if a.provider != p {
            ui.colored_label(pal().red, tr_text(format!("Kontot är för {}. Välj ett annat.", a.provider.label())));
        }
    }
    picked
}

/// The three widths of a dialog: a question, a form, and something to read or edit.
pub(crate) const NARROW: f32 = 440.0;
pub(crate) const FORM: f32 = 560.0;
pub(crate) const WIDE: f32 = 720.0;
const MARGIN: i8 = 24;

/// The title, and in a sentence what the dialog is for. Gives the id of the title.
pub(crate) fn head(ui: &mut egui::Ui, title: &str, about: &str) -> egui::Id {
    let title = ui.add(egui::Label::new(RichText::new(title).font(semibold(20.0)).color(pal().ink)).wrap());
    if !about.is_empty() {
        help(ui, about);
    }
    title.id
}

/// Plain help. It matters, so it is never smaller than the text around it.
pub(crate) fn help(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Label::new(RichText::new(text).size(14.0).color(pal().ink2)).wrap())
}

/// A label over its field. Pass the id to `labelled_by`, so a screen reader names the field.
pub(crate) fn field(ui: &mut egui::Ui, label: &str) -> egui::Id {
    ui.add_space(12.0);
    ui.label(RichText::new(tr(label)).font(medium(14.0)).color(pal().ink)).id
}

/// One line of text under its label.
pub(crate) fn line(ui: &mut egui::Ui, label: &str, text: &mut String, hint: &str) -> egui::Response {
    let name = field(ui, label);
    let resp = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY).hint_text(tr(hint).to_owned())).labelled_by(name);
    crate::text_menu::attach(resp, text)
}

/// The folder of a project: typed, picked, or one that was used before.
fn folder(ui: &mut egui::Ui, path: &mut String, recent: &[Project]) {
    let name = field(ui, "Projektmapp");
    ui.horizontal_wrapped(|ui| {
        let buttons = if recent.is_empty() { 110.0 } else { 230.0 };
        let width = (ui.available_width() - buttons).max(200.0);
        let resp = ui.add(egui::TextEdit::singleline(path).desired_width(width).hint_text(tr("mappen agenterna jobbar i").to_owned())).labelled_by(name);
        crate::text_menu::attach(resp, path);
        if ui.add(secondary("Välj…")).clicked() {
            if let Some(p) = rfd::FileDialog::new().pick_folder() {
                *path = p.display().to_string();
            }
        }
        if !recent.is_empty() {
            egui::ComboBox::from_id_salt("recent-proj").selected_text(tr("Senaste")).width(90.0).show_ui(ui, |ui| {
                for p in recent {
                    ui.selectable_value(path, p.path.clone(), &p.path);
                }
            });
        }
    });
}

/// Choices that are rarely made, folded so that the usual way through stays short.
fn advanced(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, open: bool, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(S2);
    theme::fold(RichText::new(tr("Avancerat")).size(14.0).color(pal().ink2)).id_salt(id).default_open(open).show(ui, add);
}

fn rest_id() -> egui::Id {
    egui::Id::unique("dialog-rest")
}

fn body_id() -> egui::Id {
    egui::Id::unique("dialog-body-height")
}

/// The contents of a dialog. They scroll when the window is too low, so the title above and the
/// buttons below always stay in it. `modal` measures how much room those need.
pub(crate) fn body<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let rest = ui.data(|d| d.get_temp::<f32>(rest_id())).unwrap_or(190.0);
    let tallest = (ui.ctx().content_rect().height() - 2.0 * (f32::from(MARGIN) + S3) - rest).max(96.0);
    // An area only offers the room it had in the last frame. Ask for all of it, so the dialog can grow.
    let room = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), tallest));
    let out = ui.scope_builder(egui::UiBuilder::new().max_rect(room), |ui| {
        egui::ScrollArea::vertical().id_salt("dialog-body").auto_shrink([false, true]).max_height(tallest).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = S1;
            add(ui)
        })
    }).inner;
    // The room it was offered. A short dialog uses less of it.
    let offered = out.inner_rect;
    if out.content_size.y > offered.height() + 1.0 {
        ui.painter().hline(offered.x_range(), offered.bottom() + S1, Stroke::new(1.0, pal().rule));
    }
    ui.data_mut(|d| d.insert_temp(body_id(), out.content_size.y.min(offered.height())));
    out.inner
}

pub(crate) fn modal<R>(ctx: &egui::Context, id: &str, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> (R, bool) {
    let width = width.min(ctx.content_rect().width() - 2.0 * (f32::from(MARGIN) + S3)).max(240.0);
    let resp = egui::Modal::new(egui::Id::unique(("modal", id)))
        .backdrop_color(egui::Color32::from_black_alpha(if theme::is_dark() {170} else {102}))
        .frame(egui::Frame::new().fill(pal().raised).stroke(egui::Stroke::new(1.0, pal().rule)).shadow(egui::Shadow { offset: [0, 14], blur: 38, spread: 0, color: egui::Color32::from_black_alpha(62) }).corner_radius(egui::CornerRadius::same(theme::R_LG)).inner_margin(egui::Margin::same(MARGIN)))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.data_mut(|d| d.remove::<f32>(body_id()));
            // Dialogs rise into place instead of blinking on.
            let inner = crate::motion::enter(ui, egui::Id::unique(("modal-in", id)), 0, 14.0, add);
            let discard = unsaved::row(ui);
            let (body, before) = ui.data(|d| (d.get_temp::<f32>(body_id()), d.get_temp::<f32>(rest_id())));
            if let Some(body) = body {
                let rest = ui.min_rect().height() - body;
                if before.is_none_or(|before| (before - rest).abs() > 0.5) {
                    ui.data_mut(|d| d.insert_temp(rest_id(), rest));
                    ui.ctx().request_repaint();
                }
            }
            (inner, discard)
        });
    let leave = unsaved::leave(ctx, resp.should_close());
    let (inner, discard) = resp.inner;
    (inner, leave || discard)
}

/// Why the main button cannot be used yet, beside it. The pointer shows the whole text when it is cut.
fn why(ui: &mut egui::Ui, reason: &str) {
    if !reason.is_empty() {
        ui.add(egui::Label::new(RichText::new(reason).size(14.0).color(pal().ink2)).truncate());
    }
}

/// Buttons of a dialog whose main action cannot be undone. It stands a bit apart from Cancel.
fn footer_danger(ui: &mut egui::Ui, words: Words, danger_label: &str, enabled: bool) -> (bool, bool) {
    if unsaved::asking(ui.ctx()) { return (false, false); }
    let mut ok = false;
    let mut cancel = false;
    ui.add_space(S2);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let missing = words.text("Fix the errors in the list first.");
            if enabled {
                ok = ui.add(danger(danger_label)).clicked();
            } else {
                primary_when(ui, false, danger_label, missing);
            }
            ui.add_space(S2);
            if ui.add(secondary(words.text("Cancel"))).clicked() {
                cancel = true;
            }
            if !enabled {
                why(ui, missing);
            }
        });
    });
    (ok, cancel)
}

fn footer(ui: &mut egui::Ui, words: Words, primary_label: &str, enabled: bool) -> (bool, bool) {
    footer_why(ui, words, primary_label, enabled, words.text("Complete the missing fields above."))
}

pub(crate) fn footer_why(ui: &mut egui::Ui, words: Words, primary_label: &str, enabled: bool, reason: &str) -> (bool, bool) {
    footer_with_why(ui, words, primary_label, enabled, reason, |_| {})
}

/// Footer with something extra at the far left, such as a delete button, kept well away
/// from Spara so it is never hit by mistake. When the primary button is disabled, the
/// reason is shown inline next to it so the user never has to guess.
fn footer_with_why(ui: &mut egui::Ui, words: Words, primary_label: &str, enabled: bool, reason: &str, left: impl FnOnce(&mut egui::Ui)) -> (bool, bool) {
    if unsaved::asking(ui.ctx()) { return (false, false); }
    let mut ok = false;
    let mut cancel = false;
    ui.add_space(S2);
    ui.horizontal(|ui| {
        left(ui);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary_when(ui, enabled, primary_label, reason).clicked() {
                ok = true;
            }
            if ui.add(secondary(words.text("Cancel"))).clicked() {
                cancel = true;
            }
            if !enabled {
                why(ui, reason);
            }
        });
    });
    (ok, cancel)
}

// ---------------- dispatcher ----------------

pub fn show(app: &mut JarvisApp, ctx: &egui::Context) {
    let Some(dialog) = app.dialog.take() else {
        app.dialog_start = None;
        return;
    };
    unsaved::watch(app, ctx, &dialog);
    let keep = match dialog {
        Dialog::NewTeam(st) => new_team(app, ctx, st),
        Dialog::Launch { team_id, brief, problems } => launch(app, ctx, team_id, brief, problems),
        Dialog::Relaunch(st) => relaunch(app, ctx, st),
        Dialog::EditMember(d) => edit_member(app, ctx, d),
        Dialog::MembersJson { team_id, text, error } => members_json(app, ctx, team_id, text, error),
        Dialog::EditTeam(t) => edit_team(app, ctx, t),
        Dialog::Task(d) => task(app, ctx, d),
        // The owner turned confirmations off: do it at once.
        Dialog::Confirm { action, .. } if !app.prefs.confirm_deletes && !matches!(action, ConfirmAction::SignIn(_) | ConfirmAction::ResetChoices | ConfirmAction::CloseProgram(..)) => {
            app.confirm(action);
            None
        }
        Dialog::Confirm { title, body, action } => confirm(app, ctx, title, body, action),
        Dialog::RenameThread { id, name } => rename_thread(app, ctx, id, name),
        Dialog::Recipe(edit) => crate::recipes::edit(app, ctx, edit),
        Dialog::RunRecipe(ask) => crate::recipes::ask(app, ctx, ask),
        Dialog::Changes(view) => crate::changes::show(app, ctx, view),
        Dialog::MemoryMap(view) => crate::memory_map::show(app, ctx, view),
        Dialog::Time(view) => crate::time_machine::show(app, ctx, view),
        Dialog::StartTwo(start) => crate::two::start(app, ctx, start),
        Dialog::Two(view) => crate::two::show(app, ctx, view),
        Dialog::Find(view) => crate::finder::show(app, ctx, view),
        Dialog::AddAccount { name, provider } => crate::settings::add_account_dialog(app, ctx, name, provider),
        Dialog::AddKey { name, value, share } => crate::settings::add_key_dialog(app, ctx, name, value, share),
        Dialog::SaveTemplate { team_id, name, description } => save_template(app, ctx, team_id, name, description),
        Dialog::Diagnostics { team_id } => diagnostics(app, ctx, team_id),
        Dialog::Shortcuts => shortcuts(ctx),
        Dialog::Crop(st) => crop::show(app, ctx, st),
        Dialog::Point(view) => crate::point::show(app, ctx, view),
        Dialog::Replay(view) => crate::replay::show(app, ctx, view),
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
    let (_, close) = modal(ctx, "new-team", WIDE, |ui| {
        head(ui, tr("Nytt team"), tr(if st.step == 0 { "Steg 1 av 2 · Varifrån kommer teamet, och var ska det jobba?" } else { "Steg 2 av 2 · Kolla leaden och medlemmarna. Allt går att ändra efteråt." }));
        // Each step starts at its top.
        ui.push_id(st.step, |ui| body(ui, |ui| {
            if st.step == 0 {
                let before = st.source;
                ui.add_space(S2);
                crate::prefs_ui::segmented(
                    ui,
                    &mut st.source,
                    &[
                        (Source::Template, "Från mall"),
                        (Source::Blank, "Tomt team"),
                        (Source::Kit, "Egna profiler"),
                    ],
                );
                match st.source {
                    Source::Template => {
                        ui.add_space(S2);
                        for t in &templates {
                            if template_row(ui, t, st.template_id == t.id).clicked() {
                                st.template_id = t.id.clone();
                                st.name = t.name.clone();
                                reapply = true;
                            }
                        }
                    }
                    Source::Kit => {
                        let name = field(ui, "Mapp med profiler");
                        ui.horizontal_wrapped(|ui| {
                            let width = (ui.available_width() - 110.0).max(200.0);
                            let resp = ui.add(egui::TextEdit::singleline(&mut st.kit_path).desired_width(width)).labelled_by(name);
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
                            help(ui, tr("Hittade inga profiler i mappen. Välj mappen där dina teamprofiler ligger."));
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
                        source_problems(ui, &st);
                    }
                    Source::Blank | Source::AgentTeams | Source::Json => {}
                }
                line(ui, "Namn", &mut st.name, "t.ex. Webbappen");
                folder(ui, &mut st.project, &projects);
                field(ui, "Behörighet");
                let perm_opts: Vec<(PermissionMode, &str)> = PermissionMode::ALL.iter().map(|m| (*m, m.label())).collect();
                crate::prefs_ui::segmented(ui, &mut st.permission_mode, &perm_opts);
                help(ui, tr(st.permission_mode.help()));

                // Few come from another tool or have a list to paste, so that comes last.
                let more_id = egui::Id::unique("nt-more-import");
                let mut show_more = ui.data(|d| d.get_temp::<bool>(more_id).unwrap_or(matches!(st.source, Source::AgentTeams | Source::Json)));
                ui.add_space(12.0);
                if ui.add(ghost(if show_more { "Dölj importval" } else { "Importera från annat verktyg eller fil…" }).min_size(egui::vec2(0.0, 28.0))).clicked() {
                    show_more = !show_more;
                    ui.data_mut(|d| d.insert_temp(more_id, show_more));
                }
                if show_more {
                    crate::prefs_ui::segmented(
                        ui,
                        &mut st.source,
                        &[
                            (Source::AgentTeams, "Agent Teams AI"),
                            (Source::Json, "Klistra in lista"),
                        ],
                    );
                }
                match st.source {
                    Source::AgentTeams if st.found.is_empty() => {
                        help(ui, tr("Hittade inga sparade team från Agent Teams AI på den här datorn."));
                    }
                    Source::AgentTeams => {
                        field(ui, "Team från Agent Teams AI");
                        let names: Vec<String> = st.found.iter().map(|f| format!("{} · {}", f.name, tr_text(format!("Medlemmar ({})", f.members.len())))).collect();
                        for (i, n) in names.iter().enumerate() {
                            if ui.selectable_label(st.at_team == i, n).clicked() {
                                st.at_team = i;
                                reapply = true;
                            }
                        }
                        source_problems(ui, &st);
                    }
                    Source::Json => {
                        let name = field(ui, "Klistra in en sparad medlemslista");
                        let resp = ui.add(egui::TextEdit::multiline(&mut st.json_text).code_editor().desired_rows(8).desired_width(f32::INFINITY)).labelled_by(name);
                        if crate::text_menu::attach(resp, &mut st.json_text).changed() {
                            reapply = true;
                        }
                        source_problems(ui, &st);
                    }
                    Source::Template | Source::Blank | Source::Kit => {}
                }
                if st.source != before {
                    reapply = true;
                }
            } else {
                ui.add_space(12.0);
                let lead = ui.label(theme::title(tr("Lead"))).id;
                provider_picker(ui, &mut st.lead_provider).then(|| st.lead_model = st.lead_provider.default_model().to_string());
                ui.add_space(S1);
                let lp = st.lead_provider;
                model_picker(ui, "nt-lead", lead, lp, &mut st.lead_model);
                ui.add_space(S3);
                ui.label(theme::title(tr_text(format!("Medlemmar ({})", st.members.len()))));
                if st.members.is_empty() {
                    help(ui, tr("Inga medlemmar. Leaden jobbar själv (solo). Du kan lägga till fler sen."));
                }
                for m in &st.members {
                    let p = m.provider_id.as_deref().and_then(Provider::parse).unwrap_or_default();
                    let raw_model = m.model.as_deref().unwrap_or_else(|| p.default_model());
                    let role = friendly_role(&m.name);
                    let eff = m.effort.as_deref().and_then(|e| effort_short(Effort::parse(e)));
                    let mut runs_on = format!("{} · {}", p.label(), friendly_model(raw_model));
                    if let Some(eff) = eff {
                        runs_on.push_str(&format!(" · {eff}"));
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&role).font(medium(14.0)).color(pal().ink));
                        ui.label(RichText::new(runs_on).size(14.0).color(pal().ink2));
                    });
                }
                advanced(ui, "nt-advanced", false, |ui| {
                    field(ui, "Leadens noggrannhet");
                    effort_picker(ui, &mut st.lead_effort);
                    let name = field(ui, "Konto");
                    account_picker(ui, "nt-lead", name, &accounts, lp, &mut st.lead_account);
                    let name = field(ui, "Leadens instruktioner");
                    let resp = ui.add(egui::TextEdit::multiline(&mut st.lead_prompt).desired_rows(5).desired_width(f32::INFINITY).hint_text(tr("Valfritt. Beskriv kort hur leaden ska jobba.").to_owned())).labelled_by(name);
                    crate::text_menu::attach(resp, &mut st.lead_prompt);
                });
            }
        }));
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
            // The dialog is right as it is, so it can be saved once the database is free.
            Err(e) if jarvis_core::store::is_busy_anyhow(&e) => app.toast_err(crate::app::explain(&e)),
            Err(e) => st.error = Some(format!("{e:#}")),
        }
    }
    Some(Dialog::NewTeam(st))
}

/// A template to start from: its name, and under it what it is good for. The whole row is the button.
fn template_row(ui: &mut egui::Ui, t: &Template, chosen: bool) -> egui::Response {
    let resp = egui::Frame::new()
        .fill(if chosen { theme::chosen() } else { pal().raised })
        .stroke(Stroke::new(1.0, if chosen { pal().border } else { pal().rule }))
        .corner_radius(egui::CornerRadius::same(R_SM))
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            // Selectable text would take the click.
            ui.add(egui::Label::new(RichText::new(&t.name).font(medium(14.0)).color(pal().ink)).selectable(false));
            if !t.description.is_empty() {
                ui.add(egui::Label::new(RichText::new(tr(&t.description)).size(14.0).color(pal().ink2)).wrap().selectable(false));
            }
        })
        .response
        .interact(egui::Sense::click());
    theme::accessible(ui, &resp, egui::Role::RadioButton, &t.name, resp.rect, R_SM);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, chosen, &t.name));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// What is wrong with a profile or a pasted list, right under it.
fn source_problems(ui: &mut egui::Ui, st: &NewTeamState) {
    if let Some(e) = &st.error {
        ui.colored_label(pal().red, tr_text(e));
    }
    for w in &st.warnings {
        ui.colored_label(pal().ochre, tr_text(w));
    }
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
    // The team exists now, so a failure from here on must not look like the team was not made.
    app.used_project(&team.project_path);
    if st.source == Source::Kit {
        let kit = st.kit_path.clone();
        app.save_click(move |s| s.set_meta("agent_kit_path", &kit), |_| {});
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
    let starting = app.starting(&team_id);
    let (_, close) = modal(ctx, "launch", FORM, |ui| {
        head(ui, &tr_text(format!("Starta {name}")), "");
        body(ui, |ui| {
            if !problems.is_empty() {
                ui.add_space(S2);
                egui::Frame::new().fill(theme::mix(pal().raised, pal().red, 0.08)).stroke(Stroke::new(1.0, theme::alpha(pal().red, 0.4))).corner_radius(egui::CornerRadius::same(theme::R_SM)).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(words.text("Fix these issues before starting.")).font(medium(14.0)).color(pal().red));
                    for p in &problems {
                        ui.label(format!("• {}", tr_text(p)));
                    }
                    ui.add_space(S1);
                    ui.horizontal_wrapped(|ui| {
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
            let name = field(ui, "Uppdrag till leaden (valfritt, du kan också skriva i chatten sen)");
            let resp = ui.add_enabled(!starting, egui::TextEdit::multiline(&mut brief).desired_rows(5).desired_width(f32::INFINITY).hint_text(tr("Vad ska teamet åstadkomma? Vem ska prata med vem? Vad vill du bli tillfrågad om?").to_owned())).labelled_by(name);
            crate::text_menu::attach(resp, &mut brief);
        });
        let (ok, c) = footer_why(ui, words, &format!("\u{E3D0}  {}", words.text("Start team")), problems.is_empty() && !starting,
            words.text(if starting { "Starting" } else { "Fix these issues before starting." }));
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
        let problems = match app.launch(&team_id, opts) {
            Some(true) => {
                app.go(Route::Team(team_id));
                return None;
            }
            Some(false) => app.sup.preflight(&team_id).unwrap_or_default(),
            None => problems,
        };
        return Some(Dialog::Launch { team_id, brief, problems });
    }
    Some(Dialog::Launch { team_id, brief, problems })
}

fn relaunch(app: &mut JarvisApp, ctx: &egui::Context, mut st: RelaunchState) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let accounts = app.snap.accounts.clone();
    let mut go = false;
    let mut cancel = false;
    let starting = app.starting(&st.team_id);
    let (_, close) = modal(ctx, "relaunch", FORM, |ui| {
        head(ui, tr(if st.was_launched { "Starta om teamet" } else { "Starta med annan lead" }), tr("Välj leadens motor och modell. Medlemmarna behåller sina inställningar."));
        body(ui, |ui| {
            field(ui, "Motor");
            if provider_picker(ui, &mut st.provider) {
                st.model = st.provider.default_model().to_string();
                st.account = None;
            }
            let p = st.provider;
            let name = field(ui, "Modell");
            model_picker(ui, "rl", name, p, &mut st.model);
            ui.add_space(12.0);
            ui.checkbox(&mut st.fresh, words.text("Start new conversations for all agents"));
            help(ui, words.text("Otherwise, agents resume their conversations. Changing the lead’s provider or model starts a new conversation for the lead."));
            // Folded only while there is nothing in it that was chosen before.
            let set = st.account.is_some() || st.effort != Effort::Default;
            advanced(ui, ("rl-advanced", &st.team_id), set, |ui| {
                field(ui, "Noggrannhet");
                effort_picker(ui, &mut st.effort);
                let name = field(ui, "Konto");
                account_picker(ui, "rl", name, &accounts, p, &mut st.account);
            });
        });
        let action = if st.was_launched {
            format!("\u{E036}  {}", words.text("Restart"))
        } else {
            format!("\u{E3D0}  {}", words.text("Start"))
        };
        let (ok, c) = footer_why(ui, words, &action, !st.model.trim().is_empty() && !starting,
            words.text(if starting { "Starting" } else { "Select a model first." }));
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
        if app.relaunch(&st.team_id, opts, st.was_launched) == Some(true) { return None; }
    }
    Some(Dialog::Relaunch(st))
}

fn rename_thread(app: &mut JarvisApp, ctx: &egui::Context, id: String, mut name: String) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let ((save, cancel), close) = modal(ctx, "rename-thread", NARROW, |ui| {
        let title = head(ui, words.text("Rename thread"), "");
        ui.add_space(S2);
        let field = ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY)).labelled_by(title);
        crate::text_menu::attach(field.clone(), &mut name);
        if ui.memory(|m| m.focused().is_none()) { field.request_focus(); }
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let written = !name.trim().is_empty();
        let (ok, cancel) = footer_why(ui, words, words.text("Save"), written, words.text("Enter a name."));
        (ok || (enter && written), cancel)
    });
    if save {
        let renamed = jarvis_core::threads::rename(&app.store, &id, &name);
        if app.act(renamed).is_some() {
            app.dirty = true;
            return None;
        }
    }
    (!cancel && !close).then_some(Dialog::RenameThread { id, name })
}

// ---------------- members ----------------

fn edit_member(app: &mut JarvisApp, ctx: &egui::Context, mut d: MemberDraft) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let direct = jarvis_core::assistant::is_direct(&d.member.team_id);
    let accounts = app.snap.accounts.clone();
    let launched = app.sup.is_launched(&d.member.team_id);
    let mut save = false;
    let mut cancel = false;
    let mut delete = false;
    let mut use_opus = false;
    let mut newer = unsaved::take_newer(app);
    let (_, close) = modal(ctx, "member", FORM, |ui| {
        let title = if d.is_new { tr("Ny medlem").to_owned() } else { tr_text(format!("Redigera {}", d.member.name)) };
        let about = if direct {
            tr("Huvudchatten är din egen konversation med Anton. Här väljer du hur han ska arbeta.")
        } else if launched {
            tr("Teamet kör. Ändringar gäller från agentens nästa tur — ingen omstart behövs.")
        } else {
            ""
        };
        head(ui, &title, about);
        body(ui, |ui| {
            if direct && (d.member.provider, d.member.model.as_str()) != (Provider::Claude, OPUS) {
                ui.add_space(S2);
                if ui.add(secondary(words.text("Use Claude Opus 5.6 for Anton")))
                    .on_hover_text(words.text("Anton starts a new session. The conversation stays here.")).clicked()
                {
                    if d.member.provider != Provider::Claude {
                        d.member.provider = Provider::Claude;
                        d.member.account_id = None;
                        d.account_picked = true;
                    }
                    d.member.model = OPUS.into();
                    use_opus = true;
                }
            }
            if !direct && d.member.is_lead {
                field(ui, "Namn");
                ui.label("lead").on_hover_text(tr("Leaden heter alltid lead, så att agenterna hittar den."));
            } else if !direct {
                line(ui, "Namn", &mut d.member.name, "");
            }
            let name = field(ui, if direct { "Egna instruktioner till Anton" } else { "Roll och instruktioner" });
            let hint = if direct { "Vad vill du att Anton ska tänka på när han fattar beslut?" } else { "Beskriv kort vad agenten ansvarar för." };
            let resp = ui.add(egui::TextEdit::multiline(&mut d.member.prompt).desired_rows(6).desired_width(f32::INFINITY).hint_text(tr(hint).to_owned())).labelled_by(name);
            crate::text_menu::attach(resp, &mut d.member.prompt);
            unsaved::newer_text(ui, &mut newer, &mut d.member.prompt);
            field(ui, "Motor");
            if provider_picker(ui, &mut d.member.provider) {
                d.member.model = d.member.provider.default_model().to_string();
                d.member.account_id = None;
                d.account_picked = true;
            }
            let p = d.member.provider;
            let name = field(ui, "Modell");
            model_picker(ui, "m", name, p, &mut d.member.model);
            let name = field(ui, "Konto");
            d.account_picked |= account_picker(ui, "m", name, &accounts, p, &mut d.member.account_id);
            let set = d.opened.worktree || d.opened.effort != Effort::Default;
            advanced(ui, ("member-advanced", &d.opened.id), set, |ui| {
                field(ui, "Noggrannhet");
                effort_picker(ui, &mut d.member.effort);
                if !direct {
                    field(ui, "Arbetskopia");
                    ui.checkbox(&mut d.member.worktree, tr("Egen arbetskopia av projektet (egen gren, krockar inte med de andra)"));
                }
            });
        });
        let can_save = !d.member.name.trim().is_empty() && !d.member.model.trim().is_empty();
        let why = if d.member.name.trim().is_empty() { words.text("Enter a name.") } else { words.text("Select a model first.") };
        let (ok, c) = footer_with_why(ui, words, if d.is_new { words.text("Add") } else { words.text("Save") }, can_save, why, |ui| {
            if !direct && !d.is_new && !d.member.is_lead && ui.add(danger(&format!("\u{E4A6} {}", words.text("Remove member")))).clicked() {
                delete = true;
            }
        });
        save = ok || use_opus;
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
        let r = app.store.try_interactive_write(|| {
            if d.is_new {
                app.store.add_member(&d.member)?;
            } else {
                edits::save_member(&app.store, &d.opened, &d.member, d.account_picked)?;
            }
            if d.account_picked {
                jarvis_core::supervisor::accounts::owner_chose(&app.store, &d.member.id);
            }
            Ok(())
        });
        if unsaved::saved(app, r, &mut newer, &mut d.opened.prompt) {
            app.toast(match (direct, d.is_new) {
                (true, _) => "Antons inställningar har sparats",
                (_, true) => "Medlemmen är tillagd",
                _ => words.text("Saved"),
            });
            app.dirty = true;
            return None;
        }
    }
    unsaved::keep_newer(app, newer);
    Some(Dialog::EditMember(d))
}

fn members_json(app: &mut JarvisApp, ctx: &egui::Context, team_id: String, mut text: String, mut error: Option<String>) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let mut apply = false;
    let mut cancel = false;
    let mut copy = false;
    let mut import = false;
    let key = format!("members:{team_id}");
    // The list stays here until it is saved, so that a failure does not lose it.
    let replacing = app.working_on(&key);
    // Below the list they stay in view while it scrolls. A very low window has no room for that.
    let low = ctx.content_rect().height() < 420.0;
    let verdict = |ui: &mut egui::Ui, error: &Option<String>| {
        ui.add_space(S2);
        if let Some(e) = error {
            ui.colored_label(pal().red, tr_text(e));
        } else {
            ui.colored_label(pal().green, format!("\u{E182} {}", words.text("Valid JSON")));
        }
        ui.colored_label(pal().ochre, words.text("This replaces every member except the lead with the list above. You cannot undo this."));
    };
    let (_, close) = modal(ctx, "members-json", WIDE, |ui| {
        if replacing { ui.disable(); }
        let title = head(ui, words.text("Members as JSON"), &words.text("Agent Teams AI fields include {fields}. Check for private instructions before sharing.")
            .replace("{fields}", "name, role, workflow, model, effort, providerId"));
        body(ui, |ui| {
            ui.add_space(S2);
            let resp = ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_rows(18).desired_width(f32::INFINITY)).labelled_by(title);
            if crate::text_menu::attach(resp, &mut text).changed() {
                error = portable::parse_members_json(&text).err().map(|e| format!("{e:#}"));
            }
            ui.add_space(S1);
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
            if low { verdict(ui, &error); }
        });
        if !low { verdict(ui, &error); }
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
    if (cancel || close) && !replacing {
        return None;
    }
    if apply {
        match portable::parse_members_json(&text) {
            Ok(members) => {
                let (team, replaced) = (team_id.clone(), std::rc::Rc::new(std::cell::Cell::new(false)));
                let (id, done) = (team.clone(), replaced.clone());
                app.work(&key, move |sup| sup.replace_members(&id, &members), move |app, result| {
                    let Some(notes) = app.act(result) else { return };
                    app.toast(words.text("Members updated."));
                    for note in notes {
                        app.toast_info(note);
                    }
                    done.set(true);
                    if matches!(&app.dialog, Some(Dialog::MembersJson { team_id, .. }) if *team_id == team) {
                        app.dialog = None;
                    }
                });
                if replaced.get() {
                    return None;
                }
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
    let mut newer = unsaved::take_newer(app);
    let (_, close) = modal(ctx, "edit-team", FORM, |ui| {
        head(ui, tr("Teaminställningar"), "");
        body(ui, |ui| {
            line(ui, "Namn", &mut t.name, "");
            line(ui, "Beskrivning", &mut t.description, "");
            unsaved::newer_text(ui, &mut newer, &mut t.description);
            folder(ui, &mut t.project_path, &[]);
            field(ui, "Behörighet");
            for m in PermissionMode::ALL {
                ui.radio_value(&mut t.permission_mode, m, tr(m.label()));
            }
            help(ui, tr(t.permission_mode.help()));
            help(ui, tr("Codex kan inte fråga i bakgrundsläge: med \"Fråga mig\" kör Codex i en sandlåda som bara får skriva i projektet."));

            ui.add_space(S3);
            ui.separator();
            help(ui, words.text("The choices below are saved right away."));
            rights::rows(app, ui, &t.id);
            let mut w = jarvis_core::github::Watch::load(&app.store, &t.id);
            let before = w;
            field(ui, "GitHub");
            ui.checkbox(&mut w.on, tr("Bevaka issues och pull requests"));
            help(ui, tr("Anton kollar repot i projektmappen var 5:e minut och skickar nya issues och PRs till issue-fixer (eller leaden) så de löses."));
            let name = field(ui, "Plan");
            ui.horizontal_wrapped(|ui| {
                let every = |hours: u32| if hours == 0 { tr("Aldrig").to_owned() } else { words.text("Every {hours} hours").replace("{hours}", &hours.to_string()) };
                egui::ComboBox::from_id_salt("plan-hours").selected_text(every(w.plan_hours)).width(140.0).show_ui(ui, |ui| {
                    for h in [0u32, 2, 4, 6, 12, 24] {
                        ui.selectable_value(&mut w.plan_hours, h, every(h));
                    }
                }).response.labelled_by(name);
                if ui.add(secondary("Gör en plan nu")).clicked() {
                    let (key, team) = (jarvis_core::github::plan_key(&t.id), t.id.clone());
                    app.save_click(move |s| s.set_meta(&key, "0"), move |app| {
                        app.toast(if app.sup.is_launched(&team) { "Leaden gör en plan nu" } else { "Leaden gör en plan när teamet startar" });
                    });
                }
            });
            help(ui, tr("Leaden går igenom issues, PRs, tavlan och vad som ändrats sen senaste release, och skickar dig: Nu, Behöver fixas, Redo att släppa."));
            if w != before {
                let r = app.store.write(|| w.save(&app.store, &t.id));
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
        let mut opened = unsaved::opened_team(app).unwrap_or_else(|| t.clone());
        let r = app.store.try_interactive_write(|| edits::save_team(&app.store, &opened, &t).map(|_| ()));
        if unsaved::saved(app, r, &mut newer, &mut opened.description) {
            app.used_project(&t.project_path);
            app.toast(words.text("Saved"));
            app.dirty = true;
            return None;
        }
        unsaved::set_opened_team(app, opened);
    }
    unsaved::keep_newer(app, newer);
    Some(Dialog::EditTeam(t))
}

fn save_template(app: &mut JarvisApp, ctx: &egui::Context, team_id: String, mut name: String, mut description: String) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let mut save = false;
    let mut cancel = false;
    let (_, close) = modal(ctx, "save-template", NARROW, |ui| {
        head(ui, words.text("Save as template"), words.text("The template includes roles, models and instructions. Tasks and chat stay with the team."));
        body(ui, |ui| {
            line(ui, words.text("Name"), &mut name, "");
            line(ui, words.text("Description"), &mut description, "");
        });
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
    if !d.is_new {
        d.history.poll(app, ctx, &d.task.id);
    }
    let mut save = false;
    let mut cancel = false;
    let mut delete = false;
    let mut add_comment = false;
    let mut newer = unsaved::take_newer(app);
    let (_, close) = modal(ctx, "task", FORM, |ui| {
        if d.is_new {
            head(ui, words.text("New task"), "");
        } else {
            head(ui, &words.text("Task #{number}").replace("{number}", &d.task.number.to_string()), "");
            let author = if d.task.created_by == USER { words.text("You") } else { d.task.created_by.as_str() };
            let stamp = words.text("Created by {author} · Updated {time}")
                .replace("{time}", &theme::ago_in(words, d.task.updated_at))
                .replace("{author}", author);
            ui.label(small(stamp));
        }
        body(ui, |ui| {
            line(ui, words.text("Title"), &mut d.task.title, words.text("What needs to be done?"));
            let name = field(ui, words.text("Description"));
            let resp = ui.add(egui::TextEdit::multiline(&mut d.task.description).desired_rows(4).desired_width(f32::INFINITY).hint_text(words.text("Done when…"))).labelled_by(name);
            crate::text_menu::attach(resp, &mut d.task.description);
            unsaved::newer_text(ui, &mut newer, &mut d.task.description);
            field(ui, words.text("Status"));
            let options = TaskStatus::ALL.map(|status| {
                let label = match status {
                    TaskStatus::Todo => words.text("To do"),
                    TaskStatus::InProgress => words.text("In progress"),
                    TaskStatus::Review => words.text("In review"),
                    TaskStatus::Done => words.text("Done"),
                };
                (status, label)
            });
            crate::prefs_ui::segmented(ui, &mut d.task.status, &options);
            let owner = field(ui, words.text("Assigned to"));
            let unassigned = words.text("Unassigned");
            egui::ComboBox::from_id_salt("task-owner").selected_text(d.task.assignee.as_deref().unwrap_or(unassigned)).width(220.0).show_ui(ui, |ui| {
                ui.selectable_value(&mut d.task.assignee, None, unassigned);
                for m in &members {
                    ui.selectable_value(&mut d.task.assignee, Some(m.clone()), m);
                }
            }).response.labelled_by(owner);
            if d.is_new && d.task.assignee.is_some() {
                help(ui, words.text("The assignee gets a message if the team is running."));
            }
            if !d.is_new {
                ui.add_space(S3);
                let waiting = egui::Id::unique(("comments-since", &d.task.id));
                match &d.history.result {
                    Some(Ok(items)) => {
                        const PAGE: usize = 40;
                        let page = d.history.page_end;
                        let end = page.unwrap_or(items.len()).min(items.len());
                        let start = end.saturating_sub(PAGE);
                        ui.horizontal_wrapped(|ui| {
                            let title = words.text("Comments ({count})").replace("{count}", &items.len().to_string());
                            ui.label(theme::title(title));
                            if start > 0 && ui.add(ghost(words.text("Earlier messages"))).clicked() {
                                d.history.page_end = Some(start);
                            }
                            if end < items.len() && ui.add(ghost(words.text("Next"))).clicked() {
                                d.history.page_end = (end + PAGE < items.len()).then_some(end + PAGE);
                            }
                        });
                        egui::ScrollArea::vertical()
                            .id_salt(("task-history", &d.task.id, page))
                            .max_height(200.0)
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                for c in &items[start..end] {
                                    ui.horizontal_wrapped(|ui| {
                                        let author = if c.author == USER { words.text("You") } else { c.author.as_str() };
                                        ui.label(RichText::new(author).font(medium(14.0)).color(name_color(&c.author)));
                                        ui.label(small(theme::ago_in(words, c.created_at)));
                                        ui.label(&c.text);
                                    });
                                }
                            });
                    }
                    Some(Err(error)) => {
                        ui.colored_label(pal().red, words.text("Could not load comments."))
                            .on_hover_text(error.to_string());
                    }
                    None => {
                        // They are nearly always here within a moment. Only a slow read needs a word.
                        const PATIENCE: f64 = 0.7;
                        let now = ui.input(|i| i.time);
                        let since = ui.data_mut(|data| *data.get_temp_mut_or_insert_with(waiting, || now));
                        if now - since >= PATIENCE {
                            help(ui, words.text("Loading…"));
                        } else {
                            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(PATIENCE - (now - since)));
                        }
                    }
                }
                if d.history.result.is_some() {
                    ui.data_mut(|data| data.remove::<f64>(waiting));
                }
                ui.add_space(S1);
                ui.horizontal_wrapped(|ui| {
                    let resp = ui.add(egui::TextEdit::singleline(&mut d.comment)
                        .desired_width((ui.available_width() - 140.0).max(200.0))
                        .hint_text(words.text("Write a comment…")));
                    crate::text_menu::attach(resp, &mut d.comment);
                    if ui.add_enabled(!d.comment.trim().is_empty(), secondary(words.text("Comment"))).clicked() {
                        add_comment = true;
                    }
                });
            }
        });
        let is_new = d.is_new;
        let (ok, c) = footer_with_why(
            ui,
            words,
            if is_new { words.text("Create") } else { words.text("Save") },
            !d.task.title.trim().is_empty(),
            words.text("Enter a title first."),
            |ui| {
                if !is_new && ui.add(danger(&format!("\u{E4A6} {}", words.text("Delete task")))).clicked() {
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
            d.history.next_check = None;
            d.history.page_end = None;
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
            if let Some(t) = app.create_task(&d.task) {
                app.toast(words.text("Task #{number} created.").replace("{number}", &t.number.to_string()));
                return None;
            }
        } else {
            let r = app.store.try_interactive_write(|| edits::save_task(&app.store, &d.opened, &d.task).map(|_| ()));
            if unsaved::saved(app, r, &mut newer, &mut d.opened.description) {
                app.toast(words.text("Saved"));
                return None;
            }
        }
    }
    unsaved::keep_newer(app, newer);
    Some(Dialog::Task(d))
}

// ---------------- confirm / diagnostics ----------------

fn confirm(app: &mut JarvisApp, ctx: &egui::Context, title: String, question: String, action: ConfirmAction) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let button = match &action {
        ConfirmAction::DeleteTeam(_) => words.text("Delete team"),
        ConfirmAction::RemoveImported(_) => words.text("Remove from Anton"),
        ConfirmAction::DeleteMember(_) => words.text("Remove member"),
        ConfirmAction::DeleteTask(_) => words.text("Delete task"),
        ConfirmAction::DeleteAccount(_) => words.text("Remove account"),
        ConfirmAction::DeleteKey(_) => words.text("Remove key"),
        ConfirmAction::DeleteTemplate(_) => words.text("Delete template"),
        ConfirmAction::ClearLogs(_) => words.text("Clear log"),
        ConfirmAction::CleanUp(_) => words.text("Clean up"),
        ConfirmAction::CloseProgram(..) => words.text("Close program"),
        ConfirmAction::SignIn(_) => words.text("Replace sign-in"),
        ConfirmAction::ResetChoices => words.text("Reset"),
    };
    let mut yes = false;
    let mut no = false;
    // What the question itself does not say. The other actions can be done again or say it themselves.
    let gone = matches!(&action, ConfirmAction::DeleteTeam(_) | ConfirmAction::DeleteMember(_) | ConfirmAction::DeleteTask(_)
        | ConfirmAction::DeleteKey(_) | ConfirmAction::DeleteTemplate(_) | ConfirmAction::ClearLogs(_));
    let (_, close) = modal(ctx, "confirm", NARROW, |ui| {
        head(ui, &tr_text(&title), "");
        body(ui, |ui| {
            ui.add_space(S1);
            ui.add(egui::Label::new(tr_text(&question)).wrap());
            if gone {
                ui.add_space(S1);
                ui.label(words.text("This cannot be undone."));
            }
        });
        ui.add_space(S2);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(danger(button)).clicked() {
                    yes = true;
                }
                ui.add_space(S2);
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
    Some(Dialog::Confirm { title, body: question, action })
}

pub fn diagnostics_text(app: &JarvisApp, team_id: &str) -> String {
    let Some(tv) = app.snap.team(team_id) else { return String::new() };
    let mut out = tr_text(format!("Anton {} diagnostik för team {}\n", env!("CARGO_PKG_VERSION"), tv.team().name));
    out.push_str(&tr_text(format!(
        "Projekt: {}\nIgång: {}\nBehörighet: {}\n\nKort läge:\n",
        tv.team().project_path,
        tr(if tv.launched { "ja" } else { "nej" }),
        tr(tv.team().permission_mode.label()),
    )));
    // One readable line per agent first; the raw details for bug reports follow.
    let price_kind = |p: Provider| tr(if p == Provider::OpenCode { "Kostnad (betalas per användning)" } else { "API-värde (ingår i abonnemang)" });
    for m in &tv.members {
        let rt = tv.rt(&m.id);
        let what = if let Some(e) = rt.last_error.as_deref().filter(|_| rt.status == jarvis_core::model::RunStatus::Error) { format!("{}: {}", tr("fel"), tr_text(jarvis_core::supervisor::humanize_error(e))) } else { tr(rt.status.label()).to_lowercase() };
        out.push_str(&format!("  {} {}: {} · {} {} · {} ${:.2}\n", if rt.status == jarvis_core::model::RunStatus::Error { "\u{E4F6}" } else { "·" }, m.name, what, rt.turns, tr("turer"), price_kind(m.provider), rt.cost_usd));
    }
    out.push_str(tr("\nDetaljer:\n"));
    for m in &tv.members {
        let rt = tv.rt(&m.id);
        let cli = jarvis_core::providers::resolve_cli(jarvis_core::providers::binary_name(m.provider));
        out.push_str(&tr_text(format!(
            "[{}]{}\n  motor: {} ({})\n  modell: {} · tankenivå: {}\n  konto: {}\n  läge: {} · process: {}\n  konversation: {}\n  turer: {} · tokens in/ut: {}/{} · {}: ${:.4}\n  i kö: {}\n  senaste fel: {}\n\n",
            m.name,
            if m.is_lead { " lead" } else { "" },
            m.provider.label(),
            cli.map(|c| c.program.display().to_string()).unwrap_or_else(|| tr("HITTAS INTE").into()),
            m.model,
            tr(m.effort.label()),
            app.snap.account(&m.account_id).map(|a| a.name.clone()).unwrap_or_else(|| "Standard".into()),
            tr(rt.status.label()),
            rt.pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
            rt.session_id.clone().unwrap_or_else(|| "-".into()),
            rt.turns,
            rt.input_tokens,
            rt.output_tokens,
            price_kind(m.provider),
            rt.cost_usd,
            tv.inbox.get(&m.id).copied().unwrap_or(0),
            rt.last_error.clone().unwrap_or_else(|| "-".into()),
        )));
    }
    out.push_str(tr("Senaste fel i loggen:\n"));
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
    type Keys = &'static [(&'static str, &'static str)];
    let groups: [(&str, Keys); 4] = [
        ("Samtal", &[
            ("Ctrl+T", "Ny tråd"),
            ("Ctrl+N", "Skriv till Anton"),
            ("Ctrl+K", "Sök i samtal, filer och minnen"),
            (crate::point::KEYS, "Markera något på skärmen och fråga om det, från vilket program som helst"),
            ("Enter", "Skicka"),
            ("Shift+Enter", "Ny rad"),
        ]),
        ("Gå till", &[
            ("Ctrl+H", "Till startsidan"),
            ("Ctrl+1 … 9", "Öppna team 1 till 9"),
            ("Alt+1 … 5", "Byt vy i teamet: Samtal, Uppgifter, Agenter, Karta, Logg"),
        ]),
        ("Behöver dig", &[
            ("Ctrl+Enter", "Tillåt det översta (eller den markerade raden i Behöver dig)"),
            ("Ctrl+Backsteg", "Neka det översta (eller det andra valet på raden)"),
            ("J / K", "Nästa / föregående rad i Behöver dig"),
        ]),
        ("Dialoger och hjälp", &[
            ("Esc", "Stäng en dialog"),
            ("F1", "Den här hjälpen"),
        ]),
    ];
    let topics = topics.map(|(title, body)| (tr(title), tr(body)));
    let q_id = egui::Id::unique("help-search");
    let mut query = ctx.data(|d| d.get_temp::<String>(q_id).unwrap_or_default());
    let mut done = false;
    let (_, close) = modal(ctx, "keys", WIDE, |ui| {
        let title = head(ui, tr("Hjälp & kortkommandon"), "");
        ui.add_space(S2);
        let resp = ui.add(egui::TextEdit::singleline(&mut query).desired_width(f32::INFINITY).hint_text(tr("Sök i hjälp och kortkommandon…").to_owned())).labelled_by(title);
        crate::text_menu::attach(resp, &mut query);
        ui.add_space(S1);
        let q = query.trim().to_lowercase();
        let found = |a: &str, b: &str| q.is_empty() || a.to_lowercase().contains(&q) || b.to_lowercase().contains(&q);
        let topics: Vec<_> = topics.iter().filter(|(title, body)| found(title, body)).collect();
        let groups: Vec<(&str, Vec<(&str, &str)>)> = groups
            .iter()
            .map(|(name, rows)| (tr(name), rows.iter().map(|(key, what)| (tr(key), tr(what))).filter(|(key, what)| found(key, what)).collect()))
            .filter(|(_, rows): &(&str, Vec<_>)| !rows.is_empty())
            .collect();
        body(ui, |ui| {
            ui.add_space(S1);
            if topics.is_empty() && groups.is_empty() {
                help(ui, tr("Inga träffar. Prova ett annat ord, t.ex. \"stoppa\", \"mobil\" eller \"Ctrl\"."));
                return;
            }
            if ui.available_width() < 560.0 || groups.len() < 2 {
                for group in &groups {
                    key_group(ui, group);
                }
            } else {
                let half = groups.len().div_ceil(2);
                ui.columns(2, |columns| {
                    for (n, group) in groups.iter().enumerate() {
                        key_group(&mut columns[n / half], group);
                    }
                });
            }
            if !topics.is_empty() {
                if !groups.is_empty() {
                    ui.separator();
                    ui.add_space(S1);
                }
                ui.label(theme::title(tr("Snabbhjälp")));
                for (title, body) in topics {
                    ui.add_space(S1);
                    ui.label(RichText::new(*title).font(medium(14.0)).color(pal().ink));
                    help(ui, body);
                }
            }
        });
        ui.add_space(S2);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(secondary("Stäng")).clicked() {
                    done = true;
                }
            });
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

/// Some shortcuts that belong together: the keys to the left, what they do beside them.
fn key_group(ui: &mut egui::Ui, (name, rows): &(&str, Vec<(&str, &str)>)) {
    const KEYS: f32 = 128.0;
    ui.label(theme::title(*name));
    for (key, what) in rows {
        ui.horizontal_top(|ui| {
            ui.allocate_ui(egui::vec2(KEYS, 20.0), |ui| {
                ui.set_min_width(KEYS);
                ui.label(RichText::new(*key).font(medium(14.0)).color(pal().ink));
            });
            help(ui, what);
        });
    }
    ui.add_space(S3);
}

fn diagnostics(app: &mut JarvisApp, ctx: &egui::Context, team_id: String) -> Option<Dialog> {
    let words = Words::new(&app.prefs.ui_language);
    let text = diagnostics_text(app, &team_id);
    let tv = app.snap.team(&team_id).cloned();
    let mut done = false;
    let mut copy = false;
    let (_, close) = modal(ctx, "diag", WIDE, |ui| {
        head(ui, words.text("Diagnostics"), "");
        ui.colored_label(pal().ochre, words.text("Review the report before sharing. It includes local paths, session IDs and recent errors."));
        body(ui, |ui| {
            if let Some(tv) = &tv {
                ui.add_space(S2);
                ui.label(theme::title(&tv.team().name));
                help(ui, &format!("{} · {}", tr(if tv.launched { "Igång" } else { "Avstängt" }), tr(tv.team().permission_mode.label())));
                ui.add_space(S3);
                ui.label(theme::title(tr_text(format!("Agenter ({})", tv.members.len()))));
                for (n, m) in tv.members.iter().enumerate() {
                    let rt = tv.rt(&m.id);
                    let status = tv.status_of(m);
                    let queued = tv.inbox.get(&m.id).copied().unwrap_or(0);
                    let spend = if m.provider == Provider::OpenCode {
                        tr_text(format!("Kostnad (per användning): ${:.2}", rt.cost_usd))
                    } else {
                        tr("Ingår i abonnemang").to_string()
                    };
                    if n > 0 {
                        ui.separator();
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&m.name).font(medium(14.0)).color(pal().ink));
                        // A quiet agent needs no dot, only its word.
                        if !matches!(status, RunStatus::Idle | RunStatus::Offline) {
                            let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 16.0), egui::Sense::hover());
                            ui.painter().circle_filled(r.center(), 3.5, status_color(status));
                        }
                        ui.label(RichText::new(tr(status.label())).size(14.0).color(if status == RunStatus::Error { pal().red } else { pal().ink2 }));
                    });
                    if status == RunStatus::Error {
                        if let Some(err) = rt.last_error.as_deref().filter(|e| !e.trim().is_empty()) {
                            ui.colored_label(pal().red, tr_text(jarvis_core::supervisor::humanize_error(err)));
                        }
                    }
                    ui.label(small(format!("{} · {}", m.provider.label(), friendly_model(&m.model))));
                    ui.label(small(tr_text(format!(
                        "{} {} · {} tokens · {}{}",
                        rt.turns,
                        tr("turer"),
                        crate::language::tokens(rt.input_tokens + rt.output_tokens),
                        spend,
                        if queued > 0 { format!(" · {queued} {}", tr("i kö")) } else { String::new() }
                    ))));
                }
                ui.add_space(S2);
            }
            theme::fold(RichText::new(words.text("Technical report")).size(14.0).color(pal().ink2)).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(&text).monospace().size(12.0)).selectable(!crate::rtl::has_rtl(&text)));
            });
        });
        ui.add_space(S2);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(primary(&format!("\u{E196} {}", words.text("Copy report")))).clicked() {
                    copy = true;
                }
                if ui.add(secondary(words.text("Close"))).clicked() {
                    done = true;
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

    #[test]
    fn task_status_and_comments_follow_language_changes_without_rewriting_content() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = draft(dir.path(), "");
        let task = h.state().store.tasks(TEAM).unwrap().remove(0);
        h.state().store.add_comment(&task.id, USER, "QA · {time}").unwrap();
        open_task(h.state_mut(), &task);
        h.run_steps(16);
        wait_for_label(&mut h, "Comments (1)");
        for language in Words::languages() {
            h.state_mut().prefs.ui_language = language.id.clone();
            h.run_steps(3);
            let words = Words::new(&language.id);
            let title = words.text("Task #{number}").replace("{number}", &task.number.to_string());
            let count = words.text("Comments ({count})").replace("{count}", "1");
            assert!(h.query_by_label(title.as_str()).is_some(), "{title}");
            assert!(h.query_by_label(count.as_str()).is_some(), "{count}");
            assert!(h.query_by_label("QA · {time}").is_some());
            for (key, status) in [
                ("In progress", TaskStatus::InProgress), ("In review", TaskStatus::Review),
                ("Done", TaskStatus::Done), ("To do", TaskStatus::Todo),
            ] {
                {
                    let button = h.get_by_label(words.text(key));
                    let rect = button.rect();
                    assert!(rect.left() >= 0.0 && rect.right() <= 1100.0, "{} {key} {rect:?}", language.id);
                    button.click();
                }
                h.run_steps(3);
                let Some(Dialog::Task(d)) = &h.state().dialog else { panic!("editor closed while switching status") };
                assert_eq!(d.task.status, status, "{} {key}", language.id);
            }
        }
        assert_eq!(h.state().store.task(&task.id).unwrap().status, TaskStatus::Todo);
    }

    #[test]
    fn unreadable_comment_history_is_reported_instead_of_showing_zero() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = draft(dir.path(), "");
        let task = h.state().store.tasks(TEAM).unwrap().remove(0);
        rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap()
            .execute_batch("ALTER TABLE task_comments RENAME TO unavailable_comments;").unwrap();
        open_task(h.state_mut(), &task);
        h.run_steps(16);
        wait_for_label(&mut h, "Could not load comments.");
        assert!(h.query_by_label("Could not load comments.").is_some());
        assert!(h.query_by_label("Comments (0)").is_none());
        assert!(h.query_by_label("Save").is_some());
    }

    fn wait_for_label(h: &mut Harness<'static, JarvisApp>, text: &str) {
        let start = std::time::Instant::now();
        loop {
            h.run_steps(1);
            if h.query_by_label(text).is_some() {
                return;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(5), "missing {text}");
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
    }

    fn reads(h: &Harness<'static, JarvisApp>) -> usize {
        let Some(Dialog::Task(d)) = &h.state().dialog else { panic!("missing editor") };
        d.history.reads.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[test]
    fn large_task_history_does_not_reload_on_idle_frames() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = draft(dir.path(), "");
        let task = h.state().store.tasks(TEAM).unwrap().remove(0);
        let db = rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap();
        db.execute(
            "WITH RECURSIVE entries(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM entries WHERE n < 1500)
             INSERT INTO task_comments(id, task_id, author, text, created_at)
             SELECT 'comment-' || n, ?1, 'lead', 'Progress report ' || n, n FROM entries",
            [&task.id],
        ).unwrap();
        open_task(h.state_mut(), &task);
        wait_for_label(&mut h, "Comments (1500)");
        h.run_steps(2);
        let before = reads(&h);
        let started = std::time::Instant::now();
        h.run_steps(12);
        let elapsed = started.elapsed();
        let after = reads(&h);
        println!("1500 comments, 12 idle UI steps: {before} warmup reads, {} further reads, {elapsed:?}", after - before);
        assert!(h.query_by_label("Comments (1500)").is_some());
        assert_eq!(after, before, "unchanged history was fetched again");
        assert_eq!(before, 1, "initial load should read the card once");
        assert!(h.query_by_label("Progress report 1500").is_some());
        h.get_by_label("Earlier messages").click();
        wait_for_label(&mut h, "Progress report 1460");
        assert!(h.query_by_label("Progress report 1500").is_none());
        h.get_by_label("Next").click();
        wait_for_label(&mut h, "Progress report 1500");
        assert_eq!(reads(&h), 1, "changing page should serve the already loaded history");
    }

    #[test]
    fn task_history_refreshes_after_local_and_external_comments_and_recovers_from_read_errors() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = draft(dir.path(), "");
        let task = h.state().store.tasks(TEAM).unwrap().remove(0);
        let db = dir.path().join("jarvis.db");
        open_task(h.state_mut(), &task);
        wait_for_label(&mut h, "Comments (0)");
        let Some(Dialog::Task(d)) = &mut h.state_mut().dialog else { panic!("missing editor") };
        d.comment = "From the owner".into();
        h.run_steps(16);
        h.get_by_label("Comment").click();
        wait_for_label(&mut h, "Comments (1)");
        assert!(h.query_by_label("From the owner").is_some());
        let writer = jarvis_core::store::Store::open(&db).unwrap();
        writer.add_comment(&task.id, "lead", "From another connection").unwrap();
        wait_for_label(&mut h, "Comments (2)");
        assert!(h.query_by_label("From another connection").is_some());
        let admin = rusqlite::Connection::open(&db).unwrap();
        admin.execute_batch("ALTER TABLE task_comments RENAME TO offline_history;").unwrap();
        wait_for_label(&mut h, "Could not load comments.");
        assert!(h.query_by_label("Comments (0)").is_none());
        admin.execute_batch("ALTER TABLE offline_history RENAME TO task_comments;").unwrap();
        wait_for_label(&mut h, "Comments (2)");
        assert!(h.query_by_label("Could not load comments.").is_none());
        assert!(h.query_by_label("From the owner").is_some());
    }
}
