//! Subscriptions: every account of every provider, its limits, its work and the owner's choices.
#[path = "account_views/connected.rs"]
mod connected;
#[path = "account_views/rules.rs"]
pub mod rules;
pub use connected::Connected;

use rules::{Billing, Money, Permission, Place, Service, View};
use crate::app::{Dialog, JarvisApp, Route};
use crate::prefs_ui::{beside, hairline, in_order};
use crate::settings::{limit_words, quota_bar};
use crate::{language::Words, theme::*};
use jarvis_core::account_choice::{self, AccountChoice};
use jarvis_core::model::{now_ms, Account, Provider};
use jarvis_core::quota::AccountQuota;
use jarvis_core::readiness::Login;
use jarvis_core::resets::{self, Redeemed, State};
use jarvis_core::store::UsedToday;
use jarvis_core::supervisor::accounts;
use std::{collections::HashMap, rc::Rc, sync::{Arc, Mutex}};

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Confirm,
    Busy,
    Done(Redeemed),
    Failed,
}

/// What the page needs from the database. It is read again after a change, not in every frame.
pub struct Stored {
    read_at: (i64, Option<i64>, i64, usize, usize),
    choice: AccountChoice,
    unreadable: bool,
    view: View,
    used: Vec<UsedToday>,
    status: HashMap<String, accounts::Status>,
    resets: HashMap<String, (Option<jarvis_core::codex_limits::SavedResets>, Option<resets::Used>)>,
}

pub(crate) fn stored(app: &mut JarvisApp, now: i64) -> Rc<Stored> {
    let rules = app.account_rules.as_ref().map_or(0, |r| Rc::as_ptr(r).cast::<()>() as usize);
    // Limits also open by themselves, so an answer lasts two seconds at most.
    let read_at = (app.store.data_version(), app.store.local_changes(), now / 2_000, rules, app.snap.accounts.len());
    if let Some(old) = app.account_page.as_ref().filter(|old| old.read_at == read_at) {
        return old.clone();
    }
    let (mut status, mut resets) = (HashMap::new(), HashMap::new());
    for p in Provider::ALL {
        let extra = app.snap.accounts.iter().filter(|a| a.provider == p).map(|a| Some(a.id.as_str()));
        for id in std::iter::once(None).chain(extra) {
            let key = jarvis_core::quota::key(p, id);
            status.insert(key.clone(), accounts::status(&app.store, p, id, now));
            if p == Provider::Codex {
                resets.insert(key, (resets::saved(&app.store, id), resets::last_used(&app.store, id)));
            }
        }
    }
    let page = Rc::new(Stored {
        read_at, status, resets,
        choice: AccountChoice::load(&app.store),
        unreadable: accounts::choices_unreadable(&app.store),
        view: app.account_rules.as_ref().map(|r| r.view(&app.store)).unwrap_or_default(),
        used: app.store.used_today().unwrap_or_default(),
    });
    app.account_page = Some(page.clone());
    page
}

type Phases = Arc<Mutex<HashMap<String, Phase>>>;

fn local(ts: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ts)
        .map(|t| t.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string()).unwrap_or_default()
}

fn age(words: Words, checked: i64, now: i64) -> String {
    let text = jarvis_core::quota::format_reset(now.max(checked + 1_000), checked);
    words.text("Read {age} ago").replace("{age}", text.trim_start_matches("återställs om "))
}

/// One account with everything the page shows about it.
struct Item {
    account: Option<Account>,
    name: String,
    quota: Option<AccountQuota>,
    paused: bool,
}

impl Item {
    fn id(&self) -> Option<&str> {
        self.account.as_ref().map(|a| a.id.as_str())
    }
}

fn items(app: &JarvisApp, choice: &AccountChoice, p: Provider, words: Words) -> Vec<Item> {
    let extra = app.snap.accounts.iter().filter(|a| a.provider == p).cloned().map(Some);
    let mut list: Vec<Item> = std::iter::once(None).chain(extra).map(|account| {
        let id = account.as_ref().map(|a| a.id.as_str());
        Item {
            quota: app.quota_of(p, id),
            paused: choice.is_paused(p, id),
            name: account.as_ref().map_or_else(|| words.text("Default").to_owned(), |a| a.name.clone()),
            account,
        }
    }).collect();
    choice.sort(p, &mut list, Item::id);
    list
}

/// In automatic mode the chooser decides the order. Accounts it does not mention come last.
fn automatic_order(items: &mut [Item], places: &[Place]) {
    items.sort_by_key(|i| places.iter().position(|place| place.account.as_deref() == i.id()).unwrap_or(usize::MAX));
}

/// Why the first account goes first, from the same reading as its bars. The weekly limit decides,
/// or the monthly one where there is no weekly.
fn first_reason(item: &Item, alone: bool, now: i64, words: Words) -> String {
    if alone {
        return words.text("the only account.").to_owned();
    }
    let long = |name: &str| item.quota.as_ref().and_then(|q| jarvis_core::quota::general_windows(q).find(|w| w.label.ends_with(name)));
    long("Veckogräns").or_else(|| long("Månadsgräns"))
        .and_then(|w| Some((w, w.resets_at_ms.filter(|t| *t > now)?, w.remaining_pct?)))
        .map_or_else(|| words.text("its next reset is not known yet.").to_owned(), |(w, reset, left)| {
            words.text("{limit} resets {time} with {percent}% left.")
                .replace("{limit}", &limit_words::window(words, &w.label)).replace("{time}", &local(reset))
                .replace("{percent}", &left.to_string())
        })
}

/// The address of the sign-in. Some services only tell which plan it is.
fn address(app: &JarvisApp, p: Provider, id: Option<&str>) -> Option<String> {
    match app.readiness_of(p, id)?.login {
        Login::SignedIn(who) if who.contains('@') => Some(who.trim().to_lowercase()),
        _ => None,
    }
}

/// The account whose sign-in this one repeats. Together they have one set of limits.
fn repeats<'a>(app: &JarvisApp, p: Provider, items: &'a [Item], item: &Item) -> Option<&'a str> {
    let own = address(app, p, item.id())?;
    let age = |i: &Item| i.account.as_ref().map(|a| (a.created_at, a.id.clone()));
    items.iter().filter(|x| !x.paused && age(x) < age(item) && !signed_out(app, p, x.id()) && address(app, p, x.id()).as_ref() == Some(&own))
        .min_by_key(|x| age(x)).map(|x| x.name.as_str())
}

/// Which account of the same provider takes over when this one is used up, or when work goes on.
fn takeover(app: &JarvisApp, p: Provider, items: &[Item], at: usize, now: i64, words: Words) -> Option<String> {
    let own = address(app, p, items[at].id());
    let next = items.iter().enumerate().filter(|(i, x)| *i != at && !x.paused && !signed_out(app, p, x.id())
            && (own.is_none() || address(app, p, x.id()) != own))
        .map(|(_, x)| x);
    let (mut opens, mut unread) = (vec![], None);
    for item in next {
        match state(app, p, item, now) {
            State::Open | State::Reopened => {
                return Some(words.text("When it is full, {account} takes over.").replace("{account}", &item.name));
            }
            State::Closed(until) => opens.push(until),
            State::Unknown => { unread.get_or_insert(&item.name); }
        }
    }
    if let Some(name) = unread {
        return Some(words.text("When it is full, {account} takes over.").replace("{account}", name));
    }
    // This account opens when its tightest limit resets.
    let own = items[at].quota.as_ref().and_then(|q| jarvis_core::quota::general_windows(q)
        .filter(|w| w.resets_at_ms.is_some_and(|t| t > now)).min_by_key(|w| w.remaining_pct.unwrap_or(100)))
        .and_then(|w| w.resets_at_ms);
    opens.into_iter().chain(own).min()
        .map(|t| words.text("When it is full, work waits until {time}.").replace("{time}", &local(t)))
}

/// How a service that is not part of a subscription is paid.
fn billing(ui: &mut egui::Ui, billing: Billing, words: Words) {
    let text = match billing {
        Billing::Subscription => return,
        Billing::Prepaid => "Uses your prepaid credit",
        Billing::Afterwards => "Billed afterwards for each use",
    };
    ui.label(egui::RichText::new(words.text(text)).size(14.0).color(pal().ink2));
}

/// One of a few words in a row, with the row's name for a screen reader.
fn pick(ui: &mut egui::Ui, on: bool, label: &str, name: &str) -> bool {
    let button = choice(ui, on, label, egui::Role::RadioButton);
    button.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, name));
    button.clicked() && !on
}

/// Saved choices that cannot be read stop all work, and only the owner can put that right.
fn reset_choices(app: &mut JarvisApp, ui: &mut egui::Ui, words: Words) {
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new(words.text("Your rules for services and accounts cannot be read, so work is waiting")).color(pal().ink));
        if ui.add(secondary(words.text("Reset my choices"))).clicked() {
            app.dialog = Some(Dialog::Confirm {
                title: words.text("Reset your choices?").into(),
                body: words.text("The rules, pauses and account order that cannot be read are removed. Other API keys and DeepSeek credits are set to Never, so nothing costs per use until you allow it again.").into(),
                action: crate::app::ConfirmAction::ResetChoices,
            });
        }
    });
    ui.add_space(S2);
}

/// Who may use what, and in which order. Last on the page, since it is seldom changed.
fn choices(app: &mut JarvisApp, ui: &mut egui::Ui, view: &View, words: Words) {
    ui.label(egui::RichText::new(words.text("What Anton may use")).font(semibold(20.0)).color(pal().ink));
    ui.add_space(S1);
    if let Some(rules) = app.account_rules.clone() {
        let id = ui.scope_id().with("account-order");
        beside(ui, id, |ui| { ui.label(egui::RichText::new(words.text("Order")).size(16.0).color(pal().ink)); }, |ui| in_order(ui, id.with("choices"), |ui| {
            for (label, automatic) in [("Automatic (what expires first)", true), ("My order", false)] {
                let label = words.text(label);
                if pick(ui, view.automatic == automatic, label, label) {
                    let result = rules.set_automatic(&app.store, automatic);
                    app.act(result);
                }
            }
        }));
        for service in &view.services {
            hairline(ui);
            let id = ui.scope_id().with(("service", &service.id));
            beside(ui, id, |ui| {
                ui.label(egui::RichText::new(&service.name).size(16.0).color(pal().ink));
                // A service with a balance says it beside the balance.
                if service.money.is_none() {
                    billing(ui, service.billing, words);
                }
            }, |ui| in_order(ui, id.with("choices"), |ui| {
                for (label, permission) in [("Automatic", Permission::Automatic), ("Only when I say so", Permission::WhenAsked), ("Never", Permission::Never)] {
                    let label = words.text(label);
                    if pick(ui, service.permission == permission, label, &format!("{}: {label}", service.name)) {
                        let result = rules.set_permission(&app.store, &service.id, permission);
                        app.act(result);
                    }
                }
            }));
        }
        if !view.rules.is_empty() {
            hairline(ui);
            let heading = words.text("Rules for projects and threads · {count}").replace("{count}", &view.rules.len().to_string());
            fold(heading).id_salt("account-rules").show(ui, |ui| {
                for rule in &view.rules {
                    let id = ui.scope_id().with(("rule", &rule.id));
                    beside(ui, id, |ui| { ui.add(egui::Label::new(format!("{} · {}", rule.place, rule.services.join(", "))).wrap()); }, |ui| {
                        let remove = words.text("Remove rule");
                        let button = ui.add(secondary(remove));
                        accessible(ui, &button, egui::Role::Button, &format!("{remove}: {}", rule.place), button.rect, R_SM);
                        if button.clicked() {
                            let result = rules.remove(&app.store, &rule.id);
                            app.act(result);
                        }
                    });
                }
            });
        }
        hairline(ui);
    }
    for p in Provider::ALL {
        provider(app, ui, p, words);
    }
}

fn status(app: &JarvisApp, p: Provider, id: Option<&str>, now: i64) -> accounts::Status {
    // Only the open page renews its answers. Old ones say nothing about now.
    app.account_page.as_ref().filter(|page| page.read_at.2 + 1 >= now / 2_000).and_then(|page| page.status.get(&jarvis_core::quota::key(p, id)).cloned())
        .unwrap_or_else(|| accounts::status(&app.store, p, id, now))
}

/// What the reading says, and what Anton learned from the service's own refusal since then.
fn state(app: &JarvisApp, p: Provider, item: &Item, now: i64) -> State {
    let read = resets::state(item.quota.as_ref(), now);
    match status(app, p, item.id(), now) {
        accounts::Status::Full(until) if !matches!(read, State::Closed(_)) => State::Closed(until),
        _ => read,
    }
}

pub(crate) fn signed_out(app: &JarvisApp, p: Provider, id: Option<&str>) -> bool {
    status(app, p, id, now_ms()) == accounts::Status::SignedOut || app.readiness_of(p, id).is_some_and(|r| !r.installed || matches!(r.login, Login::SignedOut(_)))
}

/// All subscriptions in one place.
pub fn page(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let words = Words::new(&app.prefs.ui_language);
    if app.run_provider_checks && !app.quotas_checked_once {
        app.check_quotas();
        app.check_providers();
    }
    let now = now_ms();
    let stored = stored(app, now);
    let (choice, view, used) = (&stored.choice, &stored.view, &stored.used);
    let all: Vec<(Provider, Vec<Item>)> = Provider::ALL.into_iter().map(|p| {
        let mut list = items(app, choice, p, words);
        if let Some(places) = view.order.get(&p).filter(|_| view.automatic) {
            automatic_order(&mut list, places);
        }
        (p, list)
    }).collect();
    egui::ScrollArea::vertical().id_salt("accounts-page").auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 40, right: 40, top: 24, bottom: 40 }).show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(860.0));
            let head = ui.scope_id().with("accounts-head");
            beside(ui, head, |ui| { ui.label(heading(words.text("Subscriptions"))); }, |ui| in_order(ui, head.with("actions"), |ui| {
                let busy = *app.checking_quotas.lock().unwrap();
                if busy {
                    ui.label(small(words.text("Checking quotas…")));
                }
                if ui.add_enabled(!busy, secondary(&format!("\u{E036} {}", words.text("Refresh")))).clicked() && app.run_provider_checks {
                    app.check_quotas();
                    app.readiness.lock().unwrap().clear();
                    app.check_providers();
                }
                if ui.add(secondary(&format!("+ {}", words.text("Add account")))).clicked() {
                    app.dialog = Some(Dialog::AddAccount { name: String::new(), provider: Provider::Claude });
                }
            }));
            ui.add_space(S2);
            ui.label(egui::RichText::new(summary(app, &all, now, words)).size(16.0).color(pal().ink));
            ui.add_space(S2);
            if stored.unreadable {
                reset_choices(app, ui, words);
            }
            for (p, list) in &all {
                ui.add_space(S4);
                ui.label(egui::RichText::new(p.label()).font(semibold(20.0)).color(pal().ink));
                ui.add_space(S1);
                for (at, item) in list.iter().enumerate() {
                    if at > 0 {
                        hairline(ui);
                    }
                    ui.push_id((p.as_str(), item.id()), |ui| account(app, ui, *p, list, at, view, used, now, words));
                }
                // Services paid per use run through OpenCode, so they stand below its account.
                for (service, money) in view.services.iter().filter(|_| *p == Provider::OpenCode).filter_map(|s| Some((s, s.money.as_ref()?))) {
                    hairline(ui);
                    ui.push_id(("money", &service.id), |ui| paid(app, ui, service, money, words));
                }
            }
            ui.add_space(S5);
            choices(app, ui, view, words);
        });
    });
}

/// The whole situation in plain words. Paused and signed-out accounts offer no room.
fn summary(app: &JarvisApp, all: &[(Provider, Vec<Item>)], now: i64, words: Words) -> String {
    let (mut room, mut full, mut unread, mut next) = (vec![], vec![], vec![], None::<i64>);
    for (p, items) in all {
        for item in items.iter().filter(|i| !i.paused && !signed_out(app, *p, i.id()) && repeats(app, *p, items, i).is_none()) {
            let name = format!("{} {}", p.label(), item.name);
            match (state(app, *p, item, now), resets::room(item.quota.as_ref(), now)) {
                (State::Closed(until), _) => {
                    full.push(name);
                    next = Some(next.map_or(until, |n| n.min(until)));
                }
                (State::Unknown, _) => unread.push(name),
                (_, left) => room.push(left),
            }
        }
    }
    let mut out = vec![];
    if !room.is_empty() || !full.is_empty() {
        let total = room.len() + full.len();
        let known: Vec<u32> = room.iter().flatten().map(|p| u32::from(*p)).collect();
        out.push(words.text("{open} of {total} accounts have room.")
            .replace("{open}", &room.len().to_string()).replace("{total}", &total.to_string()));
        if !known.is_empty() {
            let average = known.iter().sum::<u32>() / (known.len() + full.len()) as u32;
            out.push(words.text("On average {percent}% is left per account.").replace("{percent}", &average.to_string()));
        }
    }
    if !full.is_empty() {
        out.push(words.text("Used up: {names}.").replace("{names}", &full.join(", ")));
    }
    if let Some(next) = next {
        out.push(words.text("The next one opens {time}.").replace("{time}", &local(next)));
    }
    if !unread.is_empty() {
        out.push(words.text("Not read yet: {names}.").replace("{names}", &unread.join(", ")));
    }
    out.join(" ")
}

/// A line of text only, which needs less height than one with buttons.
fn low_line(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 20.0;
        ui.horizontal_wrapped(add);
    });
}

/// One account: its name and buttons on the first line, then its limits, then the rest in small.
#[allow(clippy::too_many_arguments)]
fn account(app: &mut JarvisApp, ui: &mut egui::Ui, p: Provider, items: &[Item], at: usize, view: &View, used: &[UsedToday], now: i64, words: Words) {
    let item = &items[at];
    let q = item.quota.as_ref();
    let current = state(app, p, item, now);
    let open = ui.scope_id().with("details");
    let mut shown = ui.data_mut(|d| d.get_temp::<bool>(open)).unwrap_or_default();
    let problem = if item.paused {
        Some((pal().gray, "Paused"))
    } else if app.readiness_of(p, item.id()).is_some_and(|r| !r.installed) {
        Some((pal().red, "Not installed"))
    } else if signed_out(app, p, item.id()) {
        Some((pal().ochre, "Signed out"))
    } else if matches!(current, State::Closed(_)) {
        Some((pal().gray, "Limit reached"))
    } else {
        None
    };
    beside(ui, open.with("row"), |ui| {
        ui.horizontal_wrapped(|ui| {
            if items.len() > 1 {
                ui.label(small(format!("{}.", at + 1)));
            }
            ui.label(title(&item.name));
            if let Some(plan) = q.and_then(|q| q.plan.as_deref()) {
                ui.label(small(plan));
            }
            if let Some((color, text)) = problem {
                pill(ui, color, words.text(text));
            }
        });
    }, |ui| in_order(ui, open.with("actions"), |ui| {
        actions(app, ui, p, item, at, items.len(), view.automatic, words);
        let label = words.text("Details");
        let button = ui.add(quiet(&format!("{label} {}", if shown { "\u{E13C}" } else { "\u{E136}" })));
        accessible(ui, &button, egui::Role::Button, &format!("{label}: {} {}", p.label(), item.name), button.rect, R_SM);
        if button.clicked() {
            shown = !shown;
        }
    }));
    ui.data_mut(|d| d.insert_temp(open, shown));
    let line = |text: &str| egui::Label::new(egui::RichText::new(text).size(14.0).color(pal().ink2)).wrap();
    if item.paused {
        ui.add(line(words.text("Anton does not use this account until you resume it.")));
    }
    if let Some(first) = repeats(app, p, items, item) {
        ui.colored_label(pal().ochre, words.text("Same sign-in as {account}. They share limits, so this account gives no extra room.").replace("{account}", first));
    }
    let limits: Vec<_> = q.map(|q| jarvis_core::quota::general_windows(q).collect()).unwrap_or_default();
    for w in &limits {
        quota_bar(ui, w, now, words);
    }
    match current {
        // The service said no before the reading did, so no bar tells when it opens.
        State::Closed(until) if !limits.iter().any(|w| w.resets_at_ms == Some(until)) => { ui.add(line(&limit_words::reset(words, until, now))); }
        _ => {}
    }
    let read = q.filter(|q| !q.windows.is_empty()).map(|q| age(words, q.checked_at_ms, now));
    if read.is_none() {
        let note = q.and_then(|q| q.note.as_deref()).map(|n| limit_words::note(words, n));
        ui.add(line(note.unwrap_or(words.text("Appears after the next turn on this account."))));
    }
    if let Some(places) = view.order.get(&p).filter(|_| view.automatic) {
        let ready = |i: &Item| !i.paused && !signed_out(app, p, i.id()) && !matches!(state(app, p, i, now), State::Closed(_));
        let told = places.iter().find(|place| place.account.as_deref() == item.id())
            .and_then(|place| place.reason.as_deref()).map(crate::language::tr_text);
        if items.iter().position(ready) == Some(at) {
            let why = told.unwrap_or_else(|| first_reason(item, items.len() == 1, now, words));
            ui.add(line(&format!("{} {why}", words.text("Used first:"))));
        } else if let Some(why) = told.filter(|_| !item.paused) {
            ui.add(line(&why));
        }
    }
    let next = if item.paused || matches!(current, State::Closed(_)) { None } else { takeover(app, p, items, at, now, words) };
    if next.is_some() || read.is_some() {
        low_line(ui, |ui| {
            ui.spacing_mut().item_spacing.x = S3;
            for text in next.into_iter().chain(read) {
                ui.label(small(text));
            }
        });
    }
    let running = running(app, p, item.id());
    if !running.is_empty() {
        low_line(ui, |ui| {
            ui.label(small(words.text("Running now")));
            for (team, name) in running {
                if ui.link(name).clicked() {
                    app.go(if team == jarvis_core::assistant::ID { Route::Home } else { Route::Team(team) });
                }
            }
        });
    }
    if p == Provider::Codex {
        saved(app, ui, item.account.as_ref(), &item.name, words);
    } else if p == Provider::Claude {
        opened_elsewhere(app, ui, p, item.id(), matches!(current, State::Closed(_)), words);
    }
    if shown {
        details(app, ui, p, item, used, now, words);
    }
}

/// Dollars with two decimals, never as minus zero.
fn dollars(amount: f64) -> String {
    format!("${:.2}", if amount.abs() < 0.005 { 0.0 } else { amount })
}

/// A service that costs money per use. A number that is not known is never guessed.
fn paid(app: &mut JarvisApp, ui: &mut egui::Ui, service: &Service, money: &Money, words: Words) {
    let known = |amount: Option<f64>| amount.map_or_else(|| words.text("Unknown").to_owned(), dollars);
    let editor = ui.scope_id().with("limit");
    let open = ui.data_mut(|d| d.get_temp::<String>(editor));
    beside(ui, editor.with("row"), |ui| {
        ui.label(title(&service.name));
        billing(ui, service.billing, words);
    }, |ui| {
        if open.is_none() && ui.add(secondary(words.text("Change limit"))).clicked() {
            let now = money.limit.map(|l| format!("{l:.2}")).unwrap_or_default();
            ui.data_mut(|d| d.insert_temp(editor, now));
        }
    });
    low_line(ui, |ui| {
        ui.spacing_mut().item_spacing.x = S3;
        ui.label(words.text("Balance left: {amount}").replace("{amount}", &known(money.balance)));
        ui.label(words.text("Used today: {today} · this month: {month}")
            .replace("{today}", &known(money.today)).replace("{month}", &known(money.month)));
        if open.is_none() {
            ui.label(match money.limit {
                Some(limit) => words.text("Spending limit: {amount} per month").replace("{amount}", &dollars(limit)),
                None => words.text("No spending limit").to_owned(),
            });
        }
    });
    ui.add(egui::Label::new(small(if money.used_for.is_empty() {
        words.text("Not used for anything yet").to_owned()
    } else {
        words.text("Used for: {names}").replace("{names}", &money.used_for.join(", "))
    })).wrap());
    let Some(mut text) = open else { return };
    ui.horizontal_wrapped(|ui| {
        ui.label("$");
        let field = ui.add(egui::TextEdit::singleline(&mut text).desired_width(90.0));
        crate::text_menu::attach(field, &mut text);
        ui.data_mut(|d| d.insert_temp(editor, text.clone()));
        let blank = text.trim().is_empty();
        let limit = text.trim().replace(',', ".").parse::<f64>().ok().filter(|l| l.is_finite() && *l >= 0.0);
        let hint = words.text("Enter an amount, or leave it blank for no limit.");
        if ui.add_enabled(blank || limit.is_some(), secondary(words.text("Save"))).on_disabled_hover_text(hint).clicked() {
            if let Some(rules) = app.account_rules.clone() {
                let result = rules.set_limit(&app.store, &service.id, limit);
                if app.act(result).is_some() {
                    ui.data_mut(|d| d.remove_temp::<String>(editor));
                }
            }
        }
        if ui.add(ghost(words.text("Cancel"))).clicked() {
            ui.data_mut(|d| d.remove_temp::<String>(editor));
        }
        ui.label(small(hint));
    });
}

/// Limits for single models, today's use and the less common actions.
fn details(app: &mut JarvisApp, ui: &mut egui::Ui, p: Provider, item: &Item, used: &[UsedToday], now: i64, words: Words) {
    if let Some(q) = &item.quota {
        let general: Vec<_> = jarvis_core::quota::general_windows(q).map(|w| w.label.as_str()).collect();
        for w in q.windows.iter().filter(|w| !general.contains(&w.label.as_str())) {
            quota_bar(ui, w, now, words);
        }
    }
    let mine: Vec<_> = used.iter().filter(|u| u.provider == p.as_str() && u.account == item.id().unwrap_or("")).collect();
    ui.label(small(if mine.is_empty() {
        words.text("Not used today").to_owned()
    } else {
        let names: Vec<_> = mine.iter().map(|u| u.team.as_str()).collect();
        words.text("Today: {tokens} tokens · {names}")
            .replace("{tokens}", &crate::language::tokens(mine.iter().map(|u| u.tokens).sum())).replace("{names}", &names.join(", "))
    }));
    if running(app, p, item.id()).is_empty() {
        ui.label(small(words.text("Nothing is running")));
    }
    let editor = ui.scope_id().with("rename");
    let Some(a) = &item.account else {
        if ui.add(secondary(words.text("Sign in…"))).clicked() {
            app.login(p, None);
        }
        return;
    };
    let Some(mut name) = ui.data_mut(|d| d.get_temp::<String>(editor)) else {
        ui.horizontal(|ui| {
            if ui.add(secondary(words.text("Sign in…"))).clicked() {
                app.login(p, Some(a));
            }
            if ui.add(secondary(words.text("Rename"))).clicked() {
                ui.data_mut(|d| d.insert_temp(editor, a.name.clone()));
            }
        });
        return;
    };
    ui.horizontal(|ui| {
        let field = ui.add(egui::TextEdit::singleline(&mut name).hint_text(words.text("Name")).desired_width(150.0));
        crate::text_menu::attach(field, &mut name);
        ui.data_mut(|d| d.insert_temp(editor, name.clone()));
        if ui.add_enabled(!name.trim().is_empty(), secondary(words.text("Save"))).on_disabled_hover_text(words.text("Enter an account name first.")).clicked() {
            let result = app.store.try_interactive_write(|| app.store.rename_account(&a.id, &name));
            if app.act(result).is_some() {
                ui.data_mut(|d| d.remove_temp::<String>(editor));
                app.dirty = true;
            }
        }
        if ui.add(secondary(words.text("Cancel"))).clicked() {
            ui.data_mut(|d| d.remove_temp::<String>(editor));
        }
    });
}

/// Which chats and teams have an agent working on this account right now.
fn running(app: &JarvisApp, p: Provider, id: Option<&str>) -> Vec<(String, String)> {
    app.snap.chats().flat_map(|chat| {
        chat.members.iter()
            .filter(|m| m.provider == p && m.account_id.as_deref() == id)
            .filter(|m| chat.runtime.get(&m.id).is_some_and(|rt| rt.status.is_busy()))
            .map(|m| {
                let who = if m.is_lead || jarvis_core::assistant::is_direct(chat.id()) { chat.chat_name.clone() } else { format!("{} · {}", chat.chat_name, m.name) };
                (chat.id().to_owned(), who)
            }).collect::<Vec<_>>()
    }).collect()
}

/// The buttons at the end of an account's first line.
#[allow(clippy::too_many_arguments)]
fn actions(app: &mut JarvisApp, ui: &mut egui::Ui, p: Provider, item: &Item, at: usize, of: usize, automatic: bool, words: Words) {
    let id = item.id();
    // A sign-in that has ended is the one thing the owner must do, so it is not hidden.
    if signed_out(app, p, id) && ui.add(secondary(words.text("Sign in…"))).clicked() {
        app.login(p, item.account.as_ref());
    }
    if !automatic && of > 1 {
        for (glyph, hint, earlier, possible) in [
            (egui_phosphor::regular::ARROW_UP, "Use earlier", true, at > 0),
            (egui_phosphor::regular::ARROW_DOWN, "Use later", false, at + 1 < of),
        ] {
            let hint = words.text(hint);
            let button = ui.add_enabled(possible, quiet(glyph)).on_hover_text(hint);
            accessible(ui, &button, egui::Role::Button, &format!("{hint}: {} {}", p.label(), item.name), button.rect, R_SM);
            if button.clicked() {
                let result = app.store.try_interactive_write(|| account_choice::shift(&app.store, p, id, earlier));
                app.act(result);
            }
        }
    }
    let label = words.text(if item.paused { "Resume" } else { "Pause" });
    let button = ui.add(quiet(label));
    accessible(ui, &button, egui::Role::Button, &format!("{label}: {} {}", p.label(), item.name), button.rect, R_SM);
    if button.clicked() {
        let result = app.store.try_interactive_write(|| account_choice::set_paused(&app.store, p, id, !item.paused));
        app.act(result);
    }
}

/// What holds for all accounts of one provider.
fn provider(app: &mut JarvisApp, ui: &mut egui::Ui, p: Provider, words: Words) {
    match p {
        Provider::Codex => {
            let label = words.text("Use a saved reset automatically when all accounts are used up");
            if ui.checkbox(&mut app.prefs.auto_saved_reset, label).changed() {
                app.save_choice();
            }
            ui.add(egui::Label::new(small(words.text("Codex only. Happens when work is waiting and no account opens within 30 minutes. Each use spends one saved reset and is reported in the chat."))).wrap());
            ui.add_space(S2);
        }
        Provider::Claude => {
            ui.add(egui::Label::new(small(words.text("Claude resets can only be used on claude.ai or in the Claude app, under Settings > Usage."))).wrap());
            ui.add_space(S2);
        }
        Provider::OpenCode | Provider::Antigravity => {}
    }
}

/// A Claude reset is used on Claude's own page. Tell Anton, or it waits for the old time.
fn opened_elsewhere(app: &mut JarvisApp, ui: &mut egui::Ui, p: Provider, account: Option<&str>, closed: bool, words: Words) {
    if closed && ui.add(secondary(words.text("I have reset this account on claude.ai"))).clicked() {
        let result = app.store.try_interactive_write(|| resets::mark_open(&app.store, p, account, now_ms()));
        if app.act(result).is_some() {
            app.quotas.lock().unwrap().remove(&jarvis_core::quota::key(p, account));
            app.dirty = true;
        }
    }
}

/// The saved resets of one Codex account, with a button that explains itself before it acts.
fn saved(app: &JarvisApp, ui: &mut egui::Ui, account: Option<&Account>, name: &str, words: Words) {
    let id = account.map(|a| a.id.as_str());
    let now = now_ms();
    let (resets, used) = app.account_page.as_ref()
        .and_then(|page| page.resets.get(&jarvis_core::quota::key(Provider::Codex, id)).cloned()).unwrap_or_default();
    if let Some(used) = used {
        ui.label(small(words.text("Saved reset last used {time}").replace("{time}", &local(used.at))));
    }
    let Some(resets) = resets else { return };
    let left = resets.left(now);
    let key = id.unwrap_or("default").to_owned();
    let store = egui::Id::unique("saved-resets");
    let phases = ui.data_mut(|d| d.get_temp_mut_or_default::<Phases>(store).clone());
    let phase = phases.lock().unwrap_or_else(|e| e.into_inner()).get(&key).copied();
    let set = |next: Option<Phase>| {
        let mut all = phases.lock().unwrap_or_else(|e| e.into_inner());
        match next {
            Some(next) => { all.insert(key.clone(), next); }
            None => { all.remove(&key); }
        }
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(words.text("Saved resets · {count}").replace("{count}", &left.to_string()));
        if let Some(expires) = resets.next(now).and_then(|r| r.expires_at_ms).filter(|_| left > 0) {
            ui.label(small(words.text("The first one expires {time}").replace("{time}", &local(expires))));
        }
        if left > 0 && !matches!(phase, Some(Phase::Confirm | Phase::Busy))
            && ui.add(secondary(words.text("Use a saved reset"))).clicked() {
            set(Some(Phase::Confirm));
        }
    });
    match phase {
        Some(Phase::Confirm) => {
            ui.label(words.text("This uses 1 of {count} saved resets for {account}. Codex fills the limits again and may move the weekly reset day. It costs nothing but cannot be undone.")
                .replace("{count}", &left.to_string()).replace("{account}", name));
            ui.horizontal(|ui| {
                if ui.add(primary(words.text("Use it now"))).clicked() {
                    set(Some(Phase::Busy));
                    if app.run_provider_checks {
                        let (db, account, ctx) = (app.data_dir.join("jarvis.db"), account.cloned(), ui.ctx().clone());
                        let (phases, key) = (phases.clone(), key.clone());
                        std::thread::spawn(move || {
                            let result = resets::redeem_account(db, account, false).map_or_else(|e| {
                                eprintln!("Saved reset: {e:#}");
                                Phase::Failed
                            }, Phase::Done);
                            phases.lock().unwrap_or_else(|e| e.into_inner()).insert(key, result);
                            ctx.request_repaint();
                        });
                    }
                }
                if ui.add(secondary(words.text("Cancel"))).clicked() {
                    set(None);
                }
            });
        }
        Some(Phase::Busy) => { ui.label(small(words.text("Using the saved reset…"))); }
        Some(Phase::Done(Redeemed::Reset | Redeemed::AlreadyUsed)) => {
            ui.colored_label(pal().green, words.text("The reset has been used and the limits have been read again."));
        }
        Some(Phase::Done(Redeemed::NothingToReset | Redeemed::NotNeeded)) => {
            ui.label(small(words.text("There was nothing to reset. The saved reset is still there.")));
        }
        Some(Phase::Done(Redeemed::NoneLeft)) => { ui.label(small(words.text("No saved reset is left."))); }
        Some(Phase::Failed) => {
            ui.colored_label(pal().red, words.text("Could not confirm the reset. Trying again does not spend another one."));
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_or_empty_sum_is_never_minus_zero() {
        assert_eq!(dollars(-0.0), "$0.00");
        assert_eq!(dollars(-0.001), "$0.00");
        assert_eq!(dollars(6.1), "$6.10");
    }

    #[test]
    fn the_age_of_a_reading_uses_the_shared_time_format() {
        let en = Words::new("en");
        assert_eq!(age(en, 0, 125 * 60_000), "Read 2 h 5 min ago");
        assert_eq!(age(en, 1_000, 1_000), "Read 1 min ago");
        assert_eq!(age(Words::new("sv"), 0, 3 * 86_400_000), "Avläst för 3 d sedan");
    }
}
