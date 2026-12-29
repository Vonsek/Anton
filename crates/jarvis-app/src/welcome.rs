//! Start screen: a short welcome and an animated summary of where everything stands,
//! then a fade into the command center.

use crate::app::{JarvisApp, Route};
use crate::language::Words;
use crate::shell::ease;
use crate::theme::{self, *};
use egui::{RichText, vec2, Align2, CornerRadius, Pos2, Rect, Sense};
use jarvis_core::model::*;
use std::time::Instant;

pub struct WelcomeState {
    pub started: Instant,
    /// When Anton was last closed (ms), if ever.
    pub since: Option<i64>,
    pub leaving: Option<Instant>,
    pub(crate) delivered: bool,
    /// Picks today's greeting.
    pub seed: u64,
    name: std::cell::OnceCell<String>,
}

impl WelcomeState {
    pub fn new(since: Option<i64>) -> Self {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        WelcomeState { started: Instant::now(), since, leaving: None, delivered: false, seed, name: Default::default() }
    }
}

const FADE_OUT: f32 = 0.24;

// Some languages use a count-neutral caption for quantities with several plural forms.
fn quantity(count: usize, one: &str, many: &str) -> String {
    let template = if count == 1 { one } else { many };
    template.replace("{count}", &count.to_string())
}

fn done_label(words: Words, count: usize) -> String {
    quantity(count, words.text("{count} task marked done"), words.text("{count} tasks marked done"))
}

fn pending_label(words: Words, count: usize) -> String {
    quantity(count, words.text("{count} approval pending"), words.text("{count} approvals pending"))
}

fn error_label(words: Words, count: usize) -> String {
    quantity(count, words.text("{count} agent with errors"), words.text("{count} agents with errors"))
}

/// One calm status summary line for the welcome screen, the most important first. It has a
/// colour only when something waits or moves.
fn status_summary(app: &JarvisApp, since: Option<i64>) -> (Option<egui::Color32>, String) {
    let words = Words::new(&app.prefs.ui_language);
    let teams = &app.snap.teams;
    let running = teams.iter().filter(|t| t.launched).count();
    let working: usize = teams.iter().map(|t| t.working()).sum();
    let needs = crate::home::todo_count(app);
    let since_ms = since.unwrap_or(i64::MAX);
    let done: usize = if since.is_some() {
        teams.iter().flat_map(|t| t.tasks.iter()).filter(|t| t.status == TaskStatus::Done && t.updated_at > since_ms).count()
    } else {
        teams.iter().map(|t| t.tasks_in(TaskStatus::Done)).sum()
    };
    let mut parts: Vec<String> = Vec::new();
    if needs > 0 {
        parts.push(words.text("{count} waiting").replace("{count}", &needs.to_string()));
    }
    if working > 0 {
        parts.push(quantity(working, words.text("{count} agent working"), words.text("{count} agents working")));
    }
    if done > 0 {
        parts.push(done_label(words, done));
    }
    if running > 0 {
        parts.push(quantity(running, words.text("{count} team running"), words.text("{count} teams running")));
    }
    let dot = if needs > 0 {
        Some(pal().ochre)
    } else if working > 0 {
        Some(pal().blue)
    } else {
        None
    };
    let line = if parts.is_empty() {
        words.text("Everything is ready.").to_owned()
    } else {
        parts.join("  ·  ")
    };
    (dot, line)
}

/// The owner's first name: saved in Settings, else the Windows user name.
pub fn user_name(app: &JarvisApp) -> String {
    let raw = app.snap.user_name.clone().filter(|s| !s.trim().is_empty()).or_else(|| std::env::var("USERNAME").ok()).unwrap_or_default();
    first_name(&raw)
}

pub fn first_name(raw: &str) -> String {
    let first = raw.trim().split(|c: char| c == '.' || c == ' ' || c == '_').next().unwrap_or("").trim().to_string();
    let mut c = first.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// A different greeting each time Anton opens. `seed` picks one, `hour` adds time-of-day ones.
pub fn greeting(name: &str, returning: bool, hour: u32, seed: u64) -> String {
    let n = if name.is_empty() { String::new() } else { format!(", {name}") };
    if !returning {
        return format!("Välkommen{n}");
    }
    let mut options = vec![
        format!("Välkommen tillbaka{n}"),
        format!("Vad kul att se dig igen{n}"),
        format!("Är du här igen{n}?"),
        format!("Där är du ju{n}"),
        format!("Välkommen{n}"),
        format!("Hej hej{n}"),
        format!("Tjena{n}"),
        format!("Läget{n}?"),
        format!("Saknade dig{n}"),
        format!("Redo att bygga{n}?"),
        format!("Teamen har väntat på dig{n}"),
        format!("Allt är redo{n}"),
        format!("Skönt att du är här{n}"),
        format!("Nu kör vi{n}"),
        format!("Vad hittar vi på i dag{n}?"),
        format!("Anton till din tjänst{n}"),
        format!("Snyggt att se dig{n}"),
    ];
    options.extend(match hour {
        5..=9 => vec![format!("God morgon{n}"), format!("Tidigt i dag{n}"), format!("Kaffe och kod{n}?")],
        10..=11 => vec![format!("God förmiddag{n}"), format!("Hej igen{n}")],
        12..=13 => vec![format!("Lunchdags snart{n}"), format!("Hej igen{n}")],
        14..=17 => vec![format!("God eftermiddag{n}"), format!("Hej igen{n}")],
        18..=22 => vec![format!("God kväll{n}"), format!("Kvällspass{n}?")],
        _ => vec![format!("Sent uppe{n}?"), format!("Nattpass{n}?"), format!("Uggla i natt{n}?")],
    });
    options[(seed % options.len() as u64) as usize].clone()
}

/// Keep the animated first line short and speak the greeting in the same language.
fn greeting_lines(locale: &str, name: &str, returning: bool, hour: u32, seed: u64) -> (String, String) {
    let words = Words::new(locale);
    let short = match hour {
        5..=9 => words.text("Good morning"),
        10..=17 => words.text("Hello"),
        _ => words.text("Good evening"),
    };
    if locale == "sv" {
        let spoken = greeting(name, returning, hour, seed);
        let lead = spoken.split(',').next().unwrap_or(short).trim_end_matches('?');
        let line = if name.is_empty() {
            words.text("Welcome").to_owned()
        } else {
            format!("{},", if lead.chars().count() > 11 { short } else { lead })
        };
        return (line, spoken);
    }
    if name.is_empty() {
        let welcome = words.text("Welcome");
        return (welcome.to_owned(), welcome.to_owned());
    }
    let comma = match locale {
        "ar" | "ur" => "،",
        "zh-Hans" => "，",
        "ja" => "、",
        _ => ",",
    };
    let line = format!("{short}{comma}");
    let spoken = if matches!(locale, "zh-Hans" | "ja" | "ko") {
        format!("{name}{comma}{short}")
    } else {
        format!("{line} {name}")
    };
    (line, spoken)
}

#[cfg(test)]
thread_local! {
    static RECENT_TIMESTAMP_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn recent_threads(teams: &[crate::state::TeamView]) -> Vec<&crate::state::TeamView> {
    let mut teams: Vec<_> = teams.iter().collect();
    let timestamp = |message: &Message| {
        #[cfg(test)]
        RECENT_TIMESTAMP_READS.with(|count| count.set(count.get() + 1));
        message.created_at
    };
    // Store::conversation_window orders by (created_at, rowid). Keep sidebar order for ties.
    teams.sort_by_key(|t| std::cmp::Reverse(t.messages.last().map(timestamp)));
    teams
}

fn recent_status(team: &crate::state::TeamView, words: Words) -> (RunStatus, String) {
    let status = team.headline(Words::new("")).0;
    let label = match status {
        RunStatus::Offline => words.text("Stopped").to_owned(),
        RunStatus::NeedsApproval => pending_label(words, team.perms.len()),
        RunStatus::Error => error_label(words, team.count(RunStatus::Error)),
        RunStatus::Starting | RunStatus::Working => words.text("{working} of {total} working")
            .replace("{working}", &team.working().to_string())
            .replace("{total}", &team.members.len().to_string()),
        RunStatus::Paused => format!("{} ({})", words.text("Paused"), team.count(RunStatus::Paused)),
        RunStatus::Idle => team.held().map_or_else(|| words.text("Ready").to_owned(), |why| words.message(why)),
    };
    (status, label)
}

/// What waits for the owner and what moves, the most important first: at most three.
fn current(app: &JarvisApp) -> Vec<&crate::state::TeamView> {
    let urgency = |t: &crate::state::TeamView| crate::shell::urgency(t.headline(Words::new("")).0, t.waits());
    let mut rows: Vec<_> = app.snap.assistant.iter().filter(|t| t.waits() > 0)
        .chain(recent_threads(&app.snap.teams)).chain(&app.snap.threads)
        .map(|t| (urgency(t), t)).filter(|(urgency, _)| *urgency < 2).collect();
    rows.sort_by_key(|(urgency, _)| *urgency);
    rows.into_iter().take(3).map(|(_, t)| t).collect()
}

/// One line for each thread or team that waits or moves. Returns the one the owner opens.
fn current_rows(app: &JarvisApp, ui: &mut egui::Ui, teams: &[&crate::state::TeamView]) -> Option<String> {
    let words = Words::new(&app.prefs.ui_language);
    let mut chosen = None;
    for team in teams {
        let main = team.id() == jarvis_core::assistant::ID;
        let name = if main { jarvis_core::assistant::NAME.to_owned() } else { crate::home::title(words, &team.chat_name) };
        let (status, state) = if team.waits() > 0 {
            (RunStatus::NeedsApproval, words.text("{count} waiting for you").replace("{count}", &team.waits().to_string()))
        } else if jarvis_core::assistant::is_direct(team.id()) {
            (team.headline(words).0, team.now_line(words))
        } else {
            recent_status(team, words)
        };
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::click());
        theme::accessible(ui, &resp, egui::Role::Link, &format!("{} {name}", words.text("Open conversation")), r, R_SM);
        let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
        let p = ui.painter();
        p.rect_filled(r, R_SM, theme::alpha(pal().sunken, h));
        let body = egui::FontId::proportional(14.);
        let shown = crate::home::trim_to(p, &state, r.width() * 0.55, body.clone());
        let state_text = p.layout_no_wrap(shown, body, pal().ink2);
        let x = r.right() - 14. - state_text.size().x;
        p.circle_filled(Pos2::new(x - 12., r.center().y), 4., status_color(status));
        let shown = crate::home::trim_to(p, &name, x - 28. - r.left() - 14., medium(14.));
        p.text(r.left_center() + vec2(14., 0.), Align2::LEFT_CENTER, shown, medium(14.), pal().ink);
        p.galley(Pos2::new(x, r.center().y - state_text.size().y / 2.), state_text, pal().ink2);
        if resp.on_hover_text(format!("{name}\n{state}")).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            chosen = Some(team.id().to_owned());
        }
    }
    chosen
}

/// A short TL;DR of what happened since Anton was last closed: at most four lines.
pub fn tldr(app: &JarvisApp, since: i64) -> Vec<(egui::Color32, String)> {
    let words = Words::new(&app.prefs.ui_language);
    let mut out = vec![];
    // The brief is read aloud. Announce direct replies without quoting the private conversation.
    if app.snap.assistant.as_ref().is_some_and(|chat| {
        chat.messages.iter().rev().take_while(|m| m.created_at > since)
            .any(|m| m.to == USER && m.from == jarvis_core::assistant::NAME)
    }) {
        let reply = words.text("{sender} wrote to you").replace("{sender}", jarvis_core::assistant::NAME);
        out.push((pal().accent_ink, reply));
    }
    for t in &app.snap.teams {
        let name = t.chat_name.as_str();
        let done: Vec<&str> = t.tasks.iter().filter(|x| x.status == TaskStatus::Done && x.updated_at > since).map(|x| x.title.as_str()).collect();
        if !done.is_empty() {
            let mut s = format!("{name} · {}", done_label(words, done.len()));
            s.push_str(&format!(" ({})", done.iter().take(2).copied().collect::<Vec<_>>().join(", ")));
            out.push((pal().green, s));
        }
        if let Some(m) = t.messages.iter().filter(|m| m.to == USER && m.created_at > since).max_by_key(|m| m.created_at) {
            let sender = words.text("{sender} wrote").replace("{sender}", &m.from);
            out.push((pal().accent_ink, format!("{name} · {sender} · {}", jarvis_core::threads::links::preview(&m.text, 90))));
        }
        let errors = t.count(RunStatus::Error);
        if errors > 0 {
            out.push((pal().red, format!("{name} · {}", error_label(words, errors))));
        }
    }
    let waiting = app.snap.pending_total();
    if waiting > 0 {
        out.insert(0, (pal().ochre, pending_label(words, waiting)));
    }
    if out.is_empty() {
        out.push((pal().ink3, words.text("Nothing new since last time.").to_owned()));
    }
    out.truncate(4);
    out
}

/// The morning brief's "today": the calendar, the computer, and what Anton suggests first.
pub fn today(app: &JarvisApp) -> Vec<(egui::Color32, String)> {
    let words = Words::new(&app.prefs.ui_language);
    let mut out = vec![];
    if let Some(events) = app.services.calendar.lock().unwrap().as_ref() {
        let day = chrono::Local::now().format("%a %d %b").to_string();
        for e in events.iter().filter(|e| e.start.starts_with(&day)).take(3) {
            out.push((pal().accent_ink, format!("{} {}", e.start.rsplit(' ').next().unwrap_or(""), e.summary)));
        }
    }
    if let Some(s) = app.services.sys.lock().unwrap().as_ref() {
        use jarvis_core::syswatch::Warning;
        if let Some(warning) = s.warning_details(app.prefs.disk_warn_gb, app.prefs.ram_warn_pct).next() {
            let line = match warning {
                Warning::LowDisk { drive, free_gb } => words.text("{drive} has only {gb} GB free")
                    .replace("{gb}", &format!("{free_gb:.0}"))
                    .replace("{drive}", drive),
                Warning::HighMemory { percent } => words.text("Memory usage is {percent}%")
                    .replace("{percent}", &format!("{percent:.0}")),
                Warning::Unresponsive { name } => words.text("{name} is not responding").replace("{name}", name),
                Warning::Crashed { name, at_ms } => words.text("{name} crashed at {time}")
                    .replace("{time}", &jarvis_core::syswatch::watch::clock(at_ms)).replace("{name}", name),
                Warning::Busy { name, gpu, minutes } => words.text(if gpu {
                    "{name} has used a lot of the graphics card for {minutes} minutes"
                } else {
                    "{name} has used a lot of the processor for {minutes} minutes"
                }).replace("{minutes}", &minutes.to_string()).replace("{name}", name),
            };
            out.push((pal().ochre, line));
        }
    }
    if let Some(first) = crate::home::push_items(app).into_iter().next() {
        out.push((pal().green, words.text("Start with {item}.").replace("{item}", &first.title)));
    } else if !app.snap.teams.is_empty() {
        out.push((pal().green, words.text("Nothing needs your attention.").to_owned()));
    }
    out.truncate(4);
    out
}

pub fn welcome(app: &mut JarvisApp, ui: &mut egui::Ui, activity: &str) {
    let Some(st) = &app.welcome else { return };
    let words = Words::new(&app.prefs.ui_language);
    let swedish = app.prefs.ui_language == "sv";
    // With reduced motion everything is simply there.
    let age = if crate::motion::reduced() { 10.0 } else { st.started.elapsed().as_secs_f32() };
    let since = st.since;
    let leaving = st.leaving.map(|l| l.elapsed().as_secs_f32());
    let screen = ui.max_rect();
    let resp = ui.allocate_rect(screen, Sense::click());
    let p = ui.painter().clone();
    p.rect_filled(screen, 0.0, pal().page);

    let out = leaving.map(|l| 1.0 - ease((l / FADE_OUT).min(1.0))).unwrap_or(1.0);
    let fade = |at: f32, dur: f32| ((age-at)/dur).clamp(0.,1.)*out;
    let rise = |at: f32| (1.-ease((age-at)/0.55))*10.;
    let now = chrono::Local::now();
    let name = st.name.get_or_init(|| user_name(app)).clone();
    let hour = now.format("%H").to_string().parse::<u32>().unwrap_or(12);
    let (greeting, text) = greeting_lines(&app.prefs.ui_language, &name, since.is_some(), hour, st.seed);
    let cx = screen.center().x;
    let total = (screen.width()*0.84).min(1220.);
    let left = cx-total/2.;
    let row_w = total*0.475;
    let bar_y = screen.top()+43.;
    let mut chrome = p.clone();
    chrome.set_opacity(out);
    crate::shell::brand(&chrome,Pos2::new(screen.left()+40.,bar_y));
    let tabs = [("\u{E2C2}",words.text("Home")),("\u{E172}",words.text("Chat")),("\u{E2F8}",words.text("Threads"))];
    let span = tabs.iter().map(|(icon, title)| {
        chrome.layout_no_wrap(format!("{icon}  {title}"), medium(14.), pal().ink).size().x + 24.
    }).fold(101_f32, f32::max).min((screen.width()*0.49/3.).max(85.));
    let nav = Rect::from_center_size(Pos2::new(cx,bar_y),vec2(span*3.+9.,48.));
    chrome.rect_filled(nav,24,pal().cover);
    chrome.rect_stroke(nav,24,egui::Stroke::new(1.,pal().rule),egui::StrokeKind::Inside);
    let mut chat = false;
    let mut threads = false;
    for (i,(icon,title)) in tabs.iter().enumerate() {
        let r = Rect::from_center_size(nav.center()+vec2(span*(i as f32-1.),0.),vec2(span-1.,38.));
        let b = ui.interact(r,egui::Id::unique(("start-tab",i)),Sense::click());
        theme::accessible(ui,&b,egui::Role::Button,title,r,R_MD);
        if i==0 || b.hovered() {chrome.rect_filled(r,19,pal().sunken);}
        let label = format!("{icon}  {title}");
        let measured = chrome.layout_no_wrap(label.clone(),medium(14.),pal().ink);
        let font = medium(14.*((r.width()-12.)/measured.size().x).min(1.));
        chrome.text(r.center(),Align2::CENTER_CENTER,label,font,if i==0 {pal().ink} else {pal().ink2});
        if b.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            chat = i==1;
            threads = i==2;
        }
    }
    let profile = Rect::from_center_size(Pos2::new(screen.right()-60.,bar_y),vec2(38.,38.));
    chrome.circle_filled(profile.center(),19.,theme::mix(pal().sunken,pal().blue,0.15));
    chrome.text(profile.center(),Align2::CENTER_CENTER,name.chars().next().unwrap_or('A'),semibold(16.),pal().ink);
    let settings = ui.interact(profile,egui::Id::unique("start-settings"),Sense::click());
    theme::accessible(ui,&settings,egui::Role::Button,words.text("Settings"),profile,R_LG);
    if settings.on_hover_text(words.text("Settings")).clicked() || threads {
        app.welcome = None;
        app.go(if threads { Route::Home } else { Route::Settings(crate::app::SettingsTab::General) });
        if threads { ui.ctx().memory_mut(|m| m.request_focus(egui::Id::unique("sidebar-search"))); }
        return;
    }
    // Large text or a low window: the field matters more than the date and the big letters.
    let low = screen.height() < 480.;
    let top = if low { bar_y+34. } else { screen.top()+(screen.height()*0.153).clamp(85.,180.) };
    let size = (screen.height()*0.094).min(row_w*0.16).clamp(if low { 28. } else { 43. },92.);
    let baseline = if low { top } else { top+39. };
    let field_y = baseline+2.42*size+if low { 12. } else { 28. };
    let cy = (top+field_y+45.)/2.;
    let art_w = (total*0.595).min((cy-bar_y-8.)*2.7);
    let center = Pos2::new(left+total*0.773,cy);
    let hit = Rect::from_center_size(center,vec2(art_w*0.74,art_w*0.6));
    let hands_free = app.services.voice.is_conversation();
    let voice = app.prefs.voice_input || hands_free;
    let orb = ui.interact(hit,egui::Id::unique("start-glod"),Sense::click());
    let tip = if hands_free {
        words.text("End voice mode")
    } else if voice {
        words.text("Talk to Anton")
    } else {
        words.text("Open the main conversation")
    };
    theme::accessible(ui,&orb,egui::Role::Button,tip,hit,R_LG);
    let hover = crate::motion::hover(ui.ctx(),orb.id,orb.hovered());
    let drift = if crate::motion::reduced() { egui::Vec2::ZERO } else {
        (orb.hover_pos().unwrap_or(center)-center)*0.065*hover
    };
    let mut art = p.clone();
    art.set_opacity(fade(0.,0.46));
    let destination = Pos2::new(screen.left()+38.,screen.top()+240.);
    crate::horizon::paint(&art,destination+(center+drift-destination)*out,56.+(art_w*(1.+0.045*hover)-56.)*out);
    let word = chrome.layout_no_wrap(activity.to_owned(),medium(14.),crate::horizon::tone(activity));
    // A narrow window has no room for it beside the tabs.
    if profile.left()-20.-word.size().x > nav.right()+16. {
        chrome.galley(Pos2::new(profile.left()-20.-word.size().x,bar_y-word.size().y/2.),word,pal().ink2);
    }
    if orb.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        if voice {
            match app.services.voice.phase {
                crate::voice::Phase::Idle => crate::services::start_listening(app,None),
                crate::voice::Phase::Listening(_) => crate::services::stop_listening(app),
                crate::voice::Phase::Transcribing => {}
            }
        } else { chat = true; }
    }
    if !low { chrome.text(Pos2::new(left,top),Align2::LEFT_TOP,format!("{}  ·  {}",Words::new(&app.prefs.ui_language).date(now.date_naive()),now.format("%H:%M")),medium(14.),pal().ink2); }
    let display = if name.is_empty() { if swedish { "till Anton" } else { "Anton" } } else { &name };
    for (word,y,font,at) in [(greeting.as_str(),baseline,medium(size),0.03),(display,baseline+size*1.03,theme::display(size*1.23),0.10)] {
        let measured = p.layout_no_wrap(word.into(),font.clone(),pal().ink);
        let mut fit = font;
        fit.size *= ((row_w-18.)/measured.size().x).min(1.);
        let bounds = p.text(Pos2::new(left,y+rise(at)),Align2::LEFT_TOP,word,fit,theme::alpha(pal().ink,fade(at,0.45)));
        if at>0.05 { p.circle_filled(Pos2::new(bounds.right()+8.,bounds.bottom()-size*0.41),size*0.062,theme::alpha(pal().accent_ink,fade(0.23,0.4))); }
    }
    let rect = Rect::from_min_size(Pos2::new(left,field_y),vec2(row_w,112.));
    let field = egui::Id::unique(("composer", "home"));
    let editing = ui.ctx().memory(|m| m.has_focus(field));
    let mut sent = false;
    let composer = ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        ui.multiply_opacity(fade(0.18, 0.34));
        if leaving.is_some() { ui.disable(); }
        let mut draft = std::mem::take(&mut app.idea);
        let voice = app.prefs.voice_input;
        if let Some(message) = crate::conv::composer(app, ui, "home", &mut draft, words.text("Write to Anton…"), None, voice, None) {
            if leaving.is_none() && app.submit_composer(ui.ctx(), "home", &draft, message, None) {
                crate::conv::clear(app, ui, "home", &mut draft);
                sent = true;
            }
        }
        app.idea = draft;
    });
    let open_text = p.layout_no_wrap(format!("{}  \u{E06C}",words.text("Open Anton")), medium(14.0), pal().accent_ink);
    // Its words start where the greeting starts.
    let btn = Rect::from_min_size(Pos2::new(left - 14.0, composer.response.rect.bottom() + 8.0), vec2(open_text.size().x + 28.0, 36.0));
    let bresp = ui.interact(btn, egui::Id::unique("welcome-continue"), Sense::click());
    theme::accessible(ui, &bresp, egui::Role::Button, words.text("Open Anton"), btn, R_SM);
    let h = crate::motion::hover(ui.ctx(), bresp.id, bresp.hovered());
    p.rect_filled(btn, CornerRadius::same(R_SM), theme::alpha(pal().sunken, h * out));
    p.galley_with_override_text_color(btn.left_center() + vec2(14.0, -open_text.size().y / 2.0), open_text, theme::alpha(pal().accent_ink, fade(0.36, 0.32)));

    // The brief, folded until the owner asks for it: what happened since last time, today,
    // and what is new in Anton if he has not seen it yet.
    let notes = app.release.notes.as_ref()
        .filter(|(_, ms)| app.snap.patch_seen.is_none_or(|seen| *ms > seen));
    let notes_at = notes.as_ref().map(|(_, ms)| *ms);
    let mut cards: Vec<(&str, Vec<(egui::Color32, String)>)> = vec![];
    if let Some(since_ms) = since {
        cards.push((words.text("Since last time"), tldr(app, since_ms)));
    }
    if app.prefs.morning_brief {
        let today = today(app);
        if !today.is_empty() {
            cards.push((words.text("Today"), today));
        }
    }
    if let Some((lines, _)) = &notes {
        cards.push((words.text("What's new"), lines.iter().take(4).map(|l| (pal().blue, l.clone())).collect()));
    }
    // The brief is read aloud once, when the page has appeared.
    if app.prefs.speak_brief && age > 2.0 && out >= 1.0 {
        let flag = egui::Id::unique("brief-spoken");
        if !ui.data(|d| d.get_temp::<bool>(flag).unwrap_or(false)) {
            ui.data_mut(|d| d.insert_temp(flag, true));
            if let Some(ms) = notes_at { ui.data_mut(|d| d.insert_temp(egui::Id::unique("notes-spoken"), ms)); }
            let mut said: Vec<String> = vec![text.clone()];
            for (_, lines) in &cards {
                said.extend(lines.iter().map(|l| l.1.clone()));
            }
            let (v, r) = (app.prefs.voice_name.clone(), app.prefs.voice_rate);
            app.services.voice.speak(&said.join(". "), v.split(" (").next().unwrap_or(""), r);
        }
    }
    let mut selected = None;
    let brief = egui::Id::unique("start-brief");
    let unfolded = ui.data(|d| d.get_temp::<bool>(brief)).unwrap_or(false);
    let list_top = btn.bottom() + if low { 4.0 } else { 12.0 };
    // Three points around it for the focus ring.
    let viewport = Rect::from_min_max(Pos2::new(left - 17.0, list_top),
        Pos2::new(left + row_w + 3.0, (screen.bottom() - 16.0).max(list_top + 1.0)));
    ui.scope_builder(egui::UiBuilder::new().max_rect(viewport).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        egui::ScrollArea::vertical().id_salt("brief").show(ui, |ui| {
            ui.multiply_opacity(fade(0.28,0.44));
            egui::Frame::new().inner_margin(egui::Margin::same(3)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let rows = current(app);
                if rows.is_empty() {
                    let (dot, summary) = status_summary(app, since);
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        if let Some(dot) = dot {
                            let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 4.0, dot);
                        }
                        // Two things are enough here. The rest is in the lists.
                        let short = summary.split("  ·  ").take(2).collect::<Vec<_>>().join("  ·  ");
                        ui.add(egui::Label::new(RichText::new(short).size(14.0).color(pal().ink2)).truncate()).on_hover_text(summary);
                    });
                } else {
                    selected = current_rows(app, ui, &rows);
                }
                if cards.is_empty() { return; }
                ui.add_space(S2);
                let titles = cards.iter().map(|(title, _)| *title).collect::<Vec<_>>().join(" · ");
                let caret = if unfolded { egui_phosphor::regular::CARET_UP } else { egui_phosphor::regular::CARET_DOWN };
                if ui.add(quiet(&format!("{titles}  {caret}"))).clicked() {
                    ui.data_mut(|d| d.insert_temp(brief, !unfolded));
                }
                if !unfolded { return; }
                egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 0)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for (title, lines) in &cards {
                        ui.add_space(S2);
                        ui.label(RichText::new(*title).font(semibold(14.0)).color(pal().ink));
                        for (_, line) in lines {
                            ui.add(egui::Label::new(RichText::new(line).size(14.0).color(pal().ink2)).wrap());
                        }
                    }
                });
            });
        });
    });

    if let Some(id) = selected {
        app.layout.tab = crate::app::TeamTab::Conversation;
        app.welcome = None;
        app.go(if id == jarvis_core::assistant::ID { Route::Home } else { Route::Team(id) });
        return;
    }
    // Leave on Start, Enter or Space.
    let key = !editing && ui.ctx().memory(|m| m.focused().is_none()) && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space));
    let _ = &resp;
    let st = app.welcome.as_mut().unwrap();
    if st.leaving.is_none() && (sent || st.delivered || chat || bresp.clicked() || key) {
        st.leaving = Some(Instant::now());
        // The news counts as seen when it was unfolded or read aloud.
        let spoken = ui.data(|d| d.get_temp::<i64>(egui::Id::unique("notes-spoken")));
        if let Some(ms) = notes_at.filter(|ms| unfolded || spoken == Some(*ms)) {
            let _ = app.store.set_meta("patch_seen", &ms.to_string());
        }
    }
    if leaving.is_some_and(|l| l >= FADE_OUT) {
        app.welcome = None;
        app.route_changed = Instant::now();
        if app.route != Route::Home {
            app.go(Route::Home);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(id: usize, times: impl IntoIterator<Item = i64>) -> crate::state::TeamView {
        let name = format!("team-{id}");
        let messages: Vec<_> = times.into_iter().enumerate().map(|(row, created_at)| Message {
            id: format!("{id}-{row}"), team_id: name.clone(), from: "lead".into(),
            to: USER.into(), text: String::new(), created_at,
        }).collect();
        crate::state::TeamView { chat_name: name, messages: messages.into(), ..Default::default() }
    }

    #[test]
    fn recent_threads_preserve_equal_times_and_fill_empty_slots_in_sidebar_order() {
        let mut teams: Vec<_> = (0..16).map(|id| thread(id, [])).collect();
        let first_three = |teams: &[crate::state::TeamView]| {
            recent_threads(teams).into_iter().take(3).map(|t| t.chat_name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(first_three(&teams), ["team-0", "team-1", "team-2"]);
        teams[4] = thread(4, [1, 4, 4]);
        teams[10] = thread(10, [2, 4]);
        assert_eq!(first_three(&teams), ["team-4", "team-10", "team-0"]);
        teams[15] = thread(15, [1, 4, 7]);
        assert_eq!(first_three(&teams), ["team-15", "team-4", "team-10"]);
    }

    #[test]
    fn recent_threads_read_the_same_number_of_timestamps_for_long_histories() {
        let measure = |rows: i64| {
            let teams: Vec<_> = (0..16).map(|id| {
                let end = 10_000 + i64::try_from((id * 13) % 16).unwrap();
                thread(id, end + 1 - rows..=end)
            }).collect();
            RECENT_TIMESTAMP_READS.with(|count| count.set(0));
            let start = Instant::now();
            for _ in 0..120 {
                let ordered = recent_threads(&teams);
                assert_eq!(ordered[0].chat_name, "team-11");
            }
            let elapsed = start.elapsed();
            let reads = RECENT_TIMESTAMP_READS.with(|count| count.replace(0));
            println!("120 welcome sorts of 16 teams, {rows} messages each: {reads} timestamps in {elapsed:?}");
            reads
        };
        let short = measure(1);
        assert!(short > 0);
        assert_eq!(measure(400), short, "recent conversations rescanned the entire history");
    }

    #[test]
    fn greetings_use_the_name_and_vary() {
        let all: std::collections::HashSet<String> = (0..40).map(|s| greeting("Alex", true, 8, s)).collect();
        assert!(all.len() >= 10, "{all:?}");
        assert!(all.iter().all(|g| g.contains("Alex")));
        assert_eq!(greeting("Alex", false, 8, 3), "Välkommen, Alex");
        assert_eq!(greeting("", false, 8, 3), "Välkommen");
    }

    #[test]
    fn welcome_system_warnings_follow_the_language_and_leave_names_and_protocol_alone() {
        use jarvis_core::syswatch::{Drive, Proc, Snapshot};

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let sup = jarvis_core::supervisor::Supervisor::new(
            db, dir.path().into(), "fixture".into(), std::sync::Arc::new(|_| None),
        );
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        app.snap = Default::default();
        app.prefs.disk_warn_gb = 20;
        app.prefs.ram_warn_pct = 90;
        let samples = [
            Snapshot {
                drives: vec![Drive { letter: "Archive {gb}".into(), free_gb: 3.8, total_gb: 80.0 }],
                ..Default::default()
            },
            Snapshot { ram_used_gb: 19.0, ram_total_gb: 20.0, ..Default::default() },
            Snapshot { hung: vec![Proc { name: "Översikt {percent}".into(), ..Default::default() }], ..Default::default() },
        ];
        let sv = ["Archive {gb} har bara 4 GB ledigt", "Minnet är 95 % fullt", "Översikt {percent} svarar inte"];
        let en = ["Archive {gb} has only 4 GB free", "Memory usage is 95%", "Översikt {percent} is not responding"];
        for (locale, expected) in [("sv", sv), ("en", en), ("sv", sv)] {
            app.prefs.ui_language = locale.into();
            let shown = samples.each_ref().map(|sample| {
                *app.services.sys.lock().unwrap() = Some(sample.clone());
                let lines = today(&app);
                assert_eq!(lines.len(), 1);
                lines[0].1.clone()
            });
            assert_eq!(shown, expected.map(str::to_owned), "{locale}");
            assert_eq!(samples.each_ref().map(|s| s.warnings(20, 90).remove(0)), sv.map(str::to_owned));
        }
    }

    #[test]
    fn welcome_tells_about_a_crash_and_a_heavy_program_in_the_chosen_language() {
        use jarvis_core::syswatch::{watch::clock, Notice, Snapshot};
        let dir = tempfile::tempdir().unwrap();
        let sup = jarvis_core::supervisor::Supervisor::new(
            dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), std::sync::Arc::new(|_| None),
        );
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        app.snap = Default::default();
        let at_ms = 1_790_000_000_000;
        for (notice, sv, en) in [
            (Notice::Crashed { name: "Editor".into(), at_ms }, format!("Editor kraschade klockan {}", clock(at_ms)), format!("Editor crashed at {}", clock(at_ms))),
            (Notice::Busy { name: "Miner".into(), gpu: false, minutes: 20 }, "Miner har använt mycket av processorn i 20 minuter".into(), "Miner has used a lot of the processor for 20 minutes".into()),
            (Notice::Busy { name: "Miner".into(), gpu: true, minutes: 20 }, "Miner har använt mycket av grafikkortet i 20 minuter".into(), "Miner has used a lot of the graphics card for 20 minutes".into()),
        ] {
            let sample = Snapshot { notices: vec![notice], ..Default::default() };
            assert_eq!(sample.warnings(20, 90), [sv.clone()]);
            assert!(!sample.report().contains("Editor") && !sample.report().contains("Miner"), "agents must not see what the owner runs");
            *app.services.sys.lock().unwrap() = Some(sample);
            for (language, text) in [("sv", &sv), ("en", &en)] {
                app.prefs.ui_language = language.into();
                assert_eq!(today(&app)[0].1, *text);
            }
        }
    }

    #[test]
    fn welcome_language_switches_back_without_changing_project_content() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let sup = jarvis_core::supervisor::Supervisor::new(
            db, dir.path().into(), "fixture".into(), std::sync::Arc::new(|_| None),
        );
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        app.snap = Default::default();
        for (locale, ready, quiet) in [
            ("en", "Everything is ready.", "Nothing new since last time."),
            ("sv", "Allt är lugnt och redo.", "Lugnt sedan sist. Inget nytt har hänt."),
            ("en", "Everything is ready.", "Nothing new since last time."),
        ] {
            app.prefs.ui_language = locale.into();
            assert_eq!(status_summary(&app, None).1, ready);
            assert_eq!(tldr(&app, 0)[0].1, quiet);
        }

        let team = Team {
            id: "fixture".into(), name: "Åska {count}".into(), description: String::new(),
            project_path: dir.path().display().to_string(), permission_mode: PermissionMode::Ask,
            isolate_plugins: false, created_at: 1,
        };
        let lead = Member::new(&team.id, "lead", true);
        app.store.create_team(&team, std::slice::from_ref(&lead)).unwrap();
        let task = app.store.create_task(&team.id, "Ändra {sender}", "", None, USER).unwrap();
        app.store.set_task_status(&task.id, TaskStatus::Done).unwrap();
        app.store.post_display_message(&team.id, USER, &lead.name, "Owner text").unwrap();
        app.store.post_display_message(&team.id, &lead.name, USER, "Förslag · {item}").unwrap();
        app.refresh();
        let view = &mut app.snap.teams[0];
        view.launched = true;
        view.chat_name = team.name.clone();
        view.runtime.entry(lead.id.clone()).or_default().status = RunStatus::Working;
        view.perms.push(PermissionRequest {
            id: "pending".into(), team_id: team.id.clone(), member: lead.name.clone(), tool: "Read".into(),
            input: "{}".into(), state: PermissionState::Pending, reason: None, created_at: 2,
        });
        for (locale, running, working, done, pending) in [
            ("en", "1 team running", "1 agent working", "1 task marked done", "1 approval pending"),
            ("sv", "1 team igång", "1 agent jobbar", "1 uppgift klar på tavlan", "1 godkännande väntar"),
            ("en", "1 team running", "1 agent working", "1 task marked done", "1 approval pending"),
        ] {
            app.prefs.ui_language = locale.into();
            let summary = status_summary(&app, Some(0)).1;
            for expected in [running, working, done] {
                assert!(summary.contains(expected), "{locale}: {summary}");
            }
            let rows = tldr(&app, 0);
            assert_eq!(rows[0].1, pending);
            assert!(rows[1].1.contains("Åska {count}") && rows[1].1.contains("Ändra {sender}"));
            assert!(rows[2].1.ends_with("Förslag · {item}"));
            assert_eq!(rows[2].1.contains("lead wrote"), locale == "en");
        }
        let mut second = app.snap.teams[0].clone();
        second.team.as_mut().unwrap().id = "second".into();
        app.snap.teams.push(second);
        let summary = status_summary(&app, Some(0)).1;
        assert!(summary.contains("2 teams running") && summary.contains("2 agents working"), "{summary}");
        assert!(summary.contains("2 tasks marked done"), "{summary}");
        assert_eq!(tldr(&app, 0)[0].1, "2 approvals pending");
    }

    #[test]
    fn morning_brief_includes_direct_reply_after_restart() {
        use jarvis_core::{assistant, receipts::Receipt, store::Store, supervisor::Supervisor};

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let body = "Confidential itinerary fixture";
        let reply = {
            let mut store = Store::open(&db).unwrap();
            assistant::ensure(&mut store, dir.path()).unwrap();
            let reply = store.post_display_message(assistant::ID, assistant::NAME, USER, body).unwrap();
            store.set_meta("last_closed", &(reply.created_at - 1).to_string()).unwrap();
            reply
        };

        let sup = Supervisor::new(db, dir.path().into(), "fixture".into(), std::sync::Arc::new(|_| None));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        app.prefs.ui_language = "en".into();
        let since = app.snap.last_closed.unwrap();
        assert_eq!(since, reply.created_at - 1);
        assert!(app.snap.teams.is_empty());
        // The paired phone's unread summary and the desktop's home counter agree.
        assert_eq!(Receipt::unread_summary(&app.store, assistant::ID).unwrap().unwrap().count, 1);
        assert_eq!(status_summary(&app, Some(since)).1, "1 waiting");
        let suggestions = today(&app);
        assert!(suggestions.iter().any(|(_, text)| text.contains("Anton wrote to you")));
        assert!(suggestions.iter().all(|(_, text)| !text.contains(body)));

        // These rows are also spoken. Announce the event without reading the private reply.
        let rows = tldr(&app, since);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, "Anton wrote to you");
        assert!(!rows[0].1.contains(body));
        assert_eq!(tldr(&app, reply.created_at)[0].1, "Nothing new since last time.");
        assert_eq!(app.unread_for_user(assistant::ID).len(), 1);
    }

    #[test]
    fn welcome_recent_status_and_spoken_greeting_follow_the_current_locale() {
        let mut team = crate::state::TeamView { launched: true, ..Default::default() };
        let agent = Member::new("temporary", "lead", true);
        let id = agent.id.clone();
        team.members.push(agent);
        team.runtime.entry(id.clone()).or_default().status = RunStatus::Working;
        for (locale, title, subtitle) in [
            ("en", "Good morning,", "1 of 1 working"),
            ("sv", "Välkommen,", "1 av 1 jobbar"),
            ("en", "Good morning,", "1 of 1 working"),
        ] {
            let (line, spoken) = greeting_lines(locale, "Alex", false, 8, 3);
            assert_eq!(line, title);
            assert_eq!(spoken, format!("{title} Alex"));
            assert_eq!(recent_status(&team, Words::new(locale)).1, subtitle);
        }
        let en = Words::new("en");
        team.runtime.get_mut(&id).unwrap().status = RunStatus::Error;
        assert_eq!(recent_status(&team, en).1, "1 agent with errors");
        team.runtime.get_mut(&id).unwrap().status = RunStatus::Paused;
        assert_eq!(recent_status(&team, en).1, "Paused (1)");
        team.runtime.get_mut(&id).unwrap().status = RunStatus::Idle;
        assert_eq!(recent_status(&team, en).1, "Ready");
        team.launched = false;
        assert_eq!(recent_status(&team, en).1, "Stopped");

        for language in Words::languages() {
            let words = Words::new(&language.id);
            let (_, spoken) = greeting_lines(&language.id, "Alex {item}", false, 8, 3);
            assert!(spoken.contains("Alex {item}"), "{}", language.id);
            for count in [1, 2, 3, 11, 21, 111] {
                for label in [done_label(words, count), pending_label(words, count), error_label(words, count)] {
                    assert!(label.contains(&count.to_string()) && !label.contains('{'), "{} {label}", language.id);
                }
            }
        }
    }
}
