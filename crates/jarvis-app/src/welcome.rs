//! Start screen: a short welcome and an animated summary of where everything stands,
//! then a fade into the command center.

use crate::app::{JarvisApp, Route};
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

/// One calm status summary line for the welcome screen (no hero-metric stat tiles).
fn status_summary(app: &JarvisApp, since: Option<i64>) -> (egui::Color32, String) {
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
    if running > 0 {
        parts.push(format!("{running} team igång"));
    }
    if working > 0 {
        parts.push(format!("{working} {} jobbar", if working == 1 { "agent" } else { "agenter" }));
    }
    if needs > 0 {
        parts.push(format!("{needs} {} på dig", if needs == 1 { "sak väntar" } else { "saker väntar" }));
    }
    if done > 0 {
        parts.push(format!("{done} {} klara", if done == 1 { "uppgift" } else { "uppgifter" }));
    }
    let dot = if needs > 0 {
        pal().ochre
    } else if working > 0 {
        pal().blue
    } else if running > 0 {
        pal().green
    } else {
        pal().gray
    };
    let line = if parts.is_empty() {
        "Allt är lugnt och redo.".into()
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
        format!("Vad hittar vi på idag{n}?"),
        format!("Anton till din tjänst{n}"),
        format!("Snyggt att se dig{n}"),
    ];
    options.extend(match hour {
        5..=9 => vec![format!("God morgon{n}"), format!("Tidigt idag{n}"), format!("Kaffe och kod{n}?")],
        10..=11 => vec![format!("God förmiddag{n}"), format!("Hej igen{n}")],
        12..=13 => vec![format!("Lunchdags snart{n}"), format!("Hej igen{n}")],
        14..=17 => vec![format!("God eftermiddag{n}"), format!("Hej igen{n}")],
        18..=22 => vec![format!("God kväll{n}"), format!("Kvällspass{n}?")],
        _ => vec![format!("Sent uppe{n}?"), format!("Nattpass{n}?"), format!("Uggla i natt{n}?")],
    });
    options[(seed % options.len() as u64) as usize].clone()
}

const DAYS: [&str; 7] = ["måndag", "tisdag", "onsdag", "torsdag", "fredag", "lördag", "söndag"];
const MONTHS: [&str; 12] = ["januari", "februari", "mars", "april", "maj", "juni", "juli", "augusti", "september", "oktober", "november", "december"];

fn date_line(now: &chrono::DateTime<chrono::Local>) -> String {
    use chrono::Datelike;
    let d = DAYS[now.weekday().num_days_from_monday() as usize];
    format!("{d} {} {}", now.day(), MONTHS[now.month0() as usize])
}

/// The recent threads are the same teams and destinations as the sidebar.
fn recent(app: &JarvisApp, ui: &mut egui::Ui, width: f32) -> Option<String> {
    let words = crate::language::Words::new(&app.prefs.ui_language);
    let mut teams: Vec<_> = app.snap.teams.iter().collect();
    teams.sort_by_key(|t| std::cmp::Reverse(t.messages.iter().map(|m| m.created_at).max()));
    if teams.is_empty() { return None; }
    let mut chosen = None;
    ui.label(RichText::new(words.text("Recent conversations")).font(semibold(20.)).color(pal().ink));
    ui.separator();
    ui.horizontal(|ui| {
        let w = (width-22.)/3.;
        for team in teams.into_iter().take(3) {
            let name = team.chat_name.as_str();
            let (r,resp) = ui.allocate_exact_size(vec2(w,66.),Sense::click());
            theme::accessible(ui,&resp,egui::Role::Link,&format!("{} {name}", words.text("Open conversation")),r,R_MD);
            let tint = theme::name_color(name);
            let h = crate::motion::hover(ui.ctx(),resp.id,resp.hovered());
            let p = ui.painter();
            p.rect_filled(r,R_MD,theme::alpha(pal().sunken,h));
            let center = r.left_center()+vec2(29.,0.);
            p.rect_filled(Rect::from_center_size(center,vec2(46.,46.)),R_MD,theme::mix(pal().raised,tint,0.22+h*0.15));
            p.text(center,Align2::CENTER_CENTER,name.chars().take(2).collect::<String>().to_uppercase(),semibold(16.),tint);
            let (status,line) = team.headline();
            let subtitle = if team.launched { line } else { "Avstängt".into() };
            for (text,offset,font,ink) in [(name,-11.,semibold(16.),pal().ink),(&subtitle,12.,medium(14.),pal().ink2)] {
                let clipped = crate::home::trim_to(p,text,w-82.,font.clone());
                p.text(r.left_center()+vec2(66.,offset),Align2::LEFT_CENTER,clipped,font,ink);
            }
            if team.launched { p.circle_filled(center+vec2(18.,18.),4.,status_color(status)); }
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() { chosen = Some(team.id().to_owned()); }
        }
    });
    ui.add_space(12.);
    chosen
}

/// A short TL;DR of what happened since Anton was last closed: at most four lines.
pub fn tldr(app: &JarvisApp, since: i64) -> Vec<(egui::Color32, String)> {
    let mut out = vec![];
    for t in &app.snap.teams {
        let name = t.chat_name.as_str();
        let done: Vec<&str> = t.tasks.iter().filter(|x| x.status == TaskStatus::Done && x.updated_at > since).map(|x| x.title.as_str()).collect();
        if !done.is_empty() {
            let mut s = format!("{name}: {} {} klara", done.len(), if done.len() == 1 { "uppgift" } else { "uppgifter" });
            s.push_str(&format!(" ({})", done.iter().take(2).copied().collect::<Vec<_>>().join(", ")));
            out.push((pal().green, s));
        }
        if let Some(m) = t.messages.iter().filter(|m| m.to == USER && m.created_at > since).max_by_key(|m| m.created_at) {
            out.push((pal().accent_ink, format!("{name}, {} skrev: {}", m.from, jarvis_core::supervisor::one_line(&m.text, 90))));
        }
        let errors = t.count(RunStatus::Error);
        if errors > 0 {
            out.push((pal().red, format!("{name}: {errors} {} har fel", if errors == 1 { "agent" } else { "agenter" })));
        }
    }
    let waiting = app.snap.pending_total();
    if waiting > 0 {
        out.insert(0, (pal().ochre, format!("{waiting} {} väntar på ditt OK", if waiting == 1 { "godkännande" } else { "godkännanden" })));
    }
    if out.is_empty() {
        out.push((pal().ink3, "Lugnt sedan sist. Inget nytt har hänt.".into()));
    }
    out.truncate(4);
    out
}

/// The morning brief's "today": the calendar, the computer, and what Anton suggests first.
pub fn today(app: &JarvisApp) -> Vec<(egui::Color32, String)> {
    let mut out = vec![];
    if let Some(events) = app.services.calendar.lock().unwrap().as_ref() {
        let day = chrono::Local::now().format("%a %d %b").to_string();
        for e in events.iter().filter(|e| e.start.starts_with(&day)).take(3) {
            out.push((pal().accent_ink, format!("{} {}", e.start.rsplit(' ').next().unwrap_or(""), e.summary)));
        }
    }
    if let Some(s) = app.services.sys.lock().unwrap().as_ref() {
        for w in s.warnings(app.prefs.disk_warn_gb, app.prefs.ram_warn_pct).into_iter().take(1) {
            out.push((pal().ochre, w));
        }
    }
    if let Some(first) = crate::home::push_items(app).into_iter().next() {
        out.push((pal().green, format!("Föreslår att du börjar med: {}", first.title)));
    } else if !app.snap.teams.is_empty() {
        out.push((pal().green, "Inget väntar på dig. Teamen jobbar vidare själva.".into()));
    }
    out.truncate(4);
    out
}

pub fn welcome(app: &mut JarvisApp, ui: &mut egui::Ui, activity: &str) {
    let Some(st) = &app.welcome else { return };
    let words = crate::language::Words::new(&app.prefs.ui_language);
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
    let text = greeting(&name, since.is_some(), hour, st.seed);
    let cx = screen.center().x;
    let total = (screen.width()*0.84).min(1220.);
    let left = cx-total/2.;
    let row_w = total*0.475;
    let center_x = left+row_w*0.5;
    let bar_y = screen.top()+43.;
    let mut chrome = p.clone();
    chrome.set_opacity(out);
    crate::shell::brand(&chrome,Pos2::new(screen.left()+40.,bar_y));
    let tabs = [("\u{E2C2}",words.text("Home")),("\u{E172}",words.text("Chat")),("\u{E2F8}",words.text("Conversations"))];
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
    let top = screen.top()+(screen.height()*0.153).clamp(85.,180.);
    let size = (screen.height()*0.094).min(row_w*0.16).clamp(43.,92.);
    let baseline = top+39.;
    let status_y = baseline+2.42*size+23.;
    let cy = (top+status_y+94.)/2.;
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
    chrome.text(Pos2::new(profile.left()-20.,bar_y),Align2::RIGHT_CENTER,activity,medium(14.),pal().accent_ink);
    if orb.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        if voice {
            match app.services.voice.phase {
                crate::voice::Phase::Idle => crate::services::start_listening(app,None),
                crate::voice::Phase::Listening(_) => crate::services::stop_listening(app),
                crate::voice::Phase::Transcribing => {}
            }
        } else { chat = true; }
    }
    chrome.text(Pos2::new(left,top),Align2::LEFT_TOP,format!("{}  ·  {}",if swedish { date_line(&now) } else { now.format("%Y-%m-%d").to_string() },now.format("%H:%M")),medium(14.),pal().ink2);
    let greeting = if name.is_empty() { words.text("Welcome").to_owned() } else if !swedish {
        let salutation = match hour {
            5..=9 => words.text("Good morning"),
            10..=17 => words.text("Hello"),
            _ => words.text("Good evening"),
        };
        format!("{salutation},")
    } else {
        let lead = text.split(',').next().unwrap_or("Hej").trim_end_matches('?');
        let short = match hour {5..=9=>"God morgon",10..=17=>"Hej",_=>"God kväll"};
        format!("{},",if lead.chars().count()>11 { short } else { lead })
    };
    let display = if name.is_empty() { if swedish { "till Anton" } else { "Anton" } } else { &name };
    for (word,y,font,at) in [(greeting.as_str(),baseline,medium(size),0.03),(display,baseline+size*1.03,theme::display(size*1.23),0.10)] {
        let measured = p.layout_no_wrap(word.into(),font.clone(),pal().ink);
        let mut fit = font;
        fit.size *= ((row_w-18.)/measured.size().x).min(1.);
        let bounds = p.text(Pos2::new(left,y+rise(at)),Align2::LEFT_TOP,word,fit,theme::alpha(pal().ink,fade(at,0.45)));
        if at>0.05 { p.circle_filled(Pos2::new(bounds.right()+8.,bounds.bottom()-size*0.41),size*0.062,theme::alpha(pal().accent_ink,fade(0.23,0.4))); }
    }
    let (dot,summary) = status_summary(app,since);
    let summary = if row_w < 460. && summary.matches('·').count()>1 {
        summary.split("  ·  ").skip(1).take(2).collect::<Vec<_>>().join("  ·  ")
    } else { summary };
    let summary = crate::home::trim_to(&p,&summary,row_w-22.,medium(14.));
    chrome.circle_filled(Pos2::new(left+5.,status_y+10.),4.,dot);
    chrome.text(Pos2::new(left+20.,status_y),Align2::LEFT_TOP,summary,medium(14.),pal().ink2);
    let rect = Rect::from_min_size(Pos2::new(left,status_y+49.),vec2(row_w,112.));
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
    let btn = Rect::from_center_size(Pos2::new(center_x, composer.response.rect.bottom() + 28.0), vec2(178.0, 36.0));
    let bresp = ui.interact(btn, egui::Id::unique("welcome-continue"), Sense::click());
    theme::accessible(ui, &bresp, egui::Role::Button, words.text("Open Anton"), btn, theme::R_MD);
    let h = crate::motion::hover(ui.ctx(), bresp.id, bresp.hovered());
    p.rect_filled(btn, CornerRadius::same(18), theme::alpha(pal().sunken, h * out));
    p.text(btn.center(), Align2::CENTER_CENTER, format!("{}  \u{E06C}",words.text("Open Anton")), medium(14.0), theme::alpha(pal().accent_ink, fade(0.36, 0.32)));

    // Two cards under Start, side by side: a TL;DR of what happened since last time,
    // and what the Anton team built (patch notes) if you have not seen it yet.
    let notes = app.release.notes.as_ref()
        .filter(|(_, ms)| app.snap.patch_seen.is_none_or(|seen| *ms > seen));
    let notes_at = notes.as_ref().map(|(_, ms)| *ms);
    let day_title = format!("\u{E472}  {}", words.text("Today"));
    let news_title = format!("\u{E6A2}  {}", words.text("What's new"));
    let mut cards: Vec<(&str, egui::Color32, Vec<(egui::Color32, String)>)> = vec![];
    if let Some(since_ms) = since {
        cards.push((words.text("Since last time"), pal().accent_ink, tldr(app, since_ms)));
    }
    if app.prefs.morning_brief {
        let today = today(app);
        if !today.is_empty() {
            cards.push((&day_title, pal().ochre, today));
        }
    }
    if let Some((lines, _)) = &notes {
        cards.push((&news_title, pal().blue, lines.iter().take(4).map(|l| (pal().blue, l.clone())).collect()));
    }
    // The brief is read aloud once, when the cards have appeared.
    if app.prefs.speak_brief && age > 2.0 && out >= 1.0 {
        let flag = egui::Id::unique("brief-spoken");
        if !ui.data(|d| d.get_temp::<bool>(flag).unwrap_or(false)) {
            ui.data_mut(|d| d.insert_temp(flag, true));
            let mut said: Vec<String> = vec![text.clone()];
            for (_, _, lines) in &cards {
                said.extend(lines.iter().map(|l| l.1.clone()));
            }
            let (v, r) = (app.prefs.voice_name.clone(), app.prefs.voice_rate);
            app.services.voice.speak(&said.join(". "), v.split(" (").next().unwrap_or(""), r);
        }
    }
    let mut selected = None;
    {
        let gap = 16.0;
        let n = cards.len().max(1) as f32;
        let w = (total - gap * (n - 1.0)) / n;
        let body = egui::FontId::proportional(14.0);
        // Lines wrap instead of being cut off; every card gets the height of the tallest.
        let laid: Vec<Vec<std::sync::Arc<egui::Galley>>> = cards
            .iter()
            .map(|c| c.2.iter().map(|(_, l)| p.layout(l.clone(), body.clone(), pal().ink, w - 56.0)).collect())
            .collect();
        let h = laid.iter().map(|g| 50.0 + g.iter().map(|g| g.size().y + 6.0).sum::<f32>()).fold(0.0, f32::max);
        let top = btn.bottom() + (screen.height()*0.04).min(42.);
        let viewport = Rect::from_min_max(Pos2::new(left - 4.0, top - 2.0),
            Pos2::new(left + total + 14.0, (screen.bottom() - 18.0).max(top + 1.0)));
        ui.scope_builder(egui::UiBuilder::new().max_rect(viewport).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
            egui::ScrollArea::vertical().id_salt("brief").show(ui, |ui| {
                ui.multiply_opacity(fade(0.28,0.44));
                selected = recent(app,ui,total);
                if cards.is_empty() { return; }
                let origin = ui.cursor().top() + 2.0;
                ui.allocate_space(vec2(total, h + 10.0));
                let p = ui.painter();
                for (ci, (title, _, lines)) in cards.iter().enumerate() {
                    let at = 0.46 + ci as f32 * 0.08;
                    let a = fade(at, 0.5);
                    let x = left + ci as f32 * (w + gap);
                    let r = Rect::from_min_size(Pos2::new(x, origin + rise(at)), vec2(w, h));
                    p.rect_filled(r, CornerRadius::same(theme::R_LG), theme::alpha(pal().raised, a));
                    p.rect_stroke(r, CornerRadius::same(theme::R_LG), egui::Stroke::new(1.0, theme::alpha(pal().rule, a)), egui::StrokeKind::Inside);
                    p.text(r.min + vec2(18.0, 14.0), Align2::LEFT_TOP, *title, semibold(16.0), theme::alpha(pal().ink, a));
                    let mut y = r.top() + 42.0;
                    for (i, ((c, _), g)) in lines.iter().zip(&laid[ci]).enumerate() {
                        let la = fade(at + 0.15 + i as f32 * 0.08, 0.4);
                        p.circle_filled(Pos2::new(r.left() + 24.0, y + 9.0), 3.0, theme::alpha(*c, la));
                        p.galley_with_override_text_color(Pos2::new(r.left() + 36.0, y), g.clone(), theme::alpha(pal().ink, la));
                        y += g.size().y + 6.0;
                    }
                }
            });
        });
    }

    if let Some(id) = selected {
        app.layout.tab = crate::app::TeamTab::Conversation;
        app.welcome = None;
        app.go(Route::Team(id));
        return;
    }
    // Leave on Start, Enter or Space.
    let key = !editing && ui.ctx().memory(|m| m.focused().is_none()) && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space));
    let _ = &resp;
    let st = app.welcome.as_mut().unwrap();
    if st.leaving.is_none() && (sent || st.delivered || chat || bresp.clicked() || key) {
        st.leaving = Some(Instant::now());
        if let Some(ms) = notes_at {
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

    #[test]
    fn greetings_use_the_name_and_vary() {
        let all: std::collections::HashSet<String> = (0..40).map(|s| greeting("Alex", true, 8, s)).collect();
        assert!(all.len() >= 10, "{all:?}");
        assert!(all.iter().all(|g| g.contains("Alex")));
        assert_eq!(greeting("Alex", false, 8, 3), "Välkommen, Alex");
        assert_eq!(greeting("", false, 8, 3), "Välkommen");
    }
}
