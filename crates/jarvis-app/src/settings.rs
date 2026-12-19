//! Settings: providers, accounts, API keys, migration, templates.

use crate::app::{ConfirmAction, Dialog, JarvisApp, Route, SettingsTab};
use crate::theme::{self, *};
use egui::{CornerRadius, RichText};
use jarvis_core::model::*;
use jarvis_core::readiness::Login;

mod account;
mod limit_words;
mod recovery;

#[derive(Default)]
pub struct MigrateState {
    pub key_file: String,
    pub result: Vec<String>,
    #[allow(dead_code)]
    pub imported_teams: Vec<String>,
}

/// Helper text under a section: body size, readable line length.
fn intro(ui: &mut egui::Ui, text: &str) {
    ui.scope(|ui| {
        ui.set_max_width(ui.available_width().min(720.0));
        ui.add(egui::Label::new(RichText::new(text).size(14.0).color(pal().ink2)).wrap());
    });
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
    ("You and Anton", &[(SettingsTab::General, "General"), (SettingsTab::Voice, "Voice"), (SettingsTab::Memory, "Memory"), (SettingsTab::Usage, "Usage"), (SettingsTab::Budget, "Budget")]),
    ("Computer and phone", &[(SettingsTab::Computer, "Computer"), (SettingsTab::Connections, "Connections")]),
    ("AI and accounts", &[(SettingsTab::Providers, "Providers"), (SettingsTab::Accounts, "Accounts"), (SettingsTab::Keys, "API keys")]),
    ("Teams and app", &[(SettingsTab::Templates, "Templates"), (SettingsTab::Migrate, "Import from Agent Teams AI"), (SettingsTab::About, "About Anton")]),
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
            ui.label(RichText::new(words.text("Settings")).font(semibold(24.0)).color(pal().ink));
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
            egui::Frame::new().inner_margin(egui::Margin { left: 40, right: 40, top: 24, bottom: 40 }).show(ui, |ui| {
                // A readable measure, never wider than the window. (set_max_width can grow a ui, so take the min.)
                ui.set_max_width(ui.available_width().min(860.0));
                ui.label(RichText::new(words.text(title)).font(semibold(28.0)).color(pal().ink));
                ui.add_space(S4);
                match tab {
                    SettingsTab::Providers => providers(app, ui, words),
                    SettingsTab::Accounts => accounts(app, ui, words),
                    SettingsTab::Keys => keys(app, ui, words),
                    SettingsTab::Migrate => migrate(app, ui),
                    SettingsTab::Templates => templates(app, ui),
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
        SettingsTab::About => icon::INFO,
    };
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
    theme::accessible(ui, &resp, egui::Role::Tab, label, r, theme::R_SM);
    let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
    let p = ui.painter();
    let active = crate::motion::hover(ui.ctx(), resp.id.with("active"), on);
    let tint = theme::mix(pal().page, pal().accent_ink, 0.11);
    let fill = theme::mix(theme::mix(pal().page, pal().sunken, h), tint, active);
    p.rect_filled(r, egui::CornerRadius::same(theme::R_SM), fill);
    let font = if on { medium(14.0) } else { egui::FontId::proportional(14.0) };
    let ink = if on { pal().accent_ink } else { pal().ink2 };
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
            ui.horizontal_wrapped(|ui| {
                pill(ui, pal().ochre, words.text("Not responding"));
                ui.label(small(words.text("No response after 12 seconds. The app may be updating or waiting for sign-in.")));
                retry = ui.add(secondary(&format!("\u{E036} {}", words.text("Try again")))).clicked();
            });
        }
        None => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(16.0).color(pal().accent_ink));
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
                        pill(ui, pal().green, words.text("Ready"));
                        let signed_in = words.text("Signed in");
                        if who.is_empty() || who == "inloggad" {
                            ui.label(small(signed_in));
                        } else {
                            ui.label(small(format!("{signed_in} · {}", jarvis_core::supervisor::one_line(who, 60))));
                        }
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
                if let Some(v) = &r.version {
                    ui.label(small(format!("· {v}")));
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
    let busy = *app.checking_quotas.lock().unwrap();
    let mut refresh = false;
    ui.horizontal_wrapped(|ui| {
        intro(ui, words.text("Remaining quota and monthly usage for each account."));
        let action = format!("\u{E036} {}", words.text("Refresh"));
        if ui.add_enabled(!busy, secondary(&action)).clicked() {
            refresh = true;
            app.check_quotas();
        }
        if busy {
            ui.label(small(words.text("Checking quotas…")));
            ui.add(egui::Spinner::new().size(16.0).color(pal().accent_ink));
        }
    });
    ui.add_space(10.0);

    crate::subscriptions::overview(app, ui, refresh);
    ui.add_space(10.0);
    let month = chrono::Local::now().format("%Y-%m").to_string();
    let spend_rows = app.store.spend(&month).unwrap_or_default();
    let now = jarvis_core::model::now_ms();

    if app.prefs.budget_month_usd > 0.0 {
        let total_spend = jarvis_core::supervisor::month_spend(&app.store);
        let rem = ((1.0 - total_spend / app.prefs.budget_month_usd) * 100.0).clamp(0.0, 100.0).round() as u8;
        let synthetic = jarvis_core::quota::QuotaWindow {
            label: words.text("Monthly budget across services · {spent} of {total}")
                .replace("{spent}", &format!("${total_spend:.2}"))
                .replace("{total}", &format!("${:.0}", app.prefs.budget_month_usd)),
            remaining_pct: Some(rem),
            resets_at_ms: None,
            status: String::new(),
        };
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            quota_bar(ui, &synthetic, now, words);
        });
        ui.add_space(10.0);
    }

    for p in Provider::ALL {
        ui.label(heading(p.label()));
        ui.add_space(S1);

        let mut list: Vec<(Option<String>, String)> = vec![(None, words.text("Default").into())];
        for a in app.snap.accounts.iter().filter(|a| a.provider == p) {
            list.push((Some(a.id.clone()), a.name.clone()));
        }

        for (acc_id, acc_name) in list {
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

            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(theme::title(&acc_name));
                    if let Some(plan) = q.as_ref().and_then(|x| x.plan.as_deref()) {
                        pill(ui, pal().accent_ink, plan);
                    }
                    if let Some(rd) = &r {
                        match &rd.login {
                            Login::SignedIn(_) => { pill(ui, pal().green, words.text("Signed in")); }
                            Login::SignedOut(_) => { pill(ui, pal().ochre, words.text("Signed out")); }
                            Login::Unknown(_) if !rd.installed => { pill(ui, pal().red, words.text("Not installed")); }
                            Login::Unknown(_) => {}
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mut meta = Vec::new();
                        if agents_using > 0 {
                            meta.push(format!("{} · {agents_using}", words.text("Agents")));
                        }
                        if month_tokens > 0 {
                            meta.push(words.text("Tokens this month · {count}").replace("{count}", &theme::tokens(month_tokens)));
                        }
                        if p == Provider::OpenCode && month_cost > 0.0001 {
                            meta.push(words.text("{cost} this month").replace("{cost}", &format!("${month_cost:.2}")));
                        }
                        if !meta.is_empty() {
                            ui.label(small(meta.join(" · ")));
                        }
                    });
                });

                let windows = q.as_ref().map(|x| x.windows.as_slice()).unwrap_or(&[]);
                if !windows.is_empty() {
                    ui.add_space(6.0);
                    for w in windows {
                        quota_bar(ui, w, now, words);
                    }
                } else {
                    let note = q
                        .as_ref()
                        .and_then(|x| x.note.as_deref())
                        .map(|stored| limit_words::note(words, stored))
                        .unwrap_or(if p == Provider::OpenCode {
                            words.text("Go quotas appear after you add your key.")
                        } else {
                            words.text("Appears after the next turn on this account.")
                        });
                    ui.label(small(note));
                }
                if let Some(q) = &q {
                    if let Some(time) = chrono::DateTime::from_timestamp_millis(q.checked_at_ms) {
                        let checked = time.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string();
                        ui.label(small(words.text("Checked {time}").replace("{time}", &checked)));
                    }
                    if jarvis_core::quota::exhausted(q, now) {
                        ui.colored_label(pal().ochre, words.text("Quota exhausted. Affected tasks wait for a reset."));
                    }
                }
            });
            ui.add_space(6.0);
        }
        ui.add_space(8.0);
    }
}

fn quota_bar(ui: &mut egui::Ui, w: &jarvis_core::quota::QuotaWindow, now: i64, words: crate::language::Words) {
    let name = limit_words::window(words, &w.label);
    let expired = w.resets_at_ms.is_some_and(|ts| ts <= now);
    if expired {
        ui.horizontal(|ui| {
            ui.label(RichText::new(name.as_str()).size(14.0).color(pal().ink));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(small(words.text("Reset. Updates on the next turn.")));
            });
        });
        ui.add_space(6.0);
        return;
    }
    let Some(pct) = w.remaining_pct else {
        let (label, color) = match jarvis_core::quota::status_label_sv(&w.status) {
            Some("Inom gränsen") => (words.text("Within limit"), pal().green),
            Some("Nära gränsen") => (words.text("Near limit"), pal().ochre),
            Some("Gränsen nådd") => (words.text("Limit reached"), pal().red),
            _ if w.status.is_empty() => (words.text("Unknown status"), pal().ink2),
            _ => (w.status.as_str(), pal().ink2),
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(name.as_str()).size(14.0).color(pal().ink));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(ts) = w.resets_at_ms {
                    ui.label(small(format!("· {}", limit_words::reset(words, ts, now))));
                }
                ui.label(RichText::new(label).font(semibold(14.0)).color(color));
            });
        });
        ui.add_space(6.0);
        return;
    };
    let color = if pct >= 40 {
        pal().green
    } else if pct >= 15 {
        pal().ochre
    } else {
        pal().red
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(name.as_str()).size(14.0).color(pal().ink));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(ts) = w.resets_at_ms {
                ui.label(small(format!("· {}", limit_words::reset(words, ts, now))));
            }
            let remaining = words.text("{percent}% remaining").replace("{percent}", &pct.to_string());
            ui.label(RichText::new(remaining).font(semibold(14.0)).color(color));
        });
    });
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(4), pal().sunken);
    let fill_w = (rect.width() * (pct as f32 / 100.0)).max(if pct > 0 { 4.0 } else { 0.0 });
    if fill_w > 0.0 {
        let fill = egui::Rect::from_min_size(rect.min, egui::vec2(fill_w, rect.height()));
        p.rect_filled(fill, CornerRadius::same(4), color);
    }
    ui.add_space(6.0);
}

fn providers(app: &mut JarvisApp, ui: &mut egui::Ui, words: crate::language::Words) {
    // Readable line length: cards do not stretch across a 4K screen.

    if app.readiness.lock().unwrap().is_empty() && !*app.checking.lock().unwrap() {
        app.check_providers();
    }
    ui.horizontal_wrapped(|ui| {
        intro(ui, words.text("Anton checks which AI services are installed and signed in."));
        let busy = *app.checking.lock().unwrap();
        if busy {
            ui.add(egui::Spinner::new().size(16.0).color(pal().accent_ink));
            ui.label(RichText::new(words.text("Checking")).size(14.0).color(pal().ink2));
        } else if ui.add(secondary(&format!("\u{E036} {}", words.text("Check again")))).clicked() {
            app.readiness.lock().unwrap().clear();
            app.check_providers();
        }
    });
    ui.add_space(8.0);
    for p in Provider::ALL {
        let r = app.readiness_of(p, None);
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("●").color(provider_color(p)));
                ui.label(theme::title(p.label()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if r.as_ref().map(|r| r.installed).unwrap_or(false) && ui.add(secondary(words.text("Sign in…"))).clicked() {
                        app.login(p, None);
                    }
                });
            });
            if login_line(ui, r.as_ref(), app.check_started.elapsed().as_secs_f32(), words) { app.readiness.lock().unwrap().clear(); *app.checking.lock().unwrap() = false; app.check_providers(); }
            if let Some(path) = r.as_ref().and_then(|r| r.path.clone()) {
                ui.label(RichText::new(path).monospace().size(12.0).color(pal().ink3));
            }
            let note = match p {
                Provider::Claude => words.text("Use your Claude subscription for planning and review."),
                Provider::Codex => words.text("Codex uses your ChatGPT account. Access depends on the agent’s permissions."),
                Provider::OpenCode => words.text("OpenCode supports DeepSeek Flash and OpenRouter. Sign in or add a key under API keys."),
                Provider::Antigravity => words.text("When you select Antigravity, Gemini 4 Neon plans and reviews tasks for coding teams."),
            };
            ui.label(RichText::new(note).size(14.0).color(pal().ink2));
        });
        ui.add_space(6.0);
    }
}

fn accounts(app: &mut JarvisApp, ui: &mut egui::Ui, words: crate::language::Words) {
    let add = format!("+ {}", words.text("Add account"));
    ui.horizontal_wrapped(|ui| {
        intro(ui, words.text("Add multiple accounts for the same service and choose one for each agent."));
        if !app.snap.accounts.is_empty() && ui.add(primary(&add)).clicked() {
            app.dialog = Some(Dialog::AddAccount { name: String::new(), provider: Provider::Claude });
        }
    });
    ui.add_space(8.0);
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(theme::title(words.text("Default")));
        intro(ui, words.text("Agents without an assigned account use your usual sign-in for each service."));
    });
    ui.add_space(6.0);
    let list = app.snap.accounts.clone();
    if list.is_empty() && empty_state(ui, "\u{E4C2}", words.text("No extra accounts yet."), &add) {
        app.dialog = Some(Dialog::AddAccount { name: String::new(), provider: Provider::Claude });
    }
    for a in list {
        let r = app.readiness_of(a.provider, Some(&a.id));
        let used: usize = app.snap.teams.iter().map(|t| t.members.iter().filter(|m| m.account_id.as_deref() == Some(&a.id)).count()).sum();
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("\u{E4C2}").color(provider_color(a.provider)));
                ui.label(theme::title(&a.name));
                ui.label(RichText::new(a.provider.label()).size(12.0).color(provider_color(a.provider)));
                ui.label(small(format!("{} · {used}", words.text("Agents"))));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(ghost("\u{E4A6}")).on_hover_text(words.text("Remove account")).clicked() {
                        app.dialog = Some(Dialog::Confirm {
                            title: words.text("Remove {account}?").replace("{account}", &a.name),
                            body: words.text("Agents switch to the default account. Sign-in files stay on this computer. If a coding team uses this account for reviews, pending reviews restart.").into(),
                            action: ConfirmAction::DeleteAccount(a.id.clone()),
                        });
                    }
                    if ui.add(secondary(words.text("Sign in…"))).clicked() {
                        app.login(a.provider, Some(&a));
                    }
                    if ui.add(ghost("\u{E036}")).on_hover_text(words.text("Check again")).clicked() {
                        app.readiness.lock().unwrap().remove(&format!("{}:{}", a.provider.as_str(), a.id));
                        app.check_providers();
                    }
                });
            });
            if login_line(ui, r.as_ref(), app.check_started.elapsed().as_secs_f32(), words) { app.readiness.lock().unwrap().clear(); *app.checking.lock().unwrap() = false; app.check_providers(); }
            ui.label(RichText::new(&a.config_dir).monospace().size(12.0).color(pal().ink3));
        });
        ui.add_space(6.0);
    }
}

pub fn add_account_dialog(app: &mut JarvisApp, ctx: &egui::Context, mut name: String, mut provider: Provider) -> Option<Dialog> {
    let words = crate::language::Words::new(&app.prefs.ui_language);
    let mut save = false;
    let mut cancel = false;
    let resp = egui::Modal::new(egui::Id::unique("add-account"))
        .frame(egui::Frame::new().fill(pal().page).corner_radius(CornerRadius::same(theme::R_LG)).inner_margin(egui::Margin::same(24)))
        .show(ctx, |ui| {
            ui.set_width(480.0);
            ui.label(heading(words.text("Add account")));
            intro(ui, words.text("Anton keeps each account’s sign-in files in a separate folder. Saving opens a sign-in window."));
            ui.add_space(6.0);
            crate::dialogs::provider_picker(ui, &mut provider);
            ui.label(RichText::new(words.text("Name")).size(12.0).color(pal().ink2));
            let resp = ui.add(egui::TextEdit::singleline(&mut name).hint_text(words.text("For example, Work")).desired_width(f32::INFINITY));
            crate::text_menu::attach(resp, &mut name);
            ui.add_space(10.0);
            let ok = !name.trim().is_empty();
            let reason = words.text("Enter an account name first.");
            if !ok {
                ui.label(RichText::new(reason).size(12.0).color(pal().ink2));
            }
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_when(ui, ok, words.text("Save and sign in"), reason).clicked() {
                        save = true;
                    }
                    if ui.add(secondary(words.text("Cancel"))).clicked() {
                        cancel = true;
                    }
                });
            });
        });
    if cancel || resp.should_close() {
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
    ui.horizontal_wrapped(|ui| {
        intro(ui, words.text("Anton encrypts keys for your Windows account and displays only a masked value."));
        if !app.snap.secrets.is_empty() && ui.add(primary(&add)).clicked() {
            app.dialog = Some(Dialog::AddKey { name: String::new(), value: String::new(), share: true });
        }
    });
    ui.add_space(8.0);
    let list = app.snap.secrets.clone();
    if list.is_empty() && empty_state(
        ui,
        "\u{E2D6}",
        &words.text("No keys saved yet. Add one or use {import}.").replace("{import}", words.text("Import from Agent Teams AI")),
        &add,
    ) {
        app.dialog = Some(Dialog::AddKey { name: String::new(), value: String::new(), share: true });
    }
    for k in list {
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&k.name).monospace().strong());
                ui.label(RichText::new(&k.masked).monospace().color(pal().ink2));
                if k.source == "manuellt" {
                    ui.label(small(words.text("Added manually")));
                } else {
                    ui.label(small(format!("{} · {}", words.text("Source"), k.source)));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(ghost("\u{E4A6}")).on_hover_text(words.text("Remove key")).clicked() {
                        app.dialog = Some(Dialog::Confirm {
                            title: words.text("Remove {key}?").replace("{key}", &k.name),
                            body: words.text("This removes the key from Anton.").into(),
                            action: ConfirmAction::DeleteKey(k.id.clone()),
                        });
                    }
                    let mut share = k.share;
                    if ui.checkbox(&mut share, words.text("Share with agents")).changed() {
                        let r = app.store.set_secret_share(&k.id, share);
                        app.act(r);
                    }
                });
            });
            if let Some(notice) = billing_notice(words, &k.name) {
                ui.label(RichText::new(notice).size(12.0).color(pal().ochre));
            }
        });
        ui.add_space(4.0);
    }
}

// Match the exact name passed to put_secret, including when pasted with spaces.
fn billing_notice(words: crate::language::Words, name: &str) -> Option<&'static str> {
    jarvis_core::secrets::changes_billing(name.trim())
        .then(|| words.text("Sharing this key switches agents from your subscription to API billing."))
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
    let resp = egui::Modal::new(egui::Id::unique("add-key"))
        .frame(egui::Frame::new().fill(pal().page).corner_radius(CornerRadius::same(theme::R_LG)).inner_margin(egui::Margin::same(24)))
        .show(ctx, |ui| {
            ui.set_width(480.0);
            ui.label(heading(words.text("Add API key")));
            ui.label(RichText::new(words.text("Key name")).size(12.0).color(pal().ink2));
            let resp = ui.add(egui::TextEdit::singleline(&mut name).hint_text(words.text("For example, DEEPSEEK_API_KEY or EMAIL_PASSWORD")).desired_width(f32::INFINITY));
            crate::text_menu::attach(resp, &mut name);
            ui.label(RichText::new(words.text("Value")).size(12.0).color(pal().ink2));
            let resp = ui.add(egui::TextEdit::singleline(&mut value).password(true).desired_width(f32::INFINITY));
            crate::text_menu::attach_secret(resp, &mut value);
            ui.checkbox(&mut share, words.text("Share this key with agents when they run"));
            if let Some(notice) = billing_notice(words, &name) {
                ui.colored_label(pal().ochre, notice);
            }
            let valid = jarvis_core::secrets::validate_env_name(&name).is_ok();
            if !valid && !name.trim().is_empty() {
                ui.colored_label(pal().red, words.text("Use an environment variable name such as DEEPSEEK_API_KEY."));
            }
            ui.add_space(10.0);
            let ok = valid && !value.trim().is_empty();
            let why = if name.trim().is_empty() {
                words.text("Enter a name and a value.")
            } else if value.trim().is_empty() {
                words.text("Enter a value.")
            } else {
                words.text("Correct the key name first.")
            };
            if !ok {
                ui.label(RichText::new(why).size(12.0).color(pal().ink2));
            }
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_when(ui, ok, words.text("Save encrypted"), why).clicked() {
                        save = true;
                    }
                    if ui.add(secondary(words.text("Cancel"))).clicked() {
                        cancel = true;
                    }
                });
            });
        });
    if cancel || resp.should_close() {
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
    intro(ui, "Ta med dig allt från Agent Teams AI. Inget i Agent Teams AI ändras eller tas bort.");
    ui.add_space(8.0);
    // 1. Sign-ins.
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(theme::title("1. Inloggningar"));
        intro(ui, "Claude, Codex och OpenCode sparar inloggningen i sina egna mappar. Anton använder samma mappar via kontot Standard, så de följer med automatiskt.");
        for l in jarvis_core::migrate::detect_logins() {
            ui.horizontal(|ui| {
                pill(ui, if l.found { pal().green } else { pal().gray }, if l.found { "Hittad" } else { "Saknas" });
                ui.label(RichText::new(l.provider.label()).color(provider_color(l.provider)));
                ui.label(RichText::new(&l.place).monospace().size(12.0).color(pal().ink3));
            });
        }
    });
    ui.add_space(8.0);
    // 2. API keys.
    if app.migrate.key_file.is_empty() {
        app.migrate.key_file = jarvis_core::migrate::claude_dir().join("api-keys.json").display().to_string();
    }
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(theme::title("2. API-nycklar"));
        intro(ui, "Läser Agent Teams AI:s nyckelfil, dekrypterar den lokalt och låser nycklarna med ditt Windows-konto. Värdena visas aldrig.");
        ui.horizontal(|ui| {
            let resp = ui.add(egui::TextEdit::singleline(&mut app.migrate.key_file).desired_width(460.0));
            crate::text_menu::attach(resp, &mut app.migrate.key_file);
            if ui.add(secondary("Välj fil…")).clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file() {
                    app.migrate.key_file = p.display().to_string();
                }
            }
        });
        let exists = std::path::Path::new(&app.migrate.key_file).exists();
        if !exists {
            ui.label(RichText::new("Ingen nyckelfil här. Om du inte sparat nycklar i Agent Teams AI finns inget att flytta.").size(12.0).color(pal().ink2));
        }
        if primary_when(ui, exists, "Importera nycklar", "Hittar ingen nyckelfil på den platsen").clicked() {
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
                            Err(e) => format!("\u{E4F8} {}: {e:#}", k.name),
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
    ui.add_space(8.0);
    // 3. Teams.
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(theme::title("3. Team"));
        let found = jarvis_core::migrate::find_agent_teams_teams(&jarvis_core::migrate::claude_dir());
        if found.is_empty() {
            ui.label(small("Hittade inga team från Agent Teams AI."));
        }
        for f in found {
            let exists = app.snap.teams.iter().any(|t| t.team().name.eq_ignore_ascii_case(&f.name));
            ui.horizontal(|ui| {
                ui.label(RichText::new(&f.name).strong());
                ui.label(small(format!("{} medlemmar · {}", f.members.len(), if f.project_path.is_empty() { "ingen mapp" } else { &f.project_path })));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if exists {
                        pill(ui, pal().green, "Finns i Anton");
                    } else if ui.add(secondary("Importera")).clicked() {
                        match import_found_team(app, &f) {
                            Ok(id) => {
                                app.toast(format!("{} är importerat", f.name));
                                app.go(Route::Team(id));
                            }
                            Err(e) => app.toast_err(format!("{e:#}")),
                        }
                    }
                });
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
    app.store.touch_project(&team.project_path)?;
    app.dirty = true;
    Ok(team.id)
}

fn templates(app: &mut JarvisApp, ui: &mut egui::Ui) {
    intro(ui, "Mallar sparar roller, modeller och instruktioner. Skapa ett team från en mall, eller spara ett team som mall från teamets Mer-meny.");
    ui.add_space(8.0);
    for t in app.snap.templates.clone() {
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(theme::title(&t.name));
                if t.builtin {
                    egui::Frame::new()
                        .fill(pal().sunken)
                        .corner_radius(CornerRadius::same(R_SM))
                        .inner_margin(egui::Margin::symmetric(8, 2))
                        .show(ui, |ui| {
                            ui.label(RichText::new("Inbyggd").size(12.0).color(pal().ink2));
                        });
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !t.builtin && ui.add(ghost("\u{E4A6}")).clicked() {
                        app.dialog = Some(Dialog::Confirm { title: format!("Ta bort mallen {}?", t.name), body: "Team som skapats från mallen påverkas inte.".into(), action: ConfirmAction::DeleteTemplate(t.id.clone()) });
                    }
                    if ui.add(secondary("Skapa team")).clicked() {
                        crate::dialogs::open_new_team_with(app, crate::dialogs::Source::Template);
                        if let Some(Dialog::NewTeam(st)) = &mut app.dialog {
                            st.template_id = t.id.clone();
                            st.name = t.name.clone();
                            st.members = t.members.clone();
                            st.lead_prompt = t.lead_prompt.clone();
                        }
                    }
                });
            });
            ui.label(small(&t.description));
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Lead").size(12.0).color(pal().ink2));
                for m in &t.members {
                    ui.label(RichText::new(format!("· {}", m.name)).size(12.0).color(pal().ink2));
                }
            });
        });
        ui.add_space(6.0);
    }
}

fn about(app: &mut JarvisApp, ui: &mut egui::Ui) {
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(theme::title(format!("Anton {}", env!("CARGO_PKG_VERSION"))));
        ui.label(small("Din personliga assistent för AI-team. Allt körs lokalt på din dator."));
        ui.add_space(6.0);
        let data = app.data_dir.display().to_string();
        ui.horizontal(|ui| {
            ui.label("Datamapp:");
            ui.label(RichText::new(&data).monospace().color(pal().ink2));
            if ui.add(ghost("Öppna")).clicked() {
                app.open_folder(&data);
            }
        });
        ui.horizontal(|ui| {
            let kit_label = ui.label("Mapp med profiler:");
            let kit_id = egui::Id::unique("about-kit-path");
            let mut kit: String = ui.data_mut(|d| d.get_temp::<String>(kit_id)).unwrap_or_else(|| app.agent_kit_path());
            let resp = ui.add(egui::TextEdit::singleline(&mut kit).desired_width(360.0)).labelled_by(kit_label.id);
            let resp = crate::text_menu::attach(resp, &mut kit);
            if resp.has_focus() || resp.changed() {
                ui.data_mut(|d| d.insert_temp(kit_id, kit.clone()));
            } else {
                ui.data_mut(|d| d.remove_temp::<String>(kit_id));
            }
            if resp.lost_focus() || (resp.changed() && !resp.has_focus()) {
                let r = app.store.set_meta("agent_kit_path", &kit);
                app.act(r);
                ui.data_mut(|d| d.remove_temp::<String>(kit_id));
            }
        });
        ui.add_space(6.0);
        intro(ui, "Så fungerar det: Anton startar varje agent lokalt på datorn bara när den har nya meddelanden. Agenterna samordnar arbetet och uppdaterar tavlan åt dig. Stänger du Anton stoppas alla agenter.");
    });
    recovery::show(app, ui);
}
