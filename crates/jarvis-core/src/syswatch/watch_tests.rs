//! Made-up readings and made-up times only.
use super::*;

const ME: u32 = 100;
const GAME: u32 = 200;
const EDITOR: u32 = 300;
const T0: i64 = 1_790_000_000_000;
const TICK: i64 = 10_000;

fn process(pid: u32, name: &str) -> Process {
    Process { id: (pid, 1_000 + i64::from(pid)), parent: 4, name: name.into(), session: 1, cpu_100ns: 0 }
}

fn desk() -> Reading {
    Reading {
        me: ME,
        cores: 8,
        processes: Some(vec![process(ME, "jarvis"), process(GAME, "Castle"), process(EDITOR, "Editor")]),
        gpu: Some(HashMap::new()),
        ..Default::default()
    }
}

fn in_front(pid: u32, fills_screen: bool, drawing: f64, video: f64) -> Reading {
    Reading {
        front: Some((pid, fills_screen)),
        gpu: Some(HashMap::from([(pid, Gpu { most: drawing.max(video), drawing, video })])),
        ..desk()
    }
}

/// Follows a watch through time, one look every tenth second.
struct Clock {
    watch: Watch,
    now: i64,
    known: Vec<u32>,
}

impl Clock {
    fn new() -> Self {
        Self { watch: Watch::default(), now: T0, known: vec![] }
    }

    fn look(&mut self, r: &Reading) -> Vec<Notice> {
        self.now += TICK;
        let known = self.known.clone();
        self.watch.step(self.now, r, &mut |pid| known.contains(&pid))
    }

    fn plays_after(&mut self, looks: usize, r: &Reading) -> bool {
        for _ in 0..looks {
            assert!(self.look(r).is_empty());
        }
        self.watch.playing()
    }
}

#[test]
fn a_full_screen_program_that_draws_a_lot_is_a_game_from_the_second_look() {
    let mut c = Clock::new();
    assert!(!c.plays_after(1, &in_front(GAME, true, 60.0, 0.0)), "one look can be a coincidence");
    assert!(c.plays_after(1, &in_front(GAME, true, 60.0, 0.0)));
    // A menu, and a film inside the game.
    assert!(c.plays_after(60, &in_front(GAME, true, 2.0, 5.0)));
}

#[test]
fn films_browsers_presentations_and_ordinary_windows_are_not_games() {
    let named = |name: &str, r: Reading| {
        let mut r = r;
        r.processes.as_mut().unwrap()[1].name = name.into();
        r
    };
    for (what, known, r) in [
        ("a film in an unknown player", false, in_front(GAME, true, 35.0, 12.0)),
        ("a full screen program that draws little", false, in_front(GAME, true, 6.0, 0.0)),
        ("a heavy program in a window", false, in_front(GAME, false, 90.0, 0.0)),
        ("a quiet window from Windows' list", true, in_front(GAME, false, 3.0, 0.0)),
        // Windows' own list of games really has browsers in it.
        ("a browser", true, named("Chrome", in_front(GAME, true, 90.0, 0.0))),
        ("a film player that owns the screen", true, Reading { owns_screen: true, gpu: None, ..named("vlc", in_front(GAME, true, 0.0, 0.0)) }),
        ("a presentation", true, Reading { presenting: true, ..in_front(GAME, true, 90.0, 0.0) }),
        ("Anton himself", true, in_front(ME, true, 90.0, 0.0)),
    ] {
        let mut c = Clock::new();
        if known { c.known = vec![ME, GAME]; }
        assert!(!c.plays_after(10, &r), "{what}");
    }
}

#[test]
fn windows_own_signs_find_light_games_and_games_in_a_window() {
    for r in [in_front(GAME, true, 4.0, 0.0), in_front(GAME, false, 45.0, 0.0), in_front(GAME, true, 30.0, 9.0)] {
        let mut c = Clock::new();
        c.known = vec![GAME];
        assert!(c.plays_after(2, &r));
    }
}

#[test]
fn missing_readings_never_start_a_game_and_do_not_end_one_at_once() {
    let playing = in_front(GAME, true, 60.0, 0.0);
    for r in [
        Reading::default(),
        Reading { gpu: None, ..playing.clone() },
        Reading { processes: None, ..playing.clone() },
        Reading { front: None, ..playing.clone() },
        // The window belongs to a program that is not in the list.
        Reading { front: Some((999, true)), ..playing.clone() },
    ] {
        assert!(!Clock::new().plays_after(10, &r), "{r:?}");
    }
    // Without the graphics card's numbers, Windows' own word is enough.
    assert!(Clock::new().plays_after(2, &Reading { gpu: None, owns_screen: true, ..playing.clone() }));

    let mut c = Clock::new();
    assert!(c.plays_after(2, &playing));
    assert!(c.plays_after(6, &Reading::default()), "a minute without readings ended the game");
    assert!(!c.plays_after(30, &Reading::default()), "a game nobody can see lasted for ever");
}

#[test]
fn a_closed_game_ends_at_the_next_look() {
    let mut c = Clock::new();
    assert!(c.plays_after(2, &in_front(GAME, true, 60.0, 0.0)));
    let mut closed = in_front(EDITOR, false, 1.0, 0.0);
    closed.processes.as_mut().unwrap().retain(|p| p.id.0 != GAME);
    assert!(!c.plays_after(1, &closed));
    // Another program that gets the same number is a stranger.
    let mut c = Clock::new();
    assert!(c.plays_after(2, &in_front(GAME, true, 60.0, 0.0)));
    let mut stranger = in_front(GAME, false, 1.0, 0.0);
    stranger.processes.as_mut().unwrap()[1].id.1 += 5;
    assert!(!c.plays_after(1, &stranger));
}

#[test]
fn switching_between_windows_does_not_turn_the_wait_on_and_off() {
    let (game, editor) = (in_front(GAME, true, 60.0, 0.0), in_front(EDITOR, false, 1.0, 0.0));
    let mut c = Clock::new();
    c.look(&game);
    c.look(&editor);
    assert!(c.plays_after(1, &game), "a short look at another window started the count again");
    for _ in 0..20 {
        assert!(c.plays_after(3, &editor));
        assert!(c.plays_after(1, &game));
    }
    // Five minutes in other windows is work, even with the game open behind them.
    assert!(c.plays_after(30, &editor));
    assert!(!c.plays_after(1, &editor));
    // Back in the game there is nothing to prove.
    assert!(c.plays_after(1, &in_front(GAME, true, 2.0, 0.0)));

    // Two visits far apart are not a game yet.
    let mut c = Clock::new();
    c.look(&game);
    assert!(!c.plays_after(7, &editor));
    assert!(!c.plays_after(1, &game));
}

fn crash(name: &str, at_ms: i64) -> Crash {
    Crash { name: name.into(), pid: 0, at_ms, development: false }
}

#[test]
fn a_crash_is_told_once_and_old_ones_never() {
    let with = |crashes: Vec<Crash>| Reading { crashes, ..desk() };
    let mut c = Clock::new();
    assert!(c.look(&with(vec![crash("Editor", T0 - 60_000), crash("Castle", T0 - 3 * HOUR_MS)])).is_empty(), "old crashes at the first start");
    let at = c.now + 4_000;
    // The same record twice in one look, then again, then a program that keeps crashing.
    assert_eq!(c.look(&with(vec![crash("Editor", at), crash("Editor", at)])), [Notice::Crashed { name: "Editor".into(), at_ms: at }]);
    assert!(c.look(&with(vec![crash("Editor", at)])).is_empty());
    for _ in 0..3 {
        c.now += HOUR_MS - 2 * TICK;
        let again = crash("EDITOR", c.now);
        assert!(c.look(&with(vec![again])).is_empty(), "a crash loop was told more than once");
    }
    // Another program is news of its own.
    let other = c.now;
    assert_eq!(c.look(&with(vec![crash("Castle", other)])).len(), 1);
    // The first record again, long after.
    c.now += 2 * HOUR_MS;
    assert!(c.look(&with(vec![crash("Editor", at)])).is_empty());
    // After a good hour a new crash is news again.
    let later = c.now;
    assert_eq!(c.look(&with(vec![crash("Editor", later)])).len(), 1);
}

#[test]
fn crashes_in_antons_own_work_and_in_fresh_builds_are_not_told() {
    let mut c = Clock::new();
    let mut r = desk();
    r.processes.as_mut().unwrap().push(Process { parent: ME, ..process(400, "agent") });
    c.look(&r);
    let at = c.now + 1_000;
    // The agent's program is gone from the list when the record arrives.
    let gone = Reading { crashes: vec![Crash { pid: 400, ..crash("agent", at) }, Crash { development: true, ..crash("fixture", at) }], ..desk() };
    assert!(c.look(&gone).is_empty());
}

#[test]
fn windows_error_record_gives_name_and_time_but_no_path() {
    let data = |app: &str, path: &str| [
        ("AppName", app), ("AppVersion", "1.0"), ("AppTimeStamp", "1"), ("ModuleName", "core.dll"), ("ModuleVersion", ""), ("ModuleTimeStamp", "1"),
        ("ExceptionCode", "c0000005"), ("FaultingOffset", "1"), ("ProcessId", "0x1a2c"), ("ProcessCreationTime", "0x1"), ("AppPath", path), ("ModulePath", "x"),
    ].map(|(name, value)| if value.is_empty() { format!("<Data Name='{name}'/>") } else { format!("<Data Name='{name}'>{value}</Data>") }).concat();
    let record = |app: &str, path: &str| format!(
        "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System><Provider Name='Application Error'/>\
         <EventID>1000</EventID><TimeCreated SystemTime='2026-09-21T14:13:20.5000000Z'/><EventRecordID>7</EventRecordID></System>\
         <EventData>{}</EventData></Event>", data(app, path));
    let c = crash_from(&record("Rock &amp; Roll.exe", r"D:\Private\Rock\Rock.exe")).unwrap();
    assert_eq!((c.name.as_str(), c.pid, c.at_ms, c.development), ("Rock & Roll", 0x1a2c, 1_790_000_000_500, false));
    assert!(!format!("{c:?}").contains("Private"));
    assert!(crash_from(&record("tool.exe", r"D:\work\target\debug\tool.exe")).unwrap().development);
    assert!(crash_from(&record("svchost.exe_Service", "")).is_none());
    assert!(crash_from("<Event/>").is_none() && crash_from("").is_none());
    assert_eq!(plain_name("Two\nLines.EXE"), "TwoLines");
    assert_eq!(plain_name(&"a".repeat(500)).len(), 60);
}

/// Each look adds `share` percent of the whole processor to one program.
fn burn(r: &mut Reading, pid: u32, share: f64) {
    let room = TICK as f64 * 10_000.0 * f64::from(r.cores);
    let p = r.processes.as_mut().unwrap().iter_mut().find(|p| p.id.0 == pid).unwrap();
    p.cpu_100ns += (room * share / 100.0) as u64;
}

#[test]
fn a_long_heavy_load_is_told_once_with_its_name() {
    let mut c = Clock::new();
    let mut r = desk();
    c.look(&r);
    let mut told = vec![];
    // Six hours, with a short dip every five minutes.
    for i in 0..6 * 360 {
        burn(&mut r, EDITOR, if i % 30 < 3 { 1.0 } else { 40.0 });
        told.extend(c.look(&r).into_iter().map(|n| (i, n)));
    }
    let [(at, Notice::Busy { name, gpu: false, minutes: 20 })] = told.as_slice() else { panic!("{told:?}") };
    assert_eq!(name, "Editor");
    assert!((118..=126).contains(at), "told after {at} looks");
}

#[test]
fn a_heavy_graphics_load_names_the_graphics_card() {
    let mut c = Clock::new();
    let r = Reading { front: None, ..in_front(EDITOR, false, 70.0, 0.0) };
    let told: Vec<_> = (0..400).flat_map(|_| c.look(&r)).collect();
    assert_eq!(told, [Notice::Busy { name: "Editor".into(), gpu: true, minutes: 20 }]);
}

#[test]
fn ordinary_and_short_loads_are_not_told() {
    // Below the limit, long breaks, missing readings in between, and a computer that slept.
    let steady = |share: f64| move |_: i64| Some(share);
    let runs: [(&str, Box<dyn Fn(i64) -> Option<f64>>); 4] = [
        ("moderate", Box::new(steady(20.0))),
        ("fifteen minutes at a time", Box::new(|i| Some(if i % 100 < 90 { 90.0 } else { 0.0 }))),
        ("only the first quarter", Box::new(|i| Some(if i < 90 { 100.0 } else { 0.0 }))),
        ("no readings every tenth minute", Box::new(|i| (i % 60 < 50).then_some(90.0))),
    ];
    for (what, share) in runs {
        let mut c = Clock::new();
        let mut r = desk();
        for i in 0..1_000 {
            match share(i) {
                Some(share) => {
                    burn(&mut r, EDITOR, share);
                    assert!(c.look(&r).is_empty(), "{what}");
                }
                None => assert!(c.look(&Reading::default()).is_empty(), "{what}"),
            }
        }
    }
    let mut c = Clock::new();
    let mut r = desk();
    for i in 0..300 {
        if i % 60 == 59 { c.now += 8 * HOUR_MS; }
        burn(&mut r, EDITOR, 90.0);
        assert!(c.look(&r).is_empty(), "sleep was counted as work");
    }
}

#[test]
fn own_work_games_services_and_the_program_in_front_are_never_unusual() {
    let quiet = |what: &str, known: &[u32], change: &dyn Fn(&mut Reading)| {
        let mut c = Clock::new();
        c.known = known.to_vec();
        let mut r = desk();
        change(&mut r);
        for _ in 0..200 {
            burn(&mut r, EDITOR, 60.0);
            r.gpu = Some(HashMap::from([(EDITOR, Gpu { most: 90.0, ..Default::default() })]));
            assert!(c.look(&r).is_empty(), "{what}");
        }
    };
    let edit = |r: &mut Reading, f: &dyn Fn(&mut Process)| f(&mut r.processes.as_mut().unwrap()[2]);
    quiet("started by Anton", &[], &|r| edit(r, &|p| p.parent = ME));
    quiet("in Anton's group after its starter is gone", &[], &|r| r.job = vec![EDITOR]);
    quiet("started by an agent", &[], &|r| {
        r.processes.as_mut().unwrap()[1].parent = ME;
        edit(r, &|p| p.parent = GAME);
    });
    quiet("a game behind other windows", &[EDITOR], &|_| {});
    quiet("a service", &[], &|r| edit(r, &|p| p.session = 0));
    quiet("in front", &[], &|r| r.front = Some((EDITOR, false)));
    quiet("another part of the program in front", &[], &|r| {
        r.processes.as_mut().unwrap()[1].name = "Editor".into();
        r.front = Some((GAME, false));
    });

    // A game that Windows does not know, left open in the background.
    let mut c = Clock::new();
    assert!(c.plays_after(2, &in_front(GAME, true, 60.0, 0.0)));
    let mut r = in_front(EDITOR, false, 1.0, 0.0);
    for _ in 0..400 {
        burn(&mut r, GAME, 60.0);
        assert!(c.look(&r).is_empty());
    }

    // A number that Windows has used again does not make a stranger one of Anton's.
    let mut c = Clock::new();
    let mut r = desk();
    edit(&mut r, &|p| { p.parent = ME; p.id.1 = 5; });
    let told: usize = (0..200).map(|_| { burn(&mut r, EDITOR, 60.0); c.look(&r).len() }).sum();
    assert_eq!(told, 1);
}

#[test]
fn the_owners_choice_decides_and_only_a_time_is_shared() {
    let s = Store::open_in_memory().unwrap();
    assert!(!game_in_use(&s, T0));
    assert!(!share_playing(&s, false, T0));
    assert!(share_playing(&s, true, T0));
    assert!(game_in_use(&s, T0 + 60_000));
    assert!(!game_in_use(&s, T0 + 91_000), "the wait outlived Anton");
    assert_eq!(s.get_meta(IN_USE).unwrap(), (T0 + IN_USE_MS).to_string());
    // Not written again at every look.
    assert!(share_playing(&s, true, T0 + 20_000));
    assert_eq!(s.get_meta(IN_USE).unwrap(), (T0 + IN_USE_MS).to_string());
    assert!(share_playing(&s, true, T0 + 60_000));
    assert!(game_in_use(&s, T0 + 100_000));
    assert!(!share_playing(&s, false, T0 + 70_000));
    assert!(!game_in_use(&s, T0 + 70_000));

    share_playing(&s, true, T0);
    let off = crate::prefs::Prefs { wait_while_playing: false, ..Default::default() };
    off.save(&s).unwrap();
    assert!(!share_playing(&s, true, T0 + 1_000), "the owner has turned it off");
    assert!(!game_in_use(&s, T0 + 1_000));
}

#[test]
fn a_waiting_command_starts_after_the_game_or_gives_up_in_time() {
    let now = std::cell::Cell::new(T0);
    let pause = || now.set(now.get() + 1_000);
    assert!(wait_for_game(900_000, || now.get(), |now| now < T0 + 300_000, pause));
    assert_eq!(now.get(), T0 + 300_000, "it did not go on as soon as the game was over");
    now.set(T0);
    assert!(!wait_for_game(900_000, || now.get(), |_| true, pause));
    assert_eq!(now.get(), T0 + 900_000);
    assert!(is_heavy_command("cargo test -p app") && is_heavy_command("cd x && npm run build"));
    assert!(!is_heavy_command("git status") && !is_heavy_command("curl example.com"));
}

#[test]
fn uncollected_news_runs_out() {
    // Far ahead, so that a real look in another test does not clear these away.
    const T0: i64 = super::tests::T0 + 100_000 * HOUR_MS;
    let notice = |name: &str| Notice::Crashed { name: name.into(), at_ms: T0 };
    post(T0, vec![notice("Old")]);
    post(T0 + 6 * 60_000, vec![notice("New")]);
    let mine = |all: Vec<Notice>| all.into_iter().filter(|n| *n == notice("Old") || *n == notice("New")).collect::<Vec<_>>();
    assert_eq!(mine(collect(T0 + 7 * 60_000)), [notice("New")]);
    assert!(mine(collect(T0 + 7 * 60_000)).is_empty(), "handed over twice");
}
