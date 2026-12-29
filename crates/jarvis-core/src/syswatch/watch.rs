//! What Anton notices by himself: a game in use, a crash, and a program that stays heavy.
//! Every rule works on plain readings and a given time. Names stay in memory and are never saved.

use crate::store::Store;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// Time between two looks at the computer. A game counts from its second look.
pub(crate) const CHECK_MS: i64 = 9_000;
/// Two looks further apart than this say nothing about the time between them.
const GAP_MS: i64 = 60_000;
/// A game that is still running may be out of sight this long before heavy work goes on.
const AWAY_MS: i64 = 5 * 60_000;
/// Percent of the graphics card's drawing part. Video and ordinary windows stay well below.
const GAME_GPU: f64 = 20.0;
/// Percent of the whole processor, and of the busiest part of the graphics card.
const HEAVY_CPU: f64 = 25.0;
const HEAVY_GPU: f64 = 50.0;
const HEAVY_MS: i64 = 20 * 60_000;
const HOUR_MS: i64 = 60 * 60_000;

/// Never games, even though they fill the screen or are on Windows' own list of games.
const NOT_GAMES: &[&str] = &[
    // Windows itself, and the frame around apps from the Store.
    "explorer", "dwm", "lockapp", "searchhost", "shellexperiencehost", "startmenuexperiencehost", "applicationframehost", "mstsc",
    // Browsers.
    "chrome", "msedge", "msedgewebview2", "firefox", "brave", "opera", "opera_gx", "vivaldi", "arc", "chromium", "librewolf", "zen",
    // Films, music and photos.
    "vlc", "mpv", "mpvnet", "mpc-hc", "mpc-hc64", "mpc-be", "mpc-be64", "potplayer", "potplayermini64", "wmplayer", "kodi", "plex", "plexhtpc",
    "stremio", "microsoft.media.player", "video.ui", "netflix", "spotify", "photos",
    // Presentations, meetings and recording.
    "powerpnt", "soffice", "soffice.bin", "simpress", "keynote", "acrobat", "acrord32", "zoom", "teams", "ms-teams", "slack", "discord", "obs64", "obs32",
    // Making things.
    "blender", "resolve", "photoshop", "afterfx", "adobe premiere pro", "code", "cursor", "devenv", "unity", "unrealeditor", "godot",
    // Shops that start games.
    "steam", "steamwebhelper", "epicgameslauncher", "galaxyclient", "battle.net", "eadesktop",
];

/// Process number and start time. Windows gives the same number to new programs.
pub(crate) type Id = (u32, i64);

#[derive(Clone, Debug, Default)]
pub(crate) struct Process {
    pub id: Id,
    pub parent: u32,
    pub name: String,
    /// Services run in a session of their own, away from the owner's programs.
    pub session: u32,
    pub cpu_100ns: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Gpu {
    /// The busiest part of the card, then the part that draws, then the part that reads video.
    pub most: f64,
    pub drawing: f64,
    pub video: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct Crash {
    pub name: String,
    pub pid: u32,
    pub at_ms: i64,
    /// A program under development, such as one that a build has just made.
    pub development: bool,
}

/// One look at the computer. A reading that failed is `None`, never zero.
#[derive(Clone, Debug, Default)]
pub(crate) struct Reading {
    pub me: u32,
    pub cores: u32,
    /// The window in front, and whether it fills the screen without a frame.
    pub front: Option<(u32, bool)>,
    /// Windows says that a Direct3D program owns the whole screen.
    pub owns_screen: bool,
    pub presenting: bool,
    pub processes: Option<Vec<Process>>,
    pub gpu: Option<HashMap<u32, Gpu>>,
    /// Programs in Anton's own group, also when the one that started them is gone.
    pub job: Vec<u32>,
    pub crashes: Vec<Crash>,
}

/// Something the owner is told once.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Notice {
    Crashed { name: String, at_ms: i64 },
    Busy { name: String, gpu: bool, minutes: i64 },
}

struct Game {
    id: Id,
    first: i64,
    seen: i64,
    on: bool,
}

#[derive(Default)]
pub(crate) struct Watch {
    start: Option<i64>,
    game: Option<Game>,
    /// Programs that have been games, so that their load is no news.
    games: HashSet<Id>,
    /// Anton and everything he started, as of the latest list.
    own: HashSet<Id>,
    cpu: HashMap<Id, u64>,
    cpu_at: i64,
    /// First and latest time each program was heavy, for the processor or the graphics card.
    heavy: HashMap<(Id, bool), (i64, i64)>,
    told: HashMap<(String, bool), i64>,
    crashed: HashMap<String, i64>,
}

impl Watch {
    pub fn playing(&self) -> bool {
        self.game.as_ref().is_some_and(|g| g.on)
    }

    /// `known_game` asks Windows' own list of games. It is only called when the answer matters.
    pub fn step(&mut self, now: i64, r: &Reading, known_game: &mut dyn FnMut(u32) -> bool) -> Vec<Notice> {
        // The list from the look before still has the program that has crashed.
        let mut notices = self.crashes(now, r);
        if let Some(all) = &r.processes {
            self.own = own(all, r);
            self.games.retain(|id| all.iter().any(|p| p.id == *id));
        }
        self.follow_game(now, r, known_game);
        self.load(now, r, known_game, &mut notices);
        notices
    }

    fn crashes(&mut self, now: i64, r: &Reading) -> Vec<Notice> {
        let start = *self.start.get_or_insert(now);
        self.crashed.retain(|_, at| now - *at <= HOUR_MS);
        let mut notices = vec![];
        for c in &r.crashes {
            // Agents run into failing programs all the time, and see it themselves.
            if c.at_ms < start || now - c.at_ms > HOUR_MS || c.development || self.own.iter().any(|(pid, _)| *pid == c.pid) {
                continue;
            }
            // A program that keeps crashing is one piece of news until it has been well for an hour.
            if self.crashed.insert(c.name.to_lowercase(), now).is_none() {
                notices.push(Notice::Crashed { name: c.name.clone(), at_ms: c.at_ms });
            }
        }
        notices
    }

    fn follow_game(&mut self, now: i64, r: &Reading, known_game: &mut dyn FnMut(u32) -> bool) {
        if let Some(g) = &self.game {
            let closed = r.processes.as_ref().is_some_and(|all| !all.iter().any(|p| p.id == g.id));
            if closed || now - g.seen > if g.on { AWAY_MS } else { GAP_MS } {
                self.game = None;
            }
        }
        let Some(id) = self.front_game(r, known_game) else { return };
        match &mut self.game {
            Some(g) if g.id == id => {
                g.seen = now;
                g.on |= now - g.first >= CHECK_MS;
            }
            // From one game straight to another is still playing.
            other => *other = Some(Game { id, first: now, seen: now, on: self.games.contains(&id) || other.as_ref().is_some_and(|g| g.on) }),
        }
        if self.playing() {
            self.games.insert(id);
        }
    }

    fn front_game(&self, r: &Reading, known_game: &mut dyn FnMut(u32) -> bool) -> Option<Id> {
        let (pid, fills_screen) = r.front?;
        let p = r.processes.as_ref()?.iter().find(|p| p.id.0 == pid)?;
        if r.presenting || self.own.contains(&p.id) || NOT_GAMES.contains(&p.name.to_lowercase().as_str()) {
            return None;
        }
        // Menus, films and pauses inside a game draw little.
        if self.games.contains(&p.id) {
            return Some(p.id);
        }
        let full = fills_screen || r.owns_screen;
        let gpu = r.gpu.as_ref().map(|all| all.get(&pid).copied().unwrap_or_default());
        let draws = gpu.is_some_and(|g| g.drawing >= GAME_GPU);
        let video = gpu.is_some_and(|g| g.video >= 1.0);
        let game = (full || draws) && known_game(pid)
            || full && draws && !video
            || r.owns_screen && gpu.is_none();
        game.then_some(p.id)
    }

    fn load(&mut self, now: i64, r: &Reading, known_game: &mut dyn FnMut(u32) -> bool, notices: &mut Vec<Notice>) {
        let Some(all) = &r.processes else { return };
        let before = std::mem::replace(&mut self.cpu, all.iter().map(|p| (p.id, p.cpu_100ns)).collect());
        let elapsed = now - std::mem::replace(&mut self.cpu_at, now);
        let room = elapsed as f64 * 10_000.0 * f64::from(r.cores.max(1));
        let session = all.iter().find(|p| p.id.0 == r.me).map(|p| p.session);
        // What the owner has in front is no surprise. The heavy part can be another process of it.
        let front = r.front.and_then(|(pid, _)| all.iter().find(|p| p.id.0 == pid)).map(|p| p.name.as_str());
        self.told.retain(|_, at| now - *at < 24 * HOUR_MS);
        for p in all {
            let cpu = before.get(&p.id).filter(|_| (1..=GAP_MS).contains(&elapsed))
                .map(|was| p.cpu_100ns.saturating_sub(*was) as f64 / room * 100.0);
            let gpu = r.gpu.as_ref().and_then(|g| g.get(&p.id.0)).map(|g| g.most);
            for (is_gpu, high) in [(false, cpu.is_some_and(|v| v >= HEAVY_CPU)), (true, gpu.is_some_and(|v| v >= HEAVY_GPU))] {
                let key = (p.id, is_gpu);
                if p.id.0 == 0 || Some(p.session) != session || front == Some(p.name.as_str())
                    || self.own.contains(&p.id) || self.games.contains(&p.id) || p.name.eq_ignore_ascii_case("dwm") {
                    self.heavy.remove(&key);
                    continue;
                }
                if !high { continue; }
                let (since, last) = self.heavy.entry(key).or_insert((now, now));
                if now - *last > GAP_MS { *since = now; }
                *last = now;
                let minutes = (now - *since) / 60_000;
                let name = (p.name.to_lowercase(), is_gpu);
                if now - *since < HEAVY_MS || self.told.contains_key(&name) { continue; }
                if known_game(p.id.0) {
                    self.games.insert(p.id);
                    continue;
                }
                self.told.insert(name, now);
                notices.push(Notice::Busy { name: p.name.clone(), gpu: is_gpu, minutes });
            }
        }
        // A short dip is still the same work.
        self.heavy.retain(|_, (_, last)| now - *last <= GAP_MS);
    }
}

/// Anton, his group, and everything they have started.
fn own(all: &[Process], r: &Reading) -> HashSet<Id> {
    let mut by_age: Vec<_> = all.iter().collect();
    by_age.sort_by_key(|p| p.id.1);
    let mut own: HashMap<u32, i64> = HashMap::new();
    for p in by_age {
        // A parent that is younger than its child only has the old number of the real one.
        if p.id.0 == r.me || r.job.contains(&p.id.0) || own.get(&p.parent).is_some_and(|at| *at <= p.id.1) {
            own.insert(p.id.0, p.id.1);
        }
    }
    own.into_iter().collect()
}

/// The clock time of a crash, as the owner reads it.
pub fn clock(at_ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(at_ms).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

/// The program name without `.exe`, short enough for one line. A service adds its own name after it.
pub(crate) fn plain_name(file: &str) -> String {
    let end = file.to_ascii_lowercase().rfind(".exe").unwrap_or(file.len());
    file[..end].chars().filter(|c| !c.is_control()).take(60).collect()
}

/// Reads one record of Windows' "Application Error". `None` for anything else.
pub(crate) fn crash_from(xml: &str) -> Option<Crash> {
    // The values have the same order in every version. Older ones leave out their names.
    let values: Vec<String> = xml.split("<Data").skip(1).filter_map(|d| {
        let value = d.split_once('>')?.1.split('<').next()?;
        Some(value.replace("&lt;", "<").replace("&gt;", ">").replace("&apos;", "'").replace("&quot;", "\"").replace("&amp;", "&"))
    }).collect();
    let time = xml.split_once("SystemTime=")?.1.split(['\'', '"']).nth(1)?;
    let name = plain_name(values.first()?);
    // The shared host of Windows' services tells the owner nothing.
    if name.is_empty() || name.eq_ignore_ascii_case("svchost") {
        return None;
    }
    let path = values.get(10).map(|p| p.to_lowercase()).unwrap_or_default();
    Some(Crash {
        name,
        pid: values.get(8).and_then(|p| u32::from_str_radix(p.trim_start_matches("0x"), 16).ok()).unwrap_or(0),
        at_ms: chrono::DateTime::parse_from_rfc3339(time).ok()?.timestamp_millis(),
        development: path.split(['\\', '/']).any(|part| matches!(part, "debug" | "deps" | "target")),
    })
}

// ---------- handing over ----------

/// From the check in the background to the next computer sample.
static NOTICES: Mutex<Vec<(i64, Notice)>> = Mutex::new(Vec::new());

pub(crate) fn post(now: i64, notices: Vec<Notice>) {
    let mut waiting = NOTICES.lock().unwrap_or_else(|e| e.into_inner());
    // Nobody collects them while the owner has turned the messages off.
    waiting.retain(|(at, _)| now - at <= AWAY_MS);
    waiting.extend(notices.into_iter().map(|n| (now, n)));
}

pub(crate) fn collect(now: i64) -> Vec<Notice> {
    post(now, vec![]);
    std::mem::take(&mut *NOTICES.lock().unwrap_or_else(|e| e.into_inner())).into_iter().map(|(_, n)| n).collect()
}

const IN_USE: &str = "game_in_use_until";
const IN_USE_MS: i64 = 90_000;

/// Applies the owner's choice, and lets the agents' own processes know until when a game is in use.
/// Only a time is saved, and it runs out by itself if Anton stops.
pub fn share_playing(s: &Store, playing: bool, now: i64) -> bool {
    let playing = playing && crate::prefs::Prefs::load(s).wait_while_playing;
    let left = s.get_meta(IN_USE).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0) - now;
    let result = match playing {
        true if !(IN_USE_MS / 2..=IN_USE_MS).contains(&left) => s.set_meta(IN_USE, &(now + IN_USE_MS).to_string()),
        false if left > 0 => s.set_meta(IN_USE, "0"),
        _ => Ok(()),
    };
    if let Err(e) = result {
        eprintln!("Could not share that a game is in use: {e:#}");
    }
    playing
}

pub fn game_in_use(s: &Store, now: i64) -> bool {
    let left = s.get_meta(IN_USE).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0) - now;
    (1..=IN_USE_MS).contains(&left)
}

/// Whether a command that an agent is about to run is a build or a test.
pub fn is_heavy_command(command: &str) -> bool {
    matches!(crate::turn::command(command), crate::turn::What::Build | crate::turn::What::Test)
}

/// Waits until the game is over. False when it is still in use after `limit_ms`.
pub fn wait_for_game(limit_ms: i64, now: impl Fn() -> i64, in_use: impl Fn(i64) -> bool, pause: impl Fn()) -> bool {
    let start = now();
    while in_use(now()) {
        if now() - start >= limit_ms {
            return false;
        }
        pause();
    }
    true
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
