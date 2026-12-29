//! Settings: providers, accounts, API keys, migration, templates.

use crate::app::{ConfirmAction, Dialog, JarvisApp, Route, SettingsTab};
use crate::prefs_ui::{beside, column, hairline, in_order};
use crate::theme::{self, *};
use egui::{CornerRadius, RichText};
use jarvis_core::model::*;
use jarvis_core::readiness::Login;

mod account;
pub mod claude;
pub(crate) mod limit_words;
mod recovery;

#[derive(Default)]
pub struct MigrateState {
    pub key_file: String,
    pub result: Vec<String>,
    pub claude: claude::State,
    #[allow(dead_code)]
    pub imported_teams: Vec<String>,
    found: Found,
    scan: Option<std::sync::mpsc::Receiver<Found>>,
    scanned: Option<(std::time::Instant, String)>,
}

/// What Agent Teams AI has on this computer. Reading the folders takes too long for a frame.
#[derive(Default)]
struct Found {
    logins: Vec<jarvis_core::migrate::FoundLogin>,
    teams: Vec<jarvis_core::migrate::FoundTeam>,
    key_file: bool,
}

impl MigrateState {
    /// Looks again every few seconds while the page is open, and at once for another key file.
    fn look(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::{channel, TryRecvError};
        if let Some(scan) = &self.scan {
            match scan.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(found) => self.found = found,
                Err(TryRecvError::Disconnected) => {}
            }
            self.scan = None;
        }
        if self.scanned.as_ref().is_some_and(|(at, file)| at.elapsed().as_secs() < 5 && *file == self.key_file) {
            return;
        }
        let (send, receive) = channel();
        let (file, window) = (self.key_file.clone(), ctx.clone());
        self.scanned = Some((std::time::Instant::now(), file.clone()));
        self.scan = Some(receive);
        std::thread::spawn(move || {
            let found = Found {
                logins: jarvis_core::migrate::detect_logins(),
                teams: jarvis_core::migrate::find_agent_teams_teams(&jarvis_core::migrate::claude_dir()),
                key_file: std::path::Path::new(&file).exists(),
            };
            if send.send(found).is_ok() {
                window.request_repaint();
            }
        });
        ctx.request_repaint_after(std::time::Duration::from_secs(5));
    }
}

/// Helper text under a section: body size, readable line length.
fn intro(ui: &mut egui::Ui, text: &str) {
    ui.scope(|ui| {
        ui.set_max_width(ui.available_width().min(720.0));
        ui.add(egui::Label::new(RichText::new(text).size(14.0).color(pal().ink2)).wrap());
    });
}

/// A button that shows only a picture, with a name for the pointer and for a screen reader.
fn icon_button(ui: &mut egui::Ui, glyph: &str, name: &str) -> egui::Response {
    let button = ui.add(quiet(glyph)).on_hover_text(name);
    theme::accessible(ui, &button, egui::Role::Button, name, button.rect, R_SM);
    button
}

/// A page with nothing in it yet: one sentence and the action right under it.
fn empty_state(ui: &mut egui::Ui, glyph: &str, text: &str, action: &str) -> bool {
    let mut clicked = false;
    ui.add_space(28.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(glyph).size(28.0).color(pal().ink3));
        ui.add_space(6.0);
        ui.label(RichText::new(text).size(16.0).color(pal().ink2));
        ui.add_space(10.0);
        clicked = ui.add(primary(action)).clicked();
    });
    ui.add_space(20.0);
    clicked
}

/// The settings in groups, in the order an owner looks for them.
pub(crate) const GROUPS: [(&str, &[(SettingsTab, &str)]); 4] = [
    ("You and Anton", &[(SettingsTab::General, "General"), (SettingsTab::Voice, "Voice"), (SettingsTab::Memory, "Memory")]),
    ("Computer and phone", &[(SettingsTab::Computer, "Computer"), (SettingsTab::Connections, "Connections")]),
    ("AI and accounts", &[(SettingsTab::Usage, "Usage"), (SettingsTab::Budget, "Budget"), (SettingsTab::Accounts, "Accounts"), (SettingsTab::Providers, "Providers"), (SettingsTab::Keys, "API keys")]),
    ("Teams and app", &[(SettingsTab::Templates, "Templates"), (SettingsTab::Migrate, "Import to Anton"), (SettingsTab::SelfWork, "Anton's own changes"), (SettingsTab::About, "About Anton")]),
];

pub fn settings(app: &mut JarvisApp, ui: &mut egui::Ui, tab: SettingsTab) {
    let words = crate::language::Words::new(&app.prefs.ui_language);
    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, egui::Sense::hover());
    let nav_w = if full.width() > 900. { 254.0 } else { 216.0 };
    let nav = egui::Rect::from_min_max(full.min, egui::pos2(full.left() + nav_w, full.bottom()));
    let body = egui::Rect::from_min_max(egui::pos2(nav.right(), full.top()), full.max);
    ui.painter().vline(nav.right(), full.y_range(), egui::Stroke::new(1.0, pal().rule));
    ui.scope_builder(egui::UiBuilder::new().max_rect(nav.shrink2(egui::vec2(S3, 0.0))).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        egui::ScrollArea::vertical().id_salt("settings-nav").auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(S4);
            ui.label(RichText::new(words.text("Settings")).font(semibold(20.0)).color(pal().ink));
            for (group, items) in GROUPS {
                ui.add_space(S3);
                ui.label(RichText::new(words.text(group)).font(medium(12.0)).color(pal().ink3));
                ui.add_space(S1);
                for (t, label) in items {
                    if nav_item(ui, tab == *t, *t, words.text(label)).clicked() {
                        app.go(Route::Settings(*t));
                    }
                }
            }
            ui.add_space(S4);
        });
    });
    let title = GROUPS.iter().flat_map(|(_, i)| i.iter()).find(|(t, _)| *t == tab).map(|(_, l)| *l).unwrap_or("Settings");
    ui.scope_builder(egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        egui::ScrollArea::vertical().id_salt(("settings-body", title)).auto_shrink([false, false]).show(ui, |ui| {
            let side = if body.width() < 560.0 { 24 } else { 40 };
            egui::Frame::new().inner_margin(egui::Margin { left: side, right: side, top: 24, bottom: 40 }).show(ui, |ui| {
                // A readable measure, never wider than the window. (set_max_width can grow a ui, so take the min.)
                ui.set_max_width(ui.available_width().min(860.0));
                ui.label(heading(words.text(title)));
                ui.add_space(S2);
                match tab {
                    SettingsTab::Providers => providers(app, ui, words),
                    SettingsTab::Accounts => accounts(app, ui, words),
                    SettingsTab::Keys => keys(app, ui, words),
                    SettingsTab::Migrate => {
                        claude::show(app, ui, words);
                        ui.add_space(S4);
                        theme::fold(theme::title(words.text("Import from Agent Teams AI"))).id_salt("agent-teams").show(ui, |ui| migrate(app, ui));
                    }
                    SettingsTab::Templates => templates(app, ui),
                    SettingsTab::SelfWork => crate::selfwork::page(app, ui),
                    SettingsTab::About => about(app, ui),
                    SettingsTab::General => crate::prefs_ui::general(app, ui),
                    SettingsTab::Memory => crate::prefs_ui::memory(app, ui),
                    SettingsTab::Voice => crate::prefs_ui::voice(app, ui),
                    SettingsTab::Computer => crate::prefs_ui::computer(app, ui),
                    SettingsTab::Connections => crate::prefs_ui::connections(app, ui),
                    SettingsTab::Usage => usage(app, ui, words),
                    SettingsTab::Budget => crate::prefs_ui::budget(app, ui),
                }
            });
        });
    });
}

fn nav_item(ui: &mut egui::Ui, on: bool, tab: SettingsTab, label: &str) -> egui::Response {
    use egui_phosphor::regular as icon;
    let glyph = match tab {
        SettingsTab::General => icon::SLIDERS,
        SettingsTab::Voice => icon::MICROPHONE,
        SettingsTab::Memory => icon::DATABASE,
        SettingsTab::Usage => icon::CHART_BAR,
        SettingsTab::Budget => icon::WALLET,
        SettingsTab::Computer => icon::DESKTOP,
        SettingsTab::Connections => icon::PLUG,
        SettingsTab::Providers => icon::CPU,
        SettingsTab::Accounts => icon::USER,
        SettingsTab::Keys => icon::KEY,
        SettingsTab::Templates => icon::SQUARES_FOUR,
        SettingsTab::Migrate => icon::DOWNLOAD,
        SettingsTab::SelfWork => icon::WRENCH,
        SettingsTab::About => icon::INFO,
    };
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
    theme::accessible(ui, &resp, egui::Role::Tab, label, r, theme::R_SM);
    let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
    let p = ui.painter();
    let active = crate::motion::hover(ui.ctx(), resp.id.with("active"), on);
    let fill = theme::mix(theme::mix(pal().page, pal().sunken, h), theme::chosen(), active);
    p.rect_filled(r, egui::CornerRadius::same(theme::R_SM), fill);
    let font = if on { medium(14.0) } else { egui::FontId::proportional(14.0) };
    let ink = if on { pal().ink } else { pal().ink2 };
    p.text(r.left_center()+egui::vec2(19.,0.),egui::Align2::CENTER_CENTER,glyph,egui::FontId::proportional(16.),ink);
    let visible = crate::home::trim_to(p,label,r.width()-44.,font.clone());
    p.text(r.left_center()+egui::vec2(37.,0.),egui::Align2::LEFT_CENTER,visible,font,ink);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, label));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn login_line(
    ui: &mut egui::Ui,
    r: Option<&jarvis_core::readiness::Readiness>,
    waited: f32,
    words: crate::language::Words,
) -> bool {
    let mut retry = false;
    match r {
        None if waited > 12.0 => {
            // A check that hangs must not look like one that is working.
            pill(ui, pal().ochre, words.text("Not responding"));
            ui.label(small(words.text("No response after 12 seconds. The app may be updating or waiting for sign-in.")));
            retry = ui.add(secondary(&format!("\u{E036} {}", words.text("Try again")))).clicked();
        }
        None => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(16.0).color(pal().ink2));
                ui.label(RichText::new(words.text("Checking")).size(14.0).color(pal().ink2));
            });
        }
        Some(r) if !r.installed => {
            pill(ui, pal().red, words.text("Not installed"));
            let hint = jarvis_core::readiness::install_hint(r.provider);
            if r.provider == Provider::Antigravity {
                ui.label(small(words.text("Install Google Antigravity, run {install}, then open {app} to sign in.")
                    .replace("{install}", "agy install")
                    .replace("{app}", "agy")));
            } else if let Some(command) = hint.strip_prefix("Installera: ") {
                ui.horizontal_wrapped(|ui| {
                    ui.label(small(words.text("Install")));
                    ui.label(RichText::new(command).monospace().size(12.0).color(pal().ink2));
                });
            } else {
                ui.label(small(hint));
            }
        }
        Some(r) => {
            ui.horizontal_wrapped(|ui| {
                match &r.login {
                    Login::SignedIn(who) => {
                        // Nothing to do here, so it is said without a colour.
                        let mut state = words.text("Signed in").to_owned();
                        if !who.is_empty() && who != "inloggad" {
                            state = format!("{state} · {}", jarvis_core::supervisor::one_line(who, 60));
                        }
                        ui.add(egui::Label::new(RichText::new(state).size(14.0).color(pal().ink2)).wrap());
                    }
                    Login::SignedOut(why) => {
                        pill(ui, pal().ochre, words.text("Signed out"));
                        if !why.is_empty() && why != "Inte inloggad" {
                            ui.label(small(jarvis_core::supervisor::one_line(why, 80)));
                        }
                    }
                    Login::Unknown(why) => {
                        pill(ui, pal().gray, words.text("Sign-in status unknown"));
                        let message = match why.as_str() {
                            "Kunde inte läsa inloggningen" => words.text("Could not read sign-in status."),
                            "Svarade inte i tid" => words.text("Not responding"),
                            other => other,
                        };
                        ui.label(small(jarvis_core::supervisor::one_line(message, 80)));
                    }
                }
            });
        }
    }
    retry
}

fn usage(app: &mut JarvisApp, ui: &mut egui::Ui, words: crate::language::Words) {
    let w = ui.available_width().min(980.0);
    ui.set_max_width(w);
    ui.set_width(w);
    if !app.quotas_checked_once && !*app.checking_quotas.lock().unwrap() {
        app.check_quotas();
    }
    crate::accounts::stored(app, now_ms());
    let busy = *app.checking_quotas.lock().unwrap();
    let mut refresh = false;
    let id = ui.scope_id().with("usage-head");
    beside(ui, id, |ui| intro(ui, words.text("Remaining quota and monthly usage for each account.")), |ui| in_order(ui, id.with("actions"), |ui| {
        let action = format!("\u{E036} {}", words.text("Refresh"));
        if ui.add_enabled(!busy, secondary(&action)).clicked() {
            refresh = true;
            app.check_quotas();
        }
        if busy {
            ui.label(small(words.text("Checking quotas…")));
            ui.add(egui::Spinner::new().size(16.0).color(pal().ink2));
        }
    }));
    if ui.link(words.text("Choose the order, pause an account or use a saved reset under Subscriptions.")).clicked() {
        app.go(Route::Accounts);
    }
    ui.add_space(S3);
    let spend_rows = app.snap.spend.clone();
    let now = jarvis_core::model::now_ms();

    if app.prefs.budget_month_usd > 0.0 {
        let total_spend: f64 = spend_rows.iter().map(|r| r.cost_usd).sum();
        let rem = ((1.0 - total_spend / app.prefs.budget_month_usd) * 100.0).clamp(0.0, 100.0).round() as u8;
        let synthetic = jarvis_core::quota::QuotaWindow {
            label: words.text("Monthly budget across services · {spent} of {total}")
                .replace("{spent}", &format!("${total_spend:.2}"))
                .replace("{total}", &format!("${:.0}", app.prefs.budget_month_usd)),
            remaining_pct: Some(rem),
            resets_at_ms: None,
            status: String::new(),
        };
        quota_bar(ui, &synthetic, now, words);
        ui.add_space(S3);
    }

    for p in Provider::ALL {
        ui.label(RichText::new(p.label()).font(semibold(20.0)).color(pal().ink));
        ui.add_space(S1);

        let mut list: Vec<(Option<String>, String)> = vec![(None, words.text("Default").into())];
        for a in app.snap.accounts.iter().filter(|a| a.provider == p) {
            list.push((Some(a.id.clone()), a.name.clone()));
        }

        for (i, (acc_id, acc_name)) in list.into_iter().enumerate() {
            if i > 0 {
                hairline(ui);
            }
            let q = app.quota_of(p, acc_id.as_deref());
            let r = app.readiness_of(p, acc_id.as_deref());
            let agents_using: usize = app
                .snap
                .teams
                .iter()
                .map(|t| {
                    t.members
                        .iter()
                        .filter(|m| m.provider == p && m.account_id == acc_id)
                        .count()
                })
                .sum();
            let acc_key = acc_id.as_deref().unwrap_or("");
            let month_tokens: i64 = spend_rows
                .iter()
                .filter(|s| s.provider == p.as_str() && s.account == acc_key)
                .map(|s| s.tokens)
                .sum();
            let month_cost: f64 = spend_rows
                .iter()
                .filter(|s| s.provider == p.as_str() && s.account == acc_key && !s.model.starts_with("opencode-go/"))
                .map(|s| s.cost_usd)
                .sum();

            ui.horizontal_wrapped(|ui| {
                ui.label(theme::title(&acc_name));
                if let Some(plan) = q.as_ref().and_then(|x| x.plan.as_deref()) {
                    ui.label(small(plan));
                }
                if r.as_ref().is_some_and(|rd| !rd.installed) {
                    pill(ui, pal().red, words.text("Not installed"));
                } else if crate::accounts::signed_out(app, p, acc_id.as_deref()) {
                    pill(ui, pal().ochre, words.text("Signed out"));
                }
            });

            let windows = q.as_ref().map(|x| x.windows.as_slice()).unwrap_or(&[]);
            for w in windows {
                quota_bar(ui, w, now, words);
            }
            if windows.is_empty() {
                let note = q
                    .as_ref()
                    .and_then(|x| x.note.as_deref())
                    .map(|stored| limit_words::note(words, stored))
                    .unwrap_or(if p == Provider::OpenCode {
                        words.text("Go quotas appear after you add your key.")
                    } else {
                        words.text("Appears after the next turn on this account.")
                    });
                intro(ui, note);
            }
            account_state(app, ui, p, acc_id.as_deref(), words, false);
            // The less important numbers share one line.
            let mut meta = Vec::new();
            if agents_using > 0 {
                meta.push(format!("{} · {agents_using}", words.text("Agents")));
            }
            if month_tokens > 0 {
                meta.push(words.text("Tokens this month · {count}").replace("{count}", &crate::language::tokens(month_tokens)));
            }
            if p == Provider::OpenCode && month_cost > 0.0001 {
                meta.push(words.text("{cost} this month").replace("{cost}", &format!("${month_cost:.2}")));
            }
            if let Some(time) = q.as_ref().and_then(|q| chrono::DateTime::from_timestamp_millis(q.checked_at_ms)) {
                let checked = time.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string();
                meta.push(words.text("Checked {time}").replace("{time}", &checked));
            }
            if !meta.is_empty() {
                ui.add(egui::Label::new(small(meta.join("   "))).wrap());
            }
        }
        ui.add_space(S4);
    }
    crate::subscriptions::overview(app, ui, refresh);
}

/// What the scheduler knows about an account: used up until when, signed out, or room left.
fn account_state(app: &JarvisApp, ui: &mut egui::Ui, p: Provider, account: Option<&str>, words: crate::language::Words, room: bool) {
    use jarvis_core::supervisor::accounts::{status, Status};
    let now = now_ms();
    match status(&app.store, p, account, now) {
        Status::Full(until) => {
            ui.colored_label(pal().ochre, words.text("Quota exhausted. Affected tasks wait for a reset."));
            // The limit above can already say when.
            let told = !room && app.quota_of(p, account).is_some_and(|q| q.windows.iter().any(|w| w.resets_at_ms == Some(until)));
            if !told { ui.label(small(limit_words::reset(words, until, now))); }
        }
        Status::SignedOut if room => { ui.colored_label(pal().ochre, words.text("Signed out")); }
        Status::Open(Some(left)) if room => {
            ui.label(small(words.text("{percent}% remaining").replace("{percent}", &left.to_string())));
        }
        Status::Open(_) | Status::SignedOut => {}
    }
}

/// One limit on one line: its name, a bar, how much is left and when it fills up again. Without
/// room for that, the bar gets a line of its own. A passed reset hides the old percentage.
pub(crate) fn quota_bar(ui: &mut egui::Ui, w: &jarvis_core::quota::QuotaWindow, now: i64, words: crate::language::Words) {
    let name = limit_words::window(words, &w.label);
    let expired = w.resets_at_ms.is_some_and(|ts| ts <= now);
    let left = w.remaining_pct.filter(|_| !expired);
    let (state, ink) = match left {
        Some(left) => (words.text("{percent}% remaining").replace("{percent}", &left.to_string()), if left < 15 { pal().red } else { pal().ink }),
        None if expired => (words.text("Reset. Updates on the next turn.").to_owned(), pal().ink2),
        None => match jarvis_core::quota::status_label_sv(&w.status) {
            Some("Inom gränsen") => (words.text("Within limit").to_owned(), pal().ink),
            Some("Nära gränsen") => (words.text("Near limit").to_owned(), pal().ink),
            Some("Gränsen nådd") => (words.text("Limit reached").to_owned(), pal().red),
            _ if w.status.is_empty() => (words.text("Unknown status").to_owned(), pal().ink2),
            _ => (w.status.clone(), pal().ink2),
        },
    };
    let reset = w.resets_at_ms.filter(|_| !expired).map(|ts| limit_words::reset(words, ts, now)).unwrap_or_default();
    let bar = |ui: &mut egui::Ui, width: f32, left: u8| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 6.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(3), pal().sunken);
        if left > 0 {
            let fill = egui::Rect::from_min_size(rect.min, egui::vec2((rect.width() * f32::from(left.min(100)) / 100.0).max(4.0), rect.height()));
            ui.painter().rect_filled(fill, CornerRadius::same(3), if left < 15 { pal().red } else { pal().green });
        }
    };
    let measure = |ui: &egui::Ui, text: &str, font: egui::FontId| ui.painter().layout_no_wrap(text.to_owned(), font, pal().ink).size().x + 2.0;
    let first = measure(ui, &name, egui::FontId::proportional(14.0)).max(180.0);
    let second = measure(ui, &state, medium(14.0)).max(100.0);
    let third = measure(ui, &reset, egui::FontId::proportional(12.0)).max(200.0);
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 20.0;
        let room = ui.available_width() - first - second - third - 3.0 * S3;
        let label = RichText::new(name.as_str()).size(14.0).color(pal().ink);
        let state = RichText::new(state).font(medium(14.0)).color(ink);
        if room >= 60.0 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = S3;
                column(ui, first, label);
                if let Some(left) = left {
                    bar(ui, room, left);
                }
                column(ui, second, state);
                if !reset.is_empty() {
                    ui.label(small(reset));
                }
            });
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(label);
            ui.label(state);
        });
        if let Some(left) = left {
            bar(ui, ui.available_width(), left);
        }
        if !reset.is_empty() {
            ui.label(small(reset));
        }
    });
}

fn providers(app: &mut JarvisApp, ui: &mut egui::Ui, words: crate::language::Words) {
    if app.readiness.lock().unwrap().is_empty() && !*app.checking.lock().unwrap() {
        app.check_providers();
    }
    let id = ui.scope_id().with("providers-head");
    beside(ui, id, |ui| intro(ui, words.text("Anton checks which AI services are installed and signed in.")), |ui| in_order(ui, id.with("actions"), |ui| {
        let busy = *app.checking.lock().unwrap();
        if busy {
            ui.add(egui::Spinner::new().size(16.0).color(pal().ink2));
            ui.label(RichText::new(words.text("Checking")).size(14.0).color(pal().ink2));
        } else if ui.add(secondary(&format!("\u{E036} {}", words.text("Check again")))).clicked() {
            app.readiness.lock().unwrap().clear();
            app.check_providers();
        }
    }));
    ui.add_space(S3);
    for (i, p) in Provider::ALL.into_iter().enumerate() {
        if i > 0 {
            hairline(ui);
        }
        let r = app.readiness_of(p, None);
        let waited = app.check_started.elapsed().as_secs_f32();
        let note = match p {
            Provider::Claude => words.text("Use your Claude subscription for planning and review."),
            Provider::Codex => words.text("Codex uses your ChatGPT account. Access depends on the agent’s permissions."),
            Provider::OpenCode => words.text("OpenCode supports DeepSeek Flash and OpenRouter. Sign in or add a key under API keys."),
            Provider::Antigravity => words.text("When you select Antigravity, Gemini 4 Neon plans and reviews tasks for coding teams."),
        };
        let mut retry = false;
        let id = ui.scope_id().with(("provider", p.as_str()));
        beside(ui, id, |ui| {
            let name = ui.label(theme::title(p.label()));
            // Where it is installed and which version, for the few times that matters.
            let about: Vec<&str> = r.iter().flat_map(|r| [r.version.as_deref(), r.path.as_deref()]).flatten().collect();
            if !about.is_empty() {
                name.on_hover_text(about.join("\n"));
            }
            retry = login_line(ui, r.as_ref(), waited, words);
            intro(ui, note);
        }, |ui| {
            if r.as_ref().is_some_and(|r| r.installed) && ui.add(secondary(words.text("Sign in…"))).clicked() {
                app.login(p, None);
            }
        });
        if retry {
            check_again(app);
        }
    }
}

/// Forgets a check that hangs and starts over.
fn check_again(app: &mut JarvisApp) {
    app.readiness.lock().unwrap().clear();
    *app.checking.lock().unwrap() = false;
    app.check_providers();
}

fn accounts(app: &mut JarvisApp, ui: &mut egui::Ui, words: crate::language::Words) {
    let add = format!("+ {}", words.text("Add account"));
    let id = ui.scope_id().with("accounts-head");
    beside(ui, id, |ui| intro(ui, words.text("Add multiple accounts for the same service and choose one for each agent.")), |ui| {
        if !app.snap.accounts.is_empty() && ui.add(primary(&add)).clicked() {
            app.dialog = Some(Dialog::AddAccount { name: String::new(), provider: Provider::Claude });
        }
    });
    ui.add_space(S3);
    ui.label(theme::title(words.text("Default")));
    intro(ui, words.text("Your usual sign-in for each service. New conversations start on the account whose quota resets first, unless you choose one for the agent."));
    let list = app.snap.accounts.clone();
    if list.is_empty() && empty_state(ui, "\u{E4C2}", words.text("No extra accounts yet."), &add) {
        app.dialog = Some(Dialog::AddAccount { name: String::new(), provider: Provider::Claude });
    }
    for a in list {
        let r = app.readiness_of(a.provider, Some(&a.id));
        let used: usize = app.snap.teams.iter().map(|t| t.members.iter().filter(|m| m.account_id.as_deref() == Some(&a.id)).count()).sum();
        let waited = app.check_started.elapsed().as_secs_f32();
        let id = ui.scope_id().with(("account", &a.id));
        let mut retry = false;
        hairline(ui);
        beside(ui, id, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::title(&a.name)).on_hover_text(&a.config_dir);
                ui.label(small(a.provider.label()));
                if used > 0 {
                    ui.label(small(format!("{} · {used}", words.text("Agents"))));
                }
            });
            retry = login_line(ui, r.as_ref(), waited, words);
        }, |ui| in_order(ui, id.with("actions"), |ui| {
            if icon_button(ui, "\u{E036}", words.text("Check again")).clicked() {
                app.readiness.lock().unwrap().remove(&format!("{}:{}", a.provider.as_str(), a.id));
                app.check_providers();
            }
            if ui.add(secondary(words.text("Sign in…"))).clicked() {
                app.login(a.provider, Some(&a));
            }
            if icon_button(ui, "\u{E4A6}", words.text("Remove account")).clicked() {
                app.dialog = Some(Dialog::Confirm {
                    title: words.text("Remove {account}?").replace("{account}", &a.name),
                    body: words.text("Agents switch to the default account. Sign-in files stay on this computer. If a coding team uses this account for reviews, pending reviews restart.").into(),
                    action: ConfirmAction::DeleteAccount(a.id.clone()),
                });
            }
        }));
        account_state(app, ui, a.provider, Some(&a.id), words, true);
        if retry {
            check_again(app);
        }
    }
}

pub fn add_account_dialog(app: &mut JarvisApp, ctx: &egui::Context, mut name: String, mut provider: Provider) -> Option<Dialog> {
    let words = crate::language::Words::new(&app.prefs.ui_language);
    let mut save = false;
    let mut cancel = false;
    let (_, leave) = crate::dialogs::modal(ctx, "add-account", crate::dialogs::NARROW, |ui| {
        crate::dialogs::head(ui, words.text("Add account"), words.text("Anton keeps each account’s sign-in files in a separate folder. Saving opens a sign-in window."));
        crate::dialogs::body(ui, |ui| {
            ui.add_space(8.0);
            crate::dialogs::provider_picker(ui, &mut provider);
            crate::dialogs::line(ui, words.text("Name"), &mut name, words.text("For example, Work"));
        });
        (save, cancel) = crate::dialogs::footer_why(ui, words, words.text("Save and sign in"), !name.trim().is_empty(), words.text("Enter an account name first."));
    });
    if cancel || leave {
        return None;
    }
    if save {
        let result = account::save(&app.store, &app.data_dir, &name, provider, words);
        if let Some(a) = app.act(result) {
            app.login(provider, Some(&a));
            app.dirty = true;
            app.refresh();
            app.check_providers();
            return None;
        }
    }
    Some(Dialog::AddAccount { name, provider })
}

fn keys(app: &mut JarvisApp, ui: &mut egui::Ui, words: crate::language::Words) {
    let add = format!("+ {}", words.text("Add key"));
    let id = ui.scope_id().with("keys-head");
    beside(ui, id, |ui| intro(ui, words.text("Anton encrypts keys for your Windows account and displays only a masked value.")), |ui| {
        if !app.snap.secrets.is_empty() && ui.add(primary(&add)).clicked() {
            app.dialog = Some(Dialog::AddKey { name: String::new(), value: String::new(), share: false });
        }
    });
    ui.add_space(8.0);
    let list = app.snap.secrets.clone();
    if list.is_empty() && empty_state(
        ui,
        "\u{E2D6}",
        &words.text("No keys saved yet. Add one or use {import}.").replace("{import}", words.text("Import to Anton")),
        &add,
    ) {
        app.dialog = Some(Dialog::AddKey { name: String::new(), value: String::new(), share: false });
    }
    for (i, k) in list.into_iter().enumerate() {
        if i > 0 {
            hairline(ui);
        }
        let id = ui.scope_id().with(("key", &k.id));
        beside(ui, id, |ui| {
            ui.add(egui::Label::new(RichText::new(&k.name).monospace().size(14.0).color(pal().ink)).wrap());
            let from = if k.source == "manuellt" { words.text("Added manually").to_owned() } else { format!("{} · {}", words.text("Source"), k.source) };
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&k.masked).monospace().size(12.0).color(pal().ink2));
                ui.label(small(from));
            });
            if let Some(notice) = billing_notice(words, &k.name) {
                ui.add(egui::Label::new(RichText::new(notice).size(14.0).color(pal().ochre)).wrap());
            }
        }, |ui| in_order(ui, id.with("actions"), |ui| {
            let mut share = k.share;
            if ui.checkbox(&mut share, words.text("Share with agents")).changed() {
                let id = k.id.clone();
                app.save_click(move |s| s.set_secret_share(&id, share), |_| {});
            }
            if icon_button(ui, "\u{E4A6}", words.text("Remove key")).clicked() {
                app.dialog = Some(Dialog::Confirm {
                    title: words.text("Remove {key}?").replace("{key}", &k.name),
                    body: words.text("This removes the key from Anton.").into(),
                    action: ConfirmAction::DeleteKey(k.id.clone()),
                });
            }
        }));
    }
}

// Match the exact name passed to put_secret, including when pasted with spaces.
fn billing_notice(words: crate::language::Words, name: &str) -> Option<&'static str> {
    jarvis_core::secrets::changes_billing(name.trim())
        .then(|| words.text("Agents use a shared key instead of your subscription, billed for each use, only while “Other API keys” is set to Automatic under Subscriptions."))
}

#[test]
fn billing_warning_uses_the_saved_name_and_selected_language() {
    let en = crate::language::Words::new("en");
    let sv = crate::language::Words::new("sv");
    let notice = billing_notice(en, "OPENAI_API_KEY").expect("billing warning");
    assert_eq!(billing_notice(en, "  OPENAI_API_KEY  "), Some(notice));
    assert!(billing_notice(sv, "OPENAI_API_KEY").unwrap().contains("abonnemang"));
    assert_eq!(billing_notice(en, "PROJECT_TAG"), None);
}

pub fn add_key_dialog(app: &mut JarvisApp, ctx: &egui::Context, mut name: String, mut value: String, mut share: bool) -> Option<Dialog> {
    let words = crate::language::Words::new(&app.prefs.ui_language);
    let mut save = false;
    let mut cancel = false;
    let (_, leave) = crate::dialogs::modal(ctx, "add-key", crate::dialogs::NARROW, |ui| {
        crate::dialogs::head(ui, words.text("Add API key"), "");
        let valid = crate::dialogs::body(ui, |ui| {
            crate::dialogs::line(ui, words.text("Key name"), &mut name, words.text("For example, DEEPSEEK_API_KEY or EMAIL_PASSWORD"));
            let valid = jarvis_core::secrets::validate_env_name(&name).is_ok();
            if !valid && !name.trim().is_empty() {
                ui.colored_label(pal().red, words.text("Use an environment variable name such as DEEPSEEK_API_KEY."));
            }
            let label = crate::dialogs::field(ui, words.text("Value"));
            let resp = ui.add(egui::TextEdit::singleline(&mut value).password(true).desired_width(f32::INFINITY)).labelled_by(label);
            crate::text_menu::attach_secret(resp, &mut value);
            ui.add_space(12.0);
            ui.checkbox(&mut share, words.text("Share this key with agents when they run"));
            if let Some(notice) = billing_notice(words, &name) {
                ui.colored_label(pal().ochre, notice);
            }
            valid
        });
        let why = if name.trim().is_empty() {
            words.text("Enter a name and a value.")
        } else if value.trim().is_empty() {
            words.text("Enter a value.")
        } else {
            words.text("Correct the key name first.")
        };
        (save, cancel) = crate::dialogs::footer_why(ui, words, words.text("Save encrypted"), valid && !value.trim().is_empty(), why);
    });
    if cancel || leave {
        return None;
    }
    if save {
        let r = jarvis_core::secrets::seal(value.trim()).and_then(|sealed| {
            app.store.put_secret(name.trim(), &sealed, &jarvis_core::secrets::mask(value.trim()), share, "manuellt")
        });
        if app.act(r).is_some() {
            app.toast(words.text("Key saved and encrypted."));
            return None;
        }
    }
    Some(Dialog::AddKey { name, value, share })
}

fn migrate(app: &mut JarvisApp, ui: &mut egui::Ui) {
    intro(ui, crate::language::tr("Ta med dig allt från Agent Teams AI. Inget i Agent Teams AI ändras eller tas bort."));
    ui.add_space(S3);
    if app.migrate.key_file.is_empty() {
        app.migrate.key_file = jarvis_core::migrate::claude_dir().join("api-keys.json").display().to_string();
    }
    app.migrate.look(ui.ctx());
    // 1. Sign-ins.
    ui.scope(|ui| {
        ui.label(theme::title(crate::language::tr("Inloggningar")));
        intro(ui, crate::language::tr("Claude, Codex och OpenCode sparar inloggningen i sina egna mappar. Anton använder samma mappar via kontot Standard, så de följer med automatiskt."));
        for l in &app.migrate.found.logins {
            ui.horizontal(|ui| {
                column(ui, 120.0, RichText::new(l.provider.label()).size(14.0).color(pal().ink));
                ui.label(RichText::new(crate::language::tr(if l.found { "Hittad" } else { "Saknas" })).size(14.0).color(pal().ink2)).on_hover_text(&l.place);
            });
        }
    });
    ui.add_space(S4);
    // 2. API keys.
    ui.scope(|ui| {
        ui.label(theme::title(crate::language::tr("API-nycklar")));
        intro(ui, crate::language::tr("Läser Agent Teams AI:s nyckelfil, dekrypterar den lokalt och låser nycklarna med ditt Windows-konto. Värdena visas aldrig."));
        ui.horizontal_wrapped(|ui| {
            let width = ui.available_width().min(460.0);
            let resp = ui.add(egui::TextEdit::singleline(&mut app.migrate.key_file).desired_width(width));
            crate::text_menu::attach(resp, &mut app.migrate.key_file);
            if ui.add(secondary("Välj fil…")).clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file() {
                    app.migrate.key_file = p.display().to_string();
                }
            }
        });
        let exists = app.migrate.found.key_file;
        if !exists && app.migrate.scan.is_none() {
            ui.label(RichText::new(crate::language::tr("Ingen nyckelfil här. Om du inte sparat nycklar i Agent Teams AI finns inget att flytta.")).size(14.0).color(pal().ink2));
        }
        if ui.add_enabled(exists, secondary("Importera nycklar")).on_disabled_hover_text(crate::language::tr("Hittar ingen nyckelfil på den platsen")).clicked() {
            let src = jarvis_core::migrate::KeySources::from_machine();
            match jarvis_core::migrate::read_agent_teams_keys(std::path::Path::new(&app.migrate.key_file), &src) {
                Ok(r) => {
                    let mut lines = vec![];
                    for k in r.keys {
                        let share = !jarvis_core::secrets::changes_billing(&k.name);
                        let res = jarvis_core::secrets::seal(&k.value)
                            .and_then(|s| app.store.put_secret(&k.name, &s, &jarvis_core::secrets::mask(&k.value), share, "Agent Teams AI"));
                        lines.push(match res {
                            Ok(()) => format!("\u{E182} {}", k.name),
                            Err(e) => format!("\u{E4F8} {}: {}", k.name, crate::language::tr_text(crate::app::explain(&e))),
                        });
                    }
                    lines.extend(r.failed.into_iter().map(|f| format!("\u{E4F8} {f}")));
                    if lines.is_empty() {
                        lines.push("Filen innehöll inga nycklar.".into());
                    }
                    app.migrate.result = lines;
                    app.dirty = true;
                }
                Err(e) => app.migrate.result = vec![format!("\u{E4F8} {e:#}")],
            }
        }
        for l in &app.migrate.result {
            ui.label(RichText::new(l).color(if l.starts_with('\u{E182}') { pal().green } else if l.starts_with('\u{E4F8}') { pal().red } else { pal().ink2 }));
        }
    });
    ui.add_space(S4);
    // 3. Teams.
    ui.scope(|ui| {
        ui.label(theme::title(crate::language::tr("Team")));
        let found = app.migrate.found.teams.clone();
        if found.is_empty() && app.migrate.scan.is_none() {
            ui.label(small(crate::language::tr("Hittade inga team från Agent Teams AI.")));
        }
        for f in found {
            let exists = app.snap.teams.iter().any(|t| t.team().name.eq_ignore_ascii_case(&f.name));
            let about = crate::language::tr_text(format!("{} medlemmar · {}", f.members.len(), if f.project_path.is_empty() { "ingen mapp" } else { &f.project_path }));
            let id = ui.scope_id().with(("found-team", &f.name, &f.project_path));
            beside(ui, id, |ui| {
                ui.label(RichText::new(&f.name).size(14.0).color(pal().ink));
                ui.add(egui::Label::new(small(about)).truncate());
            }, |ui| {
                if exists {
                    ui.label(RichText::new(crate::language::tr("Finns i Anton")).size(14.0).color(pal().ink2));
                } else if ui.add(secondary("Importera")).clicked() {
                    match import_found_team(app, &f) {
                        Ok(id) => {
                            app.toast(format!("{} är importerat", f.name));
                            app.go(Route::Team(id));
                        }
                        Err(e) => app.toast_err(crate::app::explain(&e)),
                    }
                }
            });
        }
    });
}

pub fn import_found_team(app: &mut JarvisApp, f: &jarvis_core::migrate::FoundTeam) -> anyhow::Result<String> {
    let team = Team {
        id: new_id(),
        name: f.name.clone(),
        description: "Importerat från Agent Teams AI".into(),
        project_path: f.project_path.clone(),
        permission_mode: PermissionMode::Auto,
        isolate_plugins: false,
        created_at: now_ms(),
    };
    let (mut lead, _) = f.lead.to_member(&team.id, 0);
    lead.is_lead = true;
    lead.name = "lead".into();
    let mut members = vec![lead];
    for (i, p) in f.members.iter().enumerate() {
        members.push(p.to_member(&team.id, i as i64 + 1).0);
    }
    app.store.create_team(&team, &members)?;
    app.used_project(&team.project_path);
    app.dirty = true;
    Ok(team.id)
}

fn templates(app: &mut JarvisApp, ui: &mut egui::Ui) {
    intro(ui, crate::language::tr("Mallar sparar roller, modeller och instruktioner. Skapa ett team från en mall, eller spara ett team som mall från teamets Mer-meny."));
    ui.add_space(S3);
    for (i, t) in app.snap.templates.clone().into_iter().enumerate() {
        if i > 0 {
            hairline(ui);
        }
        let id = ui.scope_id().with(("template", &t.id));
        beside(ui, id, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::title(&t.name));
                if t.builtin {
                    ui.label(small(crate::language::tr("Inbyggd")));
                }
            });
            intro(ui, crate::language::tr(&t.description));
            let names: Vec<&str> = std::iter::once(crate::language::tr("Lead")).chain(t.members.iter().map(|m| m.name.as_str())).collect();
            ui.add(egui::Label::new(small(names.join(" · "))).wrap());
        }, |ui| in_order(ui, id.with("actions"), |ui| {
            if ui.add(secondary("Skapa team")).clicked() {
                crate::dialogs::open_new_team_with(app, crate::dialogs::Source::Template);
                if let Some(Dialog::NewTeam(st)) = &mut app.dialog {
                    st.template_id = t.id.clone();
                    st.name = t.name.clone();
                    st.members = t.members.clone();
                    st.lead_prompt = t.lead_prompt.clone();
                }
            }
            if !t.builtin && icon_button(ui, "\u{E4A6}", crate::language::tr("Ta bort mallen")).clicked() {
                app.dialog = Some(Dialog::Confirm { title: format!("Ta bort mallen {}?", t.name), body: "Team som skapats från mallen påverkas inte.".into(), action: ConfirmAction::DeleteTemplate(t.id.clone()) });
            }
        }));
    }
}

fn about(app: &mut JarvisApp, ui: &mut egui::Ui) {
    ui.scope(|ui| {
        ui.label(theme::title(format!("Anton {}", env!("CARGO_PKG_VERSION"))));
        intro(ui, crate::language::tr("Din personliga assistent för AI-team. Allt körs lokalt på din dator."));
        intro(ui, crate::language::tr("Så fungerar det: Anton startar varje agent lokalt på datorn bara när den har nya meddelanden. Agenterna samordnar arbetet och uppdaterar tavlan åt dig. Stänger du Anton stoppas alla agenter."));
        hairline(ui);
        let data = app.data_dir.display().to_string();
        ui.horizontal_wrapped(|ui| {
            ui.label(crate::language::tr("Datamapp:"));
            ui.label(RichText::new(&data).monospace().size(12.0).color(pal().ink2));
            if ui.add(ghost("Öppna")).clicked() {
                app.open_folder(&data);
            }
        });
        ui.horizontal_wrapped(|ui| {
            let kit_label = ui.label(crate::language::tr("Mapp med profiler:"));
            let kit_id = egui::Id::unique("about-kit-path");
            let mut kit: String = ui.data_mut(|d| d.get_temp::<String>(kit_id)).unwrap_or_else(|| app.agent_kit_path());
            let width = ui.available_width().clamp(160.0, 360.0);
            let resp = ui.add(egui::TextEdit::singleline(&mut kit).desired_width(width)).labelled_by(kit_label.id);
            let resp = crate::text_menu::attach(resp, &mut kit);
            if resp.has_focus() || resp.changed() {
                ui.data_mut(|d| d.insert_temp(kit_id, kit.clone()));
            } else {
                ui.data_mut(|d| d.remove_temp::<String>(kit_id));
            }
            if resp.lost_focus() || (resp.changed() && !resp.has_focus()) {
                app.save_click(move |s| s.set_meta("agent_kit_path", &kit), |_| {});
                ui.data_mut(|d| d.remove_temp::<String>(kit_id));
            }
        });
    });
    hairline(ui);
    recovery::show(app, ui);
}
