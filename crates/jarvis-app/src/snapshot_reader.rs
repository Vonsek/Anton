//! The desktop owns the visible snapshot. A single background reader observes
//! committed changes on its own connection, including writes made by the UI.
//! At most one poll is outstanding; mouse and keyboard events never wait for it.
use crate::state::{OlderPage, OlderRequest, Snapshot};
use jarvis_core::{quota, selfbuild, selfbuild::source::Source, store::Store, supervisor::Supervisor};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime},
};

pub(crate) struct View {
    pub snapshot: Snapshot,
    pub quotas: HashMap<String, quota::AccountQuota>,
    /// How long it took to read.
    pub took: Duration,
}

/// Agents write all the time. With many of them, a view that is slow to read may only take a
/// third of the reader's time. A computer that slept in the middle of a read counts that too.
fn rest(took: Duration) -> Duration {
    (took * 2).min(Duration::from_secs(5))
}

/// A fault that stops the read may be over at the next one, so that comes at once. If the fault
/// comes back soon, the reader waits before it tries again.
fn wait_after(now: Instant, last_crash: Option<Instant>) -> Option<Instant> {
    const PAUSE: Duration = Duration::from_secs(20);
    last_crash.is_some_and(|at| now.duration_since(at) < PAUSE).then(|| now + PAUSE)
}

pub(crate) struct Update {
    pub view: Option<View>,
    pub older: Option<OlderPage>,
    /// Only when it is new, because the window is drawn for it.
    pub release: Option<Release>,
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct Release {
    /// The verified update that waits for the owner.
    pub ready: bool,
    pub notes: Option<(Vec<String>, i64)>,
    /// Nothing until Git has answered.
    pub source: Option<Source>,
    pub changes: Vec<selfbuild::changes::Change>,
    pub accounts: Vec<selfbuild::changes::Account>,
    pub undoable: Option<i64>,
}

enum Command {
    Observe(Request),
    Retire(Box<Snapshot>),
}

struct Request {
    force: bool,
    check_update: bool,
    /// What the owner has read back to in a chat, or wants to.
    older: Option<OlderRequest>,
}

#[derive(PartialEq)]
struct Stamp {
    version: i64,
    launched: Vec<String>,
    quick: Vec<String>,
}

/// What Git said about the source folder. Asking takes four processes.
struct SourceRead {
    at: Instant,
    chosen: Option<String>,
    source: Source,
    dates: [Option<SystemTime>; 3],
}

impl SourceRead {
    /// The dates are read first, so a branch that changes during the question is asked about again.
    fn new(chosen: Option<String>, folder: Option<&Path>, ask: impl FnOnce() -> Source) -> Self {
        let dates = folder.map_or([None; 3], git_dates);
        Self { at: Instant::now(), chosen, source: ask(), dates }
    }

    /// A folder that works is asked about again when Git has written there. One that does not is
    /// asked about every minute, because somebody may be mending it.
    fn holds(&self, chosen: &Option<String>, age: Duration) -> bool {
        self.chosen == *chosen && (age < Duration::from_secs(60)
            || age < Duration::from_secs(600)
                && matches!(&self.source, Source::Ready(dir, _) if git_dates(dir) == self.dates))
    }
}

/// These change with the branch, the settings and the worktrees.
fn git_dates(dir: &Path) -> [Option<SystemTime>; 3] {
    ["HEAD", "config", "worktrees"].map(|name| dir.join(".git").join(name).metadata().and_then(|m| m.modified()).ok())
}

struct Observer {
    store: Store,
    previous: Option<Stamp>,
    last_view: Instant,
    last_update: Option<Instant>,
    /// What the window has been told.
    release: Option<Release>,
    source: Option<SourceRead>,
    /// Git is at work. That can take minutes, and nothing on the screen waits for it.
    asked: Option<Receiver<SourceRead>>,
    ask: fn(Option<PathBuf>) -> Source,
    /// Why there is no news about updates. Logged once.
    fault: String,
    cache: crate::state::ReadCache,
}

impl Observer {
    fn open(path: &std::path::Path) -> anyhow::Result<Self> {
        Ok(Self {
            store: Store::open_reader(path, Duration::from_millis(75))?,
            previous: None,
            last_view: Instant::now(),
            last_update: None,
            release: None,
            source: None,
            asked: None,
            ask: selfbuild::source::look,
            fault: String::new(),
            cache: Default::default(),
        })
    }

    fn observe(&mut self, sup: &Supervisor, request: Request) -> anyhow::Result<Update> {
        #[cfg(test)]
        assert!(request.older.as_ref().is_none_or(|older| older.chat != tests::CRASH), "a fault in the reader");
        // The first view is what the window waits for, and it confirms a new version.
        let first = self.previous.is_none();
        let version = self.store.data_version();
        anyhow::ensure!(version != 0, "Databasen är tillfälligt upptagen.");
        let mut stamp = Stamp {
            version,
            launched: sup.launched_teams(),
            quick: sup.quick_answering_teams(),
        };
        stamp.launched.sort_unstable();
        stamp.quick.sort_unstable();
        let view = if request.force
            || self.previous.as_ref() != Some(&stamp)
            || self.last_view.elapsed() >= Duration::from_secs(30)
        {
            let cache = &mut self.cache;
            let start = Instant::now();
            let view = self.store.read_snapshot(|s| {
                let snapshot = Snapshot::load_with(s, &stamp.launched, &stamp.quick, cache)?;
                let quotas = quota::load_all(s, &snapshot.accounts);
                Ok(View { snapshot, quotas, took: start.elapsed() })
            })?;
            self.previous = Some(stamp);
            self.last_view = Instant::now();
            Some(view)
        } else {
            None
        };
        // Damaged old messages must not stop the view.
        let older = request.older.map(|request| OlderPage { rows: request.read(&self.store), request });
        let release = if request.check_update && !first { self.new_release() } else { None };
        Ok(Update { view, older, release })
    }

    /// What has changed about updates. A fault there must not take the view with it.
    fn new_release(&mut self) -> Option<Release> {
        match self.asked.as_ref().map(|asked| asked.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => {}
            Some(Ok(read)) => (self.asked, self.source, self.last_update) = (None, Some(read), None),
            Some(Err(TryRecvError::Disconnected)) => self.asked = None,
        }
        if self.last_update.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
            return None;
        }
        self.last_update = Some(Instant::now());
        match self.read_release() {
            Ok(release) => {
                self.fault.clear();
                (self.release.as_ref() != Some(&release)).then(|| {
                    self.release = Some(release.clone());
                    release
                })
            }
            Err(error) => {
                let fault = format!("{error:#}");
                if self.fault != fault { eprintln!("Reading the updates: {fault}"); }
                self.fault = fault;
                None
            }
        }
    }

    fn read_release(&mut self) -> anyhow::Result<Release> {
        let chosen = self.store.get_meta("jarvis_source");
        if self.asked.is_none() && !self.source.as_ref().is_some_and(|read| read.holds(&chosen, read.at.elapsed())) {
            let (folder, ask) = (selfbuild::source::folder(&self.store), self.ask);
            self.asked = jarvis_core::background::result(move || SourceRead::new(chosen, folder.as_deref(), || ask(folder.clone()))).ok();
        }
        let waiting = selfbuild::release::waiting(&self.store)?.and_then(|c| c.release);
        let ready = waiting.zip(std::env::current_exe().ok())
            .is_some_and(|(release, exe)| selfbuild::update_ready(&exe, &release.folder));
        let notes = selfbuild::find_source(&self.store).and_then(|path| selfbuild::patch_notes(&path));
        Ok(Release {
            ready, notes,
            source: self.source.as_ref().map(|read| read.source.clone()),
            changes: selfbuild::changes::all(&self.store)?,
            accounts: selfbuild::changes::accounts(&self.store)?,
            undoable: crate::app::install_dir().map(|dir| selfbuild::release::undoable(&self.store, &dir)).transpose()?.flatten().map(|c| c.id),
        })
    }
}

/// How long closing waits for the last read.
const CLOSING_WAIT: Duration = Duration::from_secs(3);
const STOPPED: &str = "Bakgrundsläsningen har avslutats.";
/// The reader had a fault and goes on by itself.
const FAULT: &str = "Datorn är upptagen. Anton försöker igen snart.";

pub(crate) struct SnapshotReader {
    request: Option<SyncSender<Command>>,
    response: Receiver<anyhow::Result<Update>>,
    thread: Option<JoinHandle<()>>,
    busy: bool,
    resting: Option<Instant>,
    failed_since: Option<Instant>,
    reported: bool,
}

impl SnapshotReader {
    pub fn spawn(path: PathBuf, sup: Supervisor, ctx: egui::Context) -> anyhow::Result<Self> {
        // Each response can enqueue one old snapshot and then one new poll.
        // FIFO order and the busy flag bound the backlog even under rapid edits.
        let (send, requests) = mpsc::sync_channel::<Command>(2);
        let (results, receive) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("anton-snapshot".into())
            .spawn(move || {
                let mut observer = None;
                let (mut last_crash, mut wait) = (None::<Instant>, None::<Instant>);
                while let Ok(command) = requests.recv() {
                    let request = match command {
                        Command::Observe(request) => request,
                        Command::Retire(previous) => {
                            drop(previous);
                            continue;
                        }
                    };
                    // Without this, a fault here left the window with an old view until a restart.
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        anyhow::ensure!(wait.is_none_or(|until| Instant::now() >= until), FAULT);
                        if observer.is_none() {
                            observer = Some(Observer::open(&path)?);
                        }
                        observer
                            .as_mut()
                            .expect("opened observer")
                            .observe(&sup, request)
                    })).unwrap_or_else(|_| {
                        eprintln!("Reading the view stopped unexpectedly. It starts again.");
                        let now = Instant::now();
                        wait = wait_after(now, last_crash);
                        last_crash = Some(now);
                        Err(anyhow::anyhow!(FAULT))
                    });
                    let changed = match &result {
                        // Older messages that cannot be read are tried again all the time. The
                        // window does not have to be drawn for that.
                        Ok(update) => update.release.is_some() || update.view.is_some()
                            || update.older.as_ref().is_some_and(|older| older.request.asked || older.rows.is_ok()),
                        Err(_) => {
                            // A replaced profile or busy connection must not poison future polls.
                            observer = None;
                            true
                        }
                    };
                    if results.send(result).is_err() {
                        break;
                    }
                    if changed {
                        ctx.request_repaint();
                    }
                }
            })?;
        Ok(Self {
            request: Some(send),
            response: receive,
            thread: Some(thread),
            busy: false,
            resting: None,
            failed_since: None,
            reported: false,
        })
    }

    pub fn retire(&self, snapshot: Snapshot) {
        if let Some(sender) = &self.request {
            // If the reader exited, release locally. Never block the event loop.
            if let Err(unsent) = sender.try_send(Command::Retire(Box::new(snapshot))) {
                debug_assert!(matches!(unsent, mpsc::TrySendError::Disconnected(_)));
                drop(unsent);
            }
        }
    }

    /// `force` is for what the owner just did. Neither that nor older messages he asked for wait
    /// for the rest after a slow read.
    pub fn schedule(&mut self, force: bool, check_update: bool, older: Option<OlderRequest>) -> bool {
        if self.busy || (!force && !older.as_ref().is_some_and(|older| older.asked) && self.resting.is_some_and(|until| Instant::now() < until)) {
            return false;
        }
        let Some(sender) = self.request.as_ref() else {
            return false;
        };
        match sender.try_send(Command::Observe(Request {
            force,
            check_update,
            older,
        })) {
            Ok(()) => {
                self.busy = true;
                true
            }
            Err(mpsc::TrySendError::Full(_)) => false,
            Err(mpsc::TrySendError::Disconnected(_)) => {
                self.request = None;
                false
            }
        }
    }

    pub fn receive(&mut self) -> Option<anyhow::Result<Update>> {
        let result = match self.response.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) if self.reported => return None,
            Err(TryRecvError::Disconnected) => {
                self.reported = true;
                return Some(Err(anyhow::anyhow!(STOPPED)));
            }
        };
        self.busy = false;
        match &result {
            Ok(update) => {
                if let Some(view) = &update.view {
                    self.resting = Some(Instant::now() + rest(view.took));
                }
                self.failed_since = None;
                self.reported = false;
            }
            Err(error) => {
                let since = self.failed_since.get_or_insert_with(Instant::now);
                // After a fault it takes a while before the reader has tried more than twice.
                let patience = Duration::from_secs(if error.to_string() == FAULT { 60 } else { 2 });
                if self.reported || since.elapsed() < patience {
                    return None;
                }
                self.reported = true;
            }
        }
        Some(result)
    }
}

#[cfg(test)]
impl SnapshotReader {
    /// Does `work` when the window begins to wait for the reader.
    pub fn at_close(work: impl FnOnce() + Send + 'static) -> Self {
        let (send, requests) = mpsc::sync_channel::<Command>(2);
        let thread = std::thread::spawn(move || {
            while requests.recv().is_ok() {}
            work();
        });
        let mut reader = Self::busy_with(thread);
        reader.request = Some(send);
        reader
    }

    /// A reader that is busy with something else.
    pub fn busy_with(thread: JoinHandle<()>) -> Self {
        Self { request: None, response: mpsc::channel().1, thread: Some(thread), busy: true, resting: None, failed_since: None, reported: false }
    }
}

impl Drop for SnapshotReader {
    fn drop(&mut self) {
        self.request.take();
        let Some(thread) = self.thread.take() else { return };
        let start = Instant::now();
        while !thread.is_finished() {
            // It can wait for a disk or a program that never answers. It ends with Anton.
            if start.elapsed() >= CLOSING_WAIT {
                eprintln!("Snapshot reader did not end in time.");
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if thread.join().is_err() {
            eprintln!("Snapshot reader stopped unexpectedly.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarvis_core::model::{new_id, Member, PermissionMode, Team, USER};
    use jarvis_core::providers::CliCommand;
    use jarvis_core::supervisor::LaunchOptions;
    use std::sync::Arc;

    /// Asking for the older messages of this chat makes the reader panic.
    pub const CRASH: &str = "crash";

    fn poll(reader: &mut SnapshotReader) -> Option<Snapshot> {
        let until = Instant::now() + Duration::from_secs(20);
        while !reader.schedule(false, false, None) {
            assert!(Instant::now() < until, "the reader never got to rest enough");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            !reader.schedule(true, false, None),
            "only one request can be pending"
        );
        loop {
            if let Some(result) = reader.receive() {
                return result.unwrap().view.map(|v| v.snapshot);
            }
            assert!(Instant::now() < until, "snapshot timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_source_folder_that_works_is_asked_about_when_git_has_written_there() {
        let tmp = tempfile::tempdir().unwrap();
        let head = tmp.path().join(".git").join("HEAD");
        std::fs::create_dir(tmp.path().join(".git")).unwrap();
        std::fs::write(&head, "ref: refs/heads/main").unwrap();
        let chosen = Some("chosen".to_owned());
        let minutes = |n: u64| Duration::from_secs(n * 60);
        let ready = || Source::Ready(tmp.path().into(), "main".into());
        let read = SourceRead::new(chosen.clone(), Some(tmp.path()), ready);
        assert!(read.holds(&chosen, minutes(5)));
        assert!(!read.holds(&chosen, minutes(10)));
        assert!(!read.holds(&None, Duration::ZERO), "another folder was chosen");
        let broken = SourceRead::new(chosen.clone(), Some(tmp.path()), || Source::Unusable(tmp.path().into(), "no_branch"));
        assert!(!broken.holds(&chosen, minutes(1)));
        // Another branch.
        let file = std::fs::File::options().write(true).open(&head).unwrap();
        file.set_modified(SystemTime::now() - minutes(1)).unwrap();
        assert!(!read.holds(&chosen, minutes(5)));
        let during = SourceRead::new(chosen.clone(), Some(tmp.path()), || {
            file.set_modified(SystemTime::now() - minutes(2)).unwrap();
            ready()
        });
        assert!(!during.holds(&chosen, minutes(5)), "the old answer was kept with the new dates");
    }

    #[test]
    fn a_reader_that_never_ends_does_not_hold_the_window() {
        let (release, held) = mpsc::channel::<()>();
        let (closed, done) = mpsc::channel();
        let reader = SnapshotReader::busy_with(std::thread::spawn(move || { let _ = held.recv(); }));
        std::thread::spawn(move || {
            drop(reader);
            closed.send(()).unwrap();
        });
        let result = done.recv_timeout(Duration::from_secs(30));
        drop(release);
        assert!(result.is_ok(), "closing waited for a reader that never ends");
    }

    #[test]
    fn background_view_skips_idle_reads_and_tracks_new_messages_and_launches() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let mut writer = Store::open(&db).unwrap();
        let team = Team {
            id: new_id(),
            name: "Test".into(),
            description: String::new(),
            project_path: tmp.path().to_string_lossy().to_string(),
            permission_mode: PermissionMode::Ask,
            isolate_plugins: true,
            created_at: 1,
        };
        let mut lead = Member::new(&team.id, "lead", true);
        lead.model = "fixture".into();
        writer.create_team(&team, &[lead]).unwrap();
        let sup = Supervisor::new(
            db.clone(),
            tmp.path().into(),
            "fixture".into(),
            Arc::new(|_| Some(CliCommand::plain("fake-cli"))),
        );
        let mut reader =
            SnapshotReader::spawn(db.clone(), sup.clone(), egui::Context::default()).unwrap();
        assert!(!poll(&mut reader).unwrap().team(&team.id).unwrap().launched);
        assert!(poll(&mut reader).is_none());
        writer
            .post_display_message(&team.id, "lead", USER, "first")
            .unwrap();
        let second_writer = Store::open(&db).unwrap();
        second_writer
            .post_display_message(&team.id, "lead", USER, "second")
            .unwrap();
        let view = poll(&mut reader).unwrap();
        let rows = &view.team(&team.id).unwrap().messages;
        assert_eq!(
            rows.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            ["first", "second"]
        );
        assert!(poll(&mut reader).is_none());
        sup.launch(&team.id, LaunchOptions::default()).unwrap();
        assert!(poll(&mut reader).unwrap().team(&team.id).unwrap().launched);
        sup.stop_all();
        assert!(!poll(&mut reader).unwrap().team(&team.id).unwrap().launched);
        assert!(poll(&mut reader).is_none());
    }

    /// An observer that has given its first view, which is all that the first one holds.
    fn observing(tmp: &Path, ask: fn(Option<PathBuf>) -> Source) -> (Observer, Supervisor) {
        let db = tmp.join("jarvis.db");
        drop(Store::open(&db).unwrap());
        let sup = Supervisor::new(db.clone(), tmp.into(), "fixture".into(), Arc::new(|_| None));
        let mut observer = Observer::open(&db).unwrap();
        observer.ask = ask;
        let first = observer.observe(&sup, Request { force: false, check_update: true, older: None }).unwrap();
        assert!(first.view.is_some() && first.release.is_none(), "the first view waited");
        (observer, sup)
    }

    fn news(observer: &mut Observer, sup: &Supervisor) -> Option<Release> {
        observer.observe(sup, Request { force: true, check_update: true, older: None }).unwrap().release
    }

    /// Waits until the source folder has been looked at.
    fn looked(observer: &mut Observer, sup: &Supervisor) -> Release {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(release) = news(observer, sup).filter(|release| release.source.is_some()) { return release; }
            assert!(Instant::now() < until, "Git's answer was never shown");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_view_never_waits_for_git_and_the_answer_is_shown_when_it_comes() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static ANSWERS: AtomicBool = AtomicBool::new(false);
        fn git(_: Option<PathBuf>) -> Source {
            let until = Instant::now() + Duration::from_secs(60);
            while !ANSWERS.load(Ordering::Acquire) && Instant::now() < until { std::thread::sleep(Duration::from_millis(5)); }
            Source::Missing("asked".into())
        }
        let tmp = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let (mut observer, sup) = observing(tmp.path(), git);
        assert!(news(&mut observer, &sup).is_some_and(|release| release.source.is_none()));
        let next = observer.observe(&sup, Request { force: true, check_update: true, older: None }).unwrap();
        assert!(next.view.is_some() && start.elapsed() < Duration::from_secs(30), "the news waited for Git");
        ANSWERS.store(true, Ordering::Release);
        assert_eq!(looked(&mut observer, &sup).source, Some(Source::Missing("asked".into())));
    }

    #[test]
    fn a_damaged_change_does_not_take_the_view_with_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut observer, sup) = observing(tmp.path(), |_| Source::Unset);
        rusqlite::Connection::open(tmp.path().join("jarvis.db")).unwrap()
            .execute("INSERT INTO self_changes(key,state,data) VALUES('one','proposed','{')", []).unwrap();
        let update = observer.observe(&sup, Request { force: false, check_update: true, older: None }).unwrap();
        assert!(update.view.is_some() && update.release.is_none());
        assert!(!observer.fault.is_empty());
    }

    #[test]
    fn an_update_that_has_not_changed_is_told_once() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut observer, sup) = observing(tmp.path(), |_| Source::Missing("one".into()));
        looked(&mut observer, &sup);
        observer.last_update = None;
        assert!(news(&mut observer, &sup).is_none(), "the window is drawn again although nothing is new");
        observer.ask = |_| Source::Missing("two".into());
        observer.source = None;
        observer.last_update = None;
        let until = Instant::now() + Duration::from_secs(20);
        while news(&mut observer, &sup).is_none_or(|release| release.source != Some(Source::Missing("two".into()))) {
            assert!(Instant::now() < until, "a new source folder is not shown");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_slow_read_is_followed_by_a_rest_that_a_click_does_not_wait_for() {
        assert_eq!(rest(Duration::from_millis(120)), Duration::from_millis(240));
        assert!(rest(Duration::from_secs(9_000)) <= Duration::from_secs(5));
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        drop(Store::open(&db).unwrap());
        let sup = Supervisor::new(db.clone(), tmp.path().into(), "fixture".into(), Arc::new(|_| None));
        let mut reader = SnapshotReader::spawn(db, sup, egui::Context::default()).unwrap();
        poll(&mut reader).unwrap();
        assert!(reader.resting.is_some(), "the time of the read was not used");
        reader.resting = Some(Instant::now() + Duration::from_secs(3600));
        assert!(!reader.schedule(false, false, None));
        assert!(reader.schedule(true, false, None), "a click waited");
    }

    #[test]
    fn a_panic_in_the_reader_does_not_leave_an_old_view() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let mut store = Store::open(&db).unwrap();
        let chat = jarvis_core::threads::create(&mut store, tmp.path(), "Test", None).unwrap().id;
        let sup = Supervisor::new(db.clone(), tmp.path().into(), "fixture".into(), Arc::new(|_| None));
        let mut reader = SnapshotReader::spawn(db, sup, egui::Context::default()).unwrap();
        poll(&mut reader).unwrap();
        assert!(reader.schedule(true, false, Some(OlderRequest { chat: CRASH.into(), ..Default::default() })));
        let until = Instant::now() + Duration::from_secs(20);
        while reader.busy {
            assert!(Instant::now() < until, "the reader never answered");
            assert!(reader.receive().is_none(), "a fault that passes was shown to the owner");
            std::thread::sleep(Duration::from_millis(5));
        }
        store.post_display_message(&chat, "Anton", USER, "after").unwrap();
        let view = poll(&mut reader).expect("the view stayed old");
        assert_eq!(view.team(&chat).unwrap().messages.last().unwrap().text, "after");
        // What the owner is told by one more fault, when it has failed for this many seconds.
        let crash = |reader: &mut SnapshotReader, failed: u64| {
            reader.failed_since = Instant::now().checked_sub(Duration::from_secs(failed));
            assert!(reader.schedule(true, false, Some(OlderRequest { chat: CRASH.into(), ..Default::default() })));
            let until = Instant::now() + Duration::from_secs(20);
            while reader.busy {
                assert!(Instant::now() < until, "the reader never answered");
                if let Some(result) = reader.receive() { return result.err().map(|error| error.to_string()); }
                std::thread::sleep(Duration::from_millis(5));
            }
            None
        };
        assert_eq!(crash(&mut reader, 30), None, "the owner was told while the reader tries again");
        assert_eq!(crash(&mut reader, 90).as_deref(), Some(FAULT), "the owner was never told");
        assert_eq!(crash(&mut reader, 90), None, "the owner was told twice");
    }

    #[test]
    fn a_reader_that_goes_on_failing_only_tries_a_few_times_a_minute() {
        let start = Instant::now();
        let (mut now, mut last, mut tries) = (start, None, 0);
        while now < start + Duration::from_secs(60) {
            tries += 1;
            let wait = wait_after(now, last);
            last = Some(now);
            now = wait.unwrap_or(now + Duration::from_millis(100));
        }
        assert!((2..=8).contains(&tries), "{tries} tries in a minute");
    }
}
