//! Each agent has a folder of its own for temporary files, inside Anton's data. What it leaves
//! there goes when its work is over. A test that starts a browser hundreds of times leaves a profile
//! each time, and in the shared folder nobody could tell whose they were or that they could go.
//!
//! A folder goes only as a whole, and only when nothing that the agent started still runs. When that
//! is not certain the files stay, and the owner hears about it when they are many.
//!
//! Anton cannot see that an agent started a program through WMI, Task Scheduler, a service, WSL or
//! Docker. Windows still refuses to move a folder that such a program has something open in.
use super::*;
use std::collections::BTreeSet;
use std::time::SystemTime;

const GB: u64 = 1 << 30;
const EVERY_MS: i64 = 60_000;
/// How long little is left alone, so the next turn or a colleague can go on with a file.
const KEEP: Duration = Duration::from_secs(24 * 60 * 60);
/// What is on its way out has this name, so the next look can go on after a crash.
const OLD: &str = "old-";

pub(super) struct Limits {
    /// More than this goes as soon as the work is over.
    bytes: u64,
    files: u64,
    /// More than this is told to the owner while the agent still works.
    tell: u64,
    /// With less than this left on the disk, the agent with most files is stopped.
    free: u64,
    /// How long the owner has to save his work, when that agent has a program with a window.
    notice: Duration,
    /// How long that notice counts. The files can go below the limit and come back, but what he saved
    /// long ago is old.
    counts: Duration,
    /// The programs that the owner can see and work in. None when Windows could not say.
    seen: fn() -> Option<HashSet<u32>>,
}

/// `SAVE` says how long the notice is.
const LIMITS: Limits = Limits { bytes: GB / 5, files: 20_000, tell: 5 * GB, free: 10 * GB, notice: Duration::from_secs(3 * 60), counts: Duration::from_secs(10 * 60), seen: with_window };

pub(super) const STOPPED: &str = "Agentens tillfälliga filer höll på att fylla disken. Anton stoppade agenten och tar bort filerna.";

/// For an agent that goes on without the files it had.
pub(super) const LOST: &str = "[Temporary files]\nAnton has emptied your folder for temporary files (TEMP) since your previous turn. \
    Make again what you still need there, and keep it small.";

/// What the owner hears afterwards.
const CLEARED: &str = "Disken höll på att ta slut, så Anton tog bort de tillfälliga filerna för ett arbete som ska fortsätta: {name}. Agenten får veta det när arbetet fortsätter.";
const CLOSED: &str = "Disken höll på att ta slut, så Anton stängde det som fortfarande kördes efter ett arbete av {name}: {programs}.";
const OPEN: &str = "Disken håller på att ta slut. Anton kan inte ta bort de tillfälliga filerna från ett arbete av {name} förrän du har stängt {programs}. Spara först det du vill ha kvar.";

/// And before a program that he can be working in closes together with an agent's turn.
const SAVE: &str = "Disken håller på att ta slut. Spara det du vill ha kvar i {programs}. Om det fortfarande är för lite plats om tre minuter stoppar Anton arbetet av {name}, och då stängs {programs}.";

/// What the note about the agents' programs says from a proper close with none of them left until the
/// next turn. Otherwise it is the time since when Anton knows them all, as Windows counts time.
const NONE: &str = "none";

/// The owner has heard about files that cannot go yet.
const HELD_TOLD: &str = "temp_held_told";

fn lost_key(member: &str) -> String {
    format!("temp_lost:{member}")
}

/// Whether the agent still has to hear that its files are gone.
pub(super) fn lost(s: &Store, member: &str) -> Result<bool> {
    Ok(s.read_meta(&lost_key(member))?.is_some())
}

/// The agent has done something in a turn that said so.
pub(super) fn heard(s: &Store, member: &str) -> Result<()> {
    s.conn().execute("DELETE FROM meta WHERE key=?1", [lost_key(member)])?;
    Ok(())
}

fn folder(data: &Path) -> PathBuf {
    data.join("runtime").join("temp")
}

/// Without this note, any program that has lost its parent since a folder was made can be an agent's,
/// and there nearly always is one. It is not in the database, because an older copy of that can be
/// put back after a crash.
fn note(data: &Path) -> PathBuf {
    data.join("runtime").join("temp-known")
}

/// The name of the folder for quick answers, which can run beside the lead's own turn.
pub(super) fn quick(team: &str) -> String {
    format!("quick-{team}")
}

/// `owner` is a member's id or `quick`, and `ours` is when this run of Anton began. The agent keeps the
/// ordinary folder when its own could become the owner's too.
pub(super) fn give(cmd: &mut std::process::Command, data: &Path, ours: u64, owner: &str) -> Result<()> {
    // Only Windows can tell which programs are left after a turn.
    if !cfg!(windows) || !data.is_absolute() {
        return Ok(());
    }
    // First of all, because any agent can leave a program when Anton crashes.
    know_from_now(data, ours, || std::thread::sleep(Duration::from_millis(50))).context("Kunde inte anteckna att en agent startar program")?;
    let all = folder(data);
    match bash_tmp::is_in(&all) {
        Ok(false) => {}
        Ok(true) => return Ok(()),
        Err(e) => {
            eprintln!("Could not ask Git Bash for its temporary folder: {e:#}");
            return Ok(());
        }
    }
    let own = all.join(owner);
    std::fs::create_dir_all(&own).with_context(|| format!("Kunde inte skapa mappen {}", own.display()))?;
    for name in ["TEMP", "TMP", "TMPDIR"] {
        cmd.env(name, &own);
    }
    Ok(())
}

/// Bytes, files and the latest change, counted only until one of the first two is more than allowed.
/// Links are not followed. A listing can hold an old size for a file that is being written, and
/// `exact` asks each file instead.
fn measure(dir: &Path, bytes: u64, files: u64, exact: bool) -> (u64, u64, SystemTime) {
    let touched = |meta: &std::fs::Metadata| {
        // An unpacked file keeps its old change time, so the time it was made counts too.
        let of = |time: std::io::Result<SystemTime>| time.unwrap_or(SystemTime::UNIX_EPOCH);
        of(meta.modified()).max(of(meta.created()))
    };
    let (mut size, mut count, mut left) = (0, 0, vec![dir.to_path_buf()]);
    let mut latest = dir.symlink_metadata().map_or_else(|_| SystemTime::now(), |meta| touched(&meta));
    while let Some(dir) = left.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(meta) = (if exact { entry.path().symlink_metadata() } else { entry.metadata() }) else { continue };
            latest = latest.max(touched(&meta));
            if meta.is_dir() {
                left.push(entry.path());
            } else {
                size += meta.len();
                count += 1;
            }
            if size > bytes || count > files {
                return (size, count, latest);
            }
        }
    }
    (size, count, latest)
}

/// Every place of Anton's own on the way to the folder is a real folder, and stays that while the
/// returned file is open: Windows neither moves nor replaces a folder with an open one in it.
#[cfg(windows)]
fn hold(all: &Path, data: &Path) -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_LIST_DIRECTORY, FILE_SHARE_READ, FILE_SHARE_WRITE};
    let held = std::fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(all).ok()?;
    let real = held.metadata().ok()?.is_dir() && all.canonicalize().ok()? == folder(&data.canonicalize().ok()?);
    real.then_some(held)
}

#[cfg(not(windows))]
fn hold(_all: &Path, _data: &Path) -> Option<std::fs::File> {
    None
}

/// Removes what has already been moved out of the agent's sight. Of a link only the link itself.
fn discard(old: &Path) {
    let gone = if old.is_symlink() {
        // Windows has links that are folders and links that are files.
        std::fs::remove_dir(old).or_else(|_| std::fs::remove_file(old))
    } else {
        std::fs::remove_dir_all(old)
    };
    if let Err(e) = gone {
        eprintln!("Could not remove {}: {e}", old.display());
    }
}

/// Whether a program from the time between `since` and `until` has lost the one that started it.
/// A program that is left after an agent looks like that, and others can too. `list` holds each
/// program's number, its parent's number and when it started, if Windows tells.
fn left_alone(list: &[(u32, u32, Option<u64>)], since: u64, until: u64) -> bool {
    let known: HashMap<u32, (u32, Option<u64>)> = list.iter().map(|&(pid, parent, born)| (pid, (parent, born))).collect();
    list.iter().any(|&(_, mut parent, born)| {
        let Some(mut born) = born.filter(|born| (since..until).contains(born)) else { return false };
        loop {
            match known.get(&parent) {
                // The number can belong to a newer program now.
                Some(&(next, Some(older))) if older < born => (parent, born) = (next, older),
                // One of Windows' own, which no agent has started.
                Some((_, None)) => return false,
                _ => return born >= since,
            }
        }
    })
}

/// Now, as Windows counts the time when a program or a folder was made. Taken when Anton has his lock,
/// because until then an earlier Anton can still start agents.
#[cfg(windows)]
pub(super) fn clock() -> u64 {
    let mut now = windows_sys::Win32::Foundation::FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    // SAFETY: Windows only writes the time there.
    unsafe { windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime(&mut now) };
    u64::from(now.dwHighDateTime) << 32 | u64::from(now.dwLowDateTime)
}

#[cfg(not(windows))]
pub(super) fn clock() -> u64 {
    0
}

/// The turns of this run begin after `ours`, so what is known from then on is known at `ours` too.
fn known_from(data: &Path, ours: u64) -> u64 {
    match std::fs::read_to_string(note(data)).as_deref() {
        Ok(NONE) => ours,
        // One after `ours` is from before the clock was set back.
        Ok(at) => at.parse().ok().filter(|at| *at <= ours).unwrap_or(0),
        Err(_) => 0,
    }
}

/// Before a turn starts. A virus scanner can hold the note for a moment, and that is no reason not to.
fn know_from_now(data: &Path, ours: u64, mut pause: impl FnMut()) -> std::io::Result<()> {
    for _ in 0..4 {
        if note_that_they_start(data, ours).is_ok() {
            return Ok(());
        }
        pause();
    }
    note_that_they_start(data, ours)
}

/// Without any folder yet, no agent has had one.
fn note_that_they_start(data: &Path, ours: u64) -> std::io::Result<()> {
    let note = note(data);
    let nothing_left = match std::fs::read(&note) {
        Ok(known) => known == NONE.as_bytes(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => !folder(data).try_exists()?,
        Err(e) => return Err(e),
    };
    if nothing_left {
        std::fs::create_dir_all(data.join("runtime"))?;
        let mut file = std::fs::File::create(&note)?;
        // It is empty now, and that says that nothing is known. So a full disk does no harm.
        if let Err(e) = file.write_all(ours.to_string().as_bytes()) {
            eprintln!("Could not note since when the agents' programs are known: {e}");
        }
    }
    Ok(())
}

/// Whether a program from an earlier run of Anton can still use a folder that was made at `made`.
#[cfg(windows)]
fn may_run_from_before(data: &Path, made: u64, ours: u64) -> bool {
    // Signing out ends every program, also those that nobody follows.
    if made >= ours || winproc::signed_in().is_some_and(|at| made < at) {
        return false;
    }
    let since = made.max(known_from(data, ours));
    if since >= ours {
        return false;
    }
    let list: Vec<_> = winproc::parents().into_iter().map(|(pid, parent)| (pid, parent, process_identity(pid).map(|(_, born)| born))).collect();
    list.is_empty() || left_alone(&list, since, ours)
}

#[cfg(windows)]
fn made(own: &Path) -> std::io::Result<u64> {
    own.symlink_metadata().map(|meta| std::os::windows::fs::MetadataExt::creation_time(&meta))
}

#[cfg(not(windows))]
fn may_run_from_before(_data: &Path, _made: u64, _ours: u64) -> bool {
    true
}

#[cfg(not(windows))]
fn made(_own: &Path) -> std::io::Result<u64> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Every program with a window on the owner's screen, also a minimized one.
#[cfg(windows)]
pub(super) fn with_window() -> Option<HashSet<u32>> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible};
    unsafe extern "system" fn add(window: windows_sys::Win32::Foundation::HWND, found: isize) -> i32 {
        let mut pid = 0;
        if IsWindowVisible(window) != 0 && GetWindowThreadProcessId(window, &mut pid) != 0 {
            (*(found as *mut HashSet<u32>)).insert(pid);
        }
        1
    }
    let mut found = HashSet::new();
    // SAFETY: Windows calls `add` only before EnumWindows returns, and `found` lives longer.
    (unsafe { EnumWindows(Some(add), &mut found as *mut HashSet<u32> as isize) } != 0).then_some(found)
}

#[cfg(not(windows))]
pub(super) fn with_window() -> Option<HashSet<u32>> {
    None
}

/// What a stop of a turn would end.
#[cfg(windows)]
fn ends_with(pid: u32) -> Vec<u32> {
    process_identity(pid).map_or_else(Vec::new, |(_, born)| whole_tree(pid, born).into_iter().map(|(pid, _)| pid).collect())
}

#[cfg(not(windows))]
fn ends_with(pid: u32) -> Vec<u32> {
    vec![pid]
}

/// What the owner knows them as, without the part of Windows that every text window has.
fn names(pids: &[u32]) -> BTreeSet<String> {
    pids.iter().filter_map(|pid| Some(process_identity(*pid)?.0)).filter(|name| name != "conhost").collect()
}

pub(super) fn listed(names: &BTreeSet<String>) -> String {
    Vec::from_iter(names.iter().map(String::as_str)).join(", ")
}

/// The owner has been asked to save, because a turn may have to stop.
pub(super) struct Notice {
    turn: u64,
    programs: BTreeSet<String>,
    at: Instant,
}

#[derive(PartialEq)]
enum Use {
    /// A turn goes on, or a program that it started.
    Works,
    /// Windows could not say which programs the turn started.
    Unknown,
    Over,
}

/// What a look at the folder of an agent that does nothing now came to.
#[derive(PartialEq)]
enum Look {
    /// It is gone, or it is so little that it can stay.
    Done,
    /// The agent's work goes on later, with these files.
    Waits,
    /// Something can still use it.
    Held,
}

impl Inner {
    /// The turn that goes on, and its program when that has started.
    fn temp_turn(&self, owner: &str) -> Option<(u64, Option<u32>)> {
        self.running.get(owner).map(|run| (run.token, run.pid))
            .or_else(|| self.quick_running.get(owner.strip_prefix("quick-")?).map(|run| (run.token, run.pid)))
    }

    fn temp_use(&self, owner: &str) -> Use {
        if self.temp_turn(owner).is_some() {
            return Use::Works;
        }
        let Some(job) = self.leftovers_from.get(owner) else { return Use::Over };
        match job.as_ref().and_then(|job| job.accounting()) {
            Some(now) if now.active_processes == 0 => Use::Over,
            Some(_) => Use::Works,
            None => Use::Unknown,
        }
    }
}

/// The conversation where the owner hears about an agent's work, and what the agent is called there.
pub(super) fn about(s: &Store, owner: &str) -> Result<(String, String)> {
    let member = s.member(owner).ok();
    let team = member.as_ref().map(|m| m.team_id.as_str()).or_else(|| owner.strip_prefix("quick-")).and_then(|id| s.team(id).ok());
    // The agent or its team can have been removed since then.
    let Some(team) = team else { return Ok((crate::assistant::ID.into(), "agent".into())) };
    let name = if crate::assistant::is_direct(&team.id) { crate::assistant::NAME.into() } else {
        format!("{} ({})", member.map_or_else(|| "lead".into(), |m| m.name), team.name)
    };
    Ok((recover::owner_chat(s, &team)?, name))
}

pub(super) fn tell(s: &Store, chat: &str, text: &str, parts: &[(&str, &str)]) -> Result<()> {
    s.post_display_message(chat, crate::assistant::NAME, USER, &recover::in_owners_language(s, text, parts))?;
    Ok(())
}

impl Supervisor {
    /// Remembers a turn's program and everything that it starts from now on.
    #[cfg(windows)]
    pub(super) fn follow_programs(&self, pid: u32, owner: &str) {
        let job = self.inner.lock().unwrap().leftovers_from.entry(owner.into())
            .or_insert_with(|| crate::resources::ProcessJob::without_limits().ok().map(Arc::new)).clone();
        let followed = job.is_some_and(|job| {
            let Some((_, born)) = process_identity(pid) else {
                // Already over. What it left behind still names it as its parent.
                return !winproc::parents().iter().any(|(_, parent)| *parent == pid);
            };
            let mut found = vec![(pid, born)];
            let mut all = job.assign_pid(pid).is_ok() || !process_alive(pid);
            // It can have started another before it was in the job. What that one starts then comes along.
            for _ in 0..10 {
                let list = winproc::parents();
                let inside: HashSet<u32> = job.pids().into_iter().collect();
                let new: Vec<(u32, u64)> = list.into_iter().filter(|(pid, _)| !inside.contains(pid)).filter_map(|(pid, parent)| {
                    let &(_, older) = found.iter().find(|p| p.0 == parent)?;
                    let (_, born) = process_identity(pid)?;
                    (born >= older && !found.contains(&(pid, born))).then_some((pid, born))
                }).collect();
                if new.is_empty() {
                    return all;
                }
                for (pid, _) in &new {
                    all &= job.assign_pid(*pid).is_ok() || !process_alive(*pid);
                }
                found.extend(new);
            }
            false
        });
        if !followed {
            self.inner.lock().unwrap().leftovers_from.insert(owner.into(), None);
        }
    }

    #[cfg(not(windows))]
    pub(super) fn follow_programs(&self, _pid: u32, _owner: &str) {}

    /// When Anton closes: notes that no agent has left a program, if that is certain.
    pub(super) fn leave_no_programs(&self) {
        let data = &self.data_dir;
        if !data.is_absolute() {
            return;
        }
        let leave = || -> std::io::Result<()> {
            // What was stopped just now takes Windows a moment.
            let deadline = Instant::now() + Duration::from_millis(500);
            loop {
                let (busy, unknown) = {
                    let inner = self.inner.lock().unwrap();
                    let uses: Vec<Use> = inner.leftovers_from.keys().map(|owner| inner.temp_use(owner)).collect();
                    (inner.workers > 0 || !inner.running.is_empty() || !inner.quick_running.is_empty() || uses.contains(&Use::Works), uses.contains(&Use::Unknown))
                };
                if unknown || busy && Instant::now() >= deadline {
                    return Ok(());
                }
                if !busy {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            // A program from before this run can still be there. A list that cannot be read is not an empty one.
            let folders = match std::fs::read_dir(folder(data)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                list => list?.map(|entry| made(&entry?.path())).collect::<std::io::Result<Vec<u64>>>()?,
            };
            let ours = self.inner.lock().unwrap().leftovers_began;
            if folders.into_iter().min().is_some_and(|oldest| may_run_from_before(data, oldest, ours)) {
                return Ok(());
            }
            match std::fs::write(note(data), NONE) {
                // Without the folder around it no agent has run yet.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                left => left,
            }
        };
        if let Err(e) = leave() {
            eprintln!("Could not note that no agent has left a program: {e}");
        }
    }

    /// Looks at every agent's folder now and then, also for what was left when Anton closed or crashed.
    pub(super) fn watch_leftovers(&self, now: i64) {
        let all = folder(&self.data_dir);
        let busy = Arc::new(());
        let (rested, took) = {
            let mut inner = self.inner.lock().unwrap();
            if inner.shutting_down || (0..EVERY_MS).contains(&(now - inner.leftovers_at)) || inner.leftovers.strong_count() > 0 {
                return;
            }
            inner.leftovers_at = now;
            inner.leftovers = Arc::downgrade(&busy);
            inner.leftovers_rested += EVERY_MS;
            (inner.leftovers_rested, inner.leftovers_took)
        };
        let sup = self.clone();
        // Not a worker: Anton does not wait for this when it closes, and goes on at the next start.
        let started = std::thread::Builder::new().name("leftovers".into()).spawn(move || {
            let _busy = busy;
            // A million files take a while to go through, and the disk has other work to do. The free
            // space is cheap to ask for, and a disk that runs out cannot wait as long.
            let low = crate::resources::drive_free_bytes(&all).is_some_and(|left| left < LIMITS.free);
            if rested < took * if low { 3 } else { 20 } {
                return;
            }
            let began = Instant::now();
            sup.clear_leftovers(&LIMITS, crate::resources::drive_free_bytes);
            let mut inner = sup.inner.lock().unwrap();
            inner.leftovers_took = began.elapsed().as_millis() as i64;
            inner.leftovers_rested = 0;
        });
        if let Err(e) = started {
            eprintln!("Could not look for temporary files: {e}");
        }
    }

    pub(super) fn clear_leftovers(&self, limits: &Limits, free: impl Fn(&Path) -> Option<u64>) {
        let all = folder(&self.data_dir);
        if !self.data_dir.is_absolute() {
            return;
        }
        // An agent can put a link where a folder of Anton's was. What it leads to is not Anton's to clear.
        let Some(_held) = hold(&all, &self.data_dir) else { return };
        let short = || free(&all).map_or(0, |left| limits.free.saturating_sub(left));
        let low = || short() > 0;
        let clear = |owner: &str, cut_off: bool| self.clear_after(owner, &all, limits, cut_off).unwrap_or_else(|e| {
            eprintln!("Could not clear the temporary files of {owner}: {e:#}");
            Look::Held
        });
        let (mut working, mut waiting, mut held) = (Vec::new(), Vec::new(), Vec::new());
        for entry in std::fs::read_dir(&all).into_iter().flatten().flatten() {
            let owner = entry.file_name().to_string_lossy().into_owned();
            if owner.strip_prefix(OLD).is_some_and(is_id) {
                discard(&entry.path());
                if entry.path().symlink_metadata().is_ok() {
                    held.push(owner);
                }
                continue;
            }
            let used = self.inner.lock().unwrap().temp_use(&owner);
            match used {
                Use::Works => working.push(owner),
                Use::Unknown => held.push(owner),
                Use::Over => match clear(&owner, false) {
                    Look::Done => {}
                    Look::Waits => waiting.push(owner),
                    Look::Held => held.push(owner),
                },
            }
        }
        // The files of work that goes on later are the last to go, the largest first, and only until
        // there is room again.
        if !waiting.is_empty() && low() {
            waiting.sort_by_cached_key(|owner| std::cmp::Reverse(measure(&all.join(owner), u64::MAX, u64::MAX, false).0));
            waiting.retain(|owner| !low() || clear(owner, true) != Look::Done);
        }
        held.extend(waiting);
        if let Err(e) = self.watch_working(&working, &all, limits, short()) {
            eprintln!("Could not follow the agents' temporary files: {e:#}");
        }
        if let Err(e) = self.watch_held(&held, &all, limits, low()) {
            eprintln!("Could not follow the temporary files that are left: {e:#}");
        }
        self.say_what_was_done();
    }

    /// Tells the owner what cannot be undone, and tries again at the next look when it could not be saved.
    fn say_what_was_done(&self) {
        let left = std::mem::take(&mut self.inner.lock().unwrap().leftovers_say);
        for (owner, text, programs) in left {
            let told = self.store().and_then(|s| {
                let (chat, name) = about(&s, &owner)?;
                tell(&s, &chat, text, &[("name", &name), ("programs", &programs)])
            });
            if let Err(e) = told {
                eprintln!("Could not tell about the temporary files of {owner}: {e:#}");
                self.inner.lock().unwrap().leftovers_say.push((owner, text, programs));
            }
        }
    }

    /// Removes the folder of an agent that does nothing now, or leaves all of it. `cut_off` is for
    /// work that goes on later: its files go when they are many, and the owner and the agent hear it.
    fn clear_after(&self, owner: &str, all: &Path, limits: &Limits, cut_off: bool) -> Result<Look> {
        let s = self.store()?;
        let known: bool = s.conn().query_row("SELECT EXISTS(SELECT 1 FROM members WHERE id=?1)", [owner], |r| r.get(0))?;
        // A removed agent is in no list. Anything else in here is not a folder that Anton made.
        if !known && !owner.rsplit('-').next().is_some_and(is_id) {
            return Ok(Look::Done);
        }
        let own = all.join(owner);
        let Ok(made) = made(&own) else { return Ok(Look::Done) };
        // A turn whose end is not saved, as after a crash, still has its work left. It is held first when its team starts.
        let waits = known && (recover::has_work(&s, owner)? || limit_wait::waits(&s, owner)? || s.running_turn(owner)?.is_some());
        // It was stopped for these files, and the owner has heard that they go.
        let filled = waits && s.runtime(owner).last_error.is_some_and(|e| e.ends_with(STOPPED));
        if waits && !filled && !cut_off {
            return Ok(Look::Waits);
        }
        let ours = self.inner.lock().unwrap().leftovers_began;
        if may_run_from_before(&self.data_dir, made, ours) {
            return Ok(Look::Held);
        }
        // Work that ended with a question goes on too, so the agent hears it whatever the reason was.
        let mut news = known && !lost(&s, owner)?;
        if !own.is_symlink() {
            let (bytes, files, latest) = measure(&own, limits.bytes, limits.files, false);
            // Some files say that they are from the future.
            let recent = SystemTime::now().duration_since(latest).map_or(true, |age| age < KEEP);
            if bytes <= limits.bytes && files <= limits.files && (recent || waits) {
                return Ok(Look::Done);
            }
            news &= files > 0;
        }
        if bash_tmp::is_in(&own)? {
            return Ok(Look::Held);
        }
        if news {
            // Before the files go, so that a crash in between cannot leave the agent without it.
            s.set_meta(&lost_key(owner), "1")?;
        }
        let old = all.join(format!("{OLD}{}", new_id()));
        let moved = {
            // A turn that starts now waits for this, and then gets a new folder.
            let mut inner = self.inner.lock().unwrap();
            // Windows refuses to move a folder when a program has anything in it open, or works in it.
            let moved = inner.temp_use(owner) == Use::Over && std::fs::rename(&own, &old).is_ok();
            if moved {
                inner.leftovers_from.remove(owner);
                inner.leftovers_open.remove(owner);
                if waits && !filled {
                    inner.leftovers_say.push((owner.into(), CLEARED, String::new()));
                }
            }
            moved
        };
        if !moved {
            if news {
                heard(&s, owner)?;
            }
            return Ok(Look::Held);
        }
        discard(&old);
        Ok(Look::Done)
    }

    /// Files that cannot go yet take room as well, and nobody else would tell about them.
    fn watch_held(&self, held: &[String], all: &Path, limits: &Limits, low: bool) -> Result<()> {
        let s = self.store()?;
        let size = |up_to: u64| held.iter().fold(0, |size, owner| if size > up_to { size } else { size + measure(&all.join(owner), up_to, u64::MAX, false).0 });
        let (much, told) = (size(limits.tell), s.read_meta(HELD_TOLD)?.is_some());
        if told && much <= limits.bytes {
            // The next time is news again.
            s.conn().execute("DELETE FROM meta WHERE key=?1", [HELD_TOLD])?;
        }
        if told || much <= if low { limits.bytes } else { limits.tell } {
            return Ok(());
        }
        let gb = ((size(u64::MAX) + GB / 2) / GB).max(1).to_string();
        tell(&s, crate::assistant::ID, "Agenternas tillfälliga filer tar ungefär {size} GB. Anton kan inte ta bort dem än, eftersom ett program kan använda dem eller ett arbete ska fortsätta med dem. De som ett program använder går att ta bort när datorn har startats om.",
            &[("size", &gb)])?;
        s.set_meta(HELD_TOLD, "1")
    }

    /// A disk that runs out takes the other agents and Anton's own data with it, so before that the
    /// agent with most files has to stop. `short` is how much room is missing.
    fn watch_working(&self, working: &[String], all: &Path, limits: &Limits, short: u64) -> Result<()> {
        {
            let mut inner = self.inner.lock().unwrap();
            // The next look at millions of files comes after three times as long as the last one took.
            let looks = Duration::from_millis(5 * inner.leftovers_took.max(0) as u64);
            let counts = limits.counts.max(looks).min(Duration::from_secs(60 * 60));
            inner.leftovers_notice.retain(|_, notice| notice.at.elapsed() < counts);
        }
        let low = short > 0;
        let up_to = if low { u64::MAX } else { limits.tell };
        let mut sizes: Vec<(u64, &String)> = working.iter().map(|owner| (measure(&all.join(owner), up_to, u64::MAX, low).0, owner)).collect();
        if !low {
            for (_, owner) in sizes.iter().filter(|(size, _)| *size > limits.tell) {
                self.tell_of_much(owner, limits)?;
            }
            return Ok(());
        }
        sizes.sort();
        let seen = (limits.seen)();
        let size = |of: &[(u64, &String)]| of.iter().map(|(size, _)| size).sum::<u64>();
        // An agent with a program that the owner can be working in is last, unless the others are too small to help.
        let (shown, mut rest): (Vec<_>, Vec<_>) = sizes.into_iter().partition(|(_, owner)| self.shown_by_turn(owner, seen.as_ref()).is_some());
        // Several with a little less each fill the disk as well.
        let much = |rest: &[(u64, &String)]| size(&shown) + size(rest) > limits.tell;
        let mut stopped = false;
        while !stopped && much(&rest) && (shown.is_empty() || size(&rest) > limits.tell || size(&rest) >= short) {
            let Some((_, owner)) = rest.pop() else { break };
            stopped = self.stop_for_room(owner, None, seen.as_ref());
        }
        if stopped || !much(&rest) {
            return Ok(());
        }
        self.last_to_stop(&shown).map_or(Ok(()), |owner| self.stop_after_notice(owner, seen.as_ref(), limits))
    }

    /// Of the agents with a window, in order of size, the one with most files. One that the owner has
    /// been told about stays the choice as long as it has about as much. Of two that grow together he
    /// would hear about both otherwise.
    fn last_to_stop<'a>(&self, shown: &[(u64, &'a String)]) -> Option<&'a str> {
        let inner = self.inner.lock().unwrap();
        let told = |owner: &str| inner.leftovers_notice.get(owner).is_some_and(|notice| inner.temp_turn(owner).is_some_and(|(turn, _)| turn == notice.turn));
        let most = shown.last()?;
        let (_, owner) = shown.iter().rev().find(|(size, owner)| *size >= most.0 / 2 && told(owner)).unwrap_or(most);
        Some(owner.as_str())
    }

    /// The turn that goes on and its programs with a window, which would close with it. None without any.
    pub(super) fn shown_by_turn(&self, owner: &str, seen: Option<&HashSet<u32>>) -> Option<(u64, BTreeSet<String>)> {
        let (turn, pid) = self.inner.lock().unwrap().temp_turn(owner)?;
        let ends = ends_with(pid?);
        // When Windows cannot say, each of them can have one.
        let shown: Vec<u32> = ends.iter().copied().filter(|pid| seen.is_none_or(|seen| seen.contains(pid))).collect();
        if shown.is_empty() {
            return None;
        }
        // One without a name is told about by the agent's own program.
        let programs = Some(names(&shown)).filter(|named| !named.is_empty()).unwrap_or_else(|| names(&ends));
        (!programs.is_empty()).then_some((turn, programs))
    }

    /// Asks the owner to save first, and stops the turn when he has had time for that. A program that
    /// he has not been told about gives him that time again.
    fn stop_after_notice(&self, owner: &str, seen: Option<&HashSet<u32>>, limits: &Limits) -> Result<()> {
        let Some((turn, programs)) = self.shown_by_turn(owner, seen) else { return Ok(()) };
        let (told, waited) = match self.inner.lock().unwrap().leftovers_notice.get(owner).filter(|notice| notice.turn == turn) {
            Some(notice) => (notice.programs.clone(), notice.at.elapsed() >= limits.notice),
            None => Default::default(),
        };
        if !programs.is_subset(&told) {
            let s = self.store()?;
            let (chat, name) = about(&s, owner)?;
            tell(&s, &chat, SAVE, &[("name", &name), ("programs", &listed(&programs))])?;
            let notice = Notice { turn, programs: &told | &programs, at: Instant::now() };
            self.inner.lock().unwrap().leftovers_notice.insert(owner.into(), notice);
        } else if waited {
            self.stop_for_room(owner, Some(turn), seen);
        }
        Ok(())
    }

    /// Stops the agent's turn, or what is left running after it. A program with a window can hold
    /// something that the owner has not saved, so what is left with one stays, and then this says no.
    /// With `only`, no other turn than that one is stopped.
    fn stop_for_room(&self, owner: &str, only: Option<u64>, seen: Option<&HashSet<u32>>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let turn = inner.temp_turn(owner);
        if only.is_some() && only != turn.map(|(turn, _)| turn) {
            return false;
        }
        if let Some((_, pid)) = turn {
            // Until the turn has a process, the disk check can still try another agent.
            let Some(pid) = pid else { return false };
            if let Some(pulse) = inner.pulses.get(owner) {
                // The turn's own thread sees the end and tells the owner why.
                pulse.fill();
            }
            drop(inner);
            kill_tree(pid);
            return true;
        }
        // No new turn can begin before these have ended.
        let Some(job) = inner.leftovers_from.get(owner).cloned().flatten() else { return false };
        let pids = job.pids();
        let Some(seen) = seen.filter(|_| job.accounting().is_some_and(|now| now.active_processes as usize <= pids.len())) else { return false };
        let open: Vec<u32> = pids.iter().copied().filter(|pid| seen.contains(pid)).collect();
        if !open.is_empty() {
            let programs = listed(&names(&open));
            if !programs.is_empty() && inner.leftovers_open.get(owner) != Some(&programs) {
                inner.leftovers_say.push((owner.into(), OPEN, programs.clone()));
                inner.leftovers_open.insert(owner.into(), programs);
            }
            return false;
        }
        let programs = listed(&names(&pids));
        if let Err(e) = job.end() {
            eprintln!("Could not close what is left after {owner}: {e:#}");
            return false;
        }
        if !programs.is_empty() {
            inner.leftovers_say.push((owner.into(), CLOSED, programs));
        }
        true
    }

    /// Told once in a turn.
    fn tell_of_much(&self, owner: &str, limits: &Limits) -> Result<()> {
        let (team, turn) = {
            let inner = self.inner.lock().unwrap();
            let Some(run) = inner.running.get(owner).filter(|run| inner.leftovers_told.get(owner) != Some(&run.token)) else { return Ok(()) };
            (run.team.clone(), run.token)
        };
        let s = self.store()?;
        let (team, member) = (s.team(&team)?, s.member(owner)?);
        let text = recover::in_owners_language(&s, if crate::assistant::is_direct(&team.id) {
            "Arbetet här har skapat mer än {size} GB tillfälliga filer. Anton tar bort dem när arbetet är klart och stoppar det om disken håller på att ta slut."
        } else {
            "{name} i {project} har skapat mer än {size} GB tillfälliga filer. Anton tar bort dem när agenten är klar och stoppar den om disken håller på att ta slut."
        }, &[("size", &(limits.tell / GB).to_string()), ("name", &member.name), ("project", &team.name)]);
        s.post_display_message(&recover::owner_chat(&s, &team)?, crate::assistant::NAME, USER, &text)?;
        self.inner.lock().unwrap().leftovers_told.insert(owner.into(), turn);
        Ok(())
    }
}

/// The shape of every id that Anton makes.
fn is_id(text: &str) -> bool {
    text.len() == 12 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    const SMALL: Limits = Limits { bytes: 1000, files: 10, tell: 5000, free: GB, notice: Duration::from_secs(60), counts: Duration::from_secs(600), seen: with_window };

    struct Fixture {
        s: Store,
        sup: Supervisor,
        lead: Member,
        other: Member,
        tmp: tempfile::TempDir,
    }

    impl Fixture {
        fn new(script: &str) -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let db = tmp.path().join("jarvis.db");
            let mut s = Store::open(&db).unwrap();
            let team = Team { id: new_id(), name: "Webbtest".into(), description: String::new(), project_path: tmp.path().display().to_string(),
                permission_mode: PermissionMode::Auto, isolate_plugins: true, created_at: now_ms() };
            let lead = Member::new(&team.id, "lead", true);
            let other = Member::new(&team.id, "other", false);
            s.create_team(&team, &[lead.clone(), other.clone()]).unwrap();
            let script = script.to_owned();
            let sup = Supervisor::new(db, tmp.path().join("data"), "unused".into(), Arc::new(move |_| {
                Some(CliCommand { program: "cmd".into(), prefix_args: vec!["/C".into(), format!("{script} & rem")] })
            }));
            sup.use_single_voice();
            sup.inner.lock().unwrap().launched.insert(team.id.clone());
            Self { s, sup, lead, other, tmp }
        }
        fn own(&self) -> PathBuf {
            self.of(&self.lead.id)
        }
        fn of(&self, owner: &str) -> PathBuf {
            folder(&self.tmp.path().join("data")).join(owner)
        }
        fn ask(&self, m: &Member) -> Message {
            self.sup.store().unwrap().send_message(&m.team_id, USER, &m.name, "Testa sidan").unwrap()
        }
        fn start(&self) {
            self.start_one(&self.lead);
        }
        fn start_one(&self, m: &Member) {
            let team = self.s.team(&m.team_id).unwrap();
            self.ask(m);
            let inbox = self.s.pending_inbox(&m.id).unwrap();
            let started = self.sup.start_turn_inner(&self.s, &team, &[self.lead.clone(), self.other.clone()], m, inbox, TurnTrigger::Explicit, false).unwrap();
            assert!(matches!(started, StartResult::Started));
        }
        /// What an agent left when nothing runs any more.
        fn left(&self, owner: &str, bytes: usize) -> PathBuf {
            std::fs::create_dir_all(self.of(owner).join("site")).unwrap();
            let file = self.of(owner).join("site").join("cache");
            std::fs::write(&file, "x".repeat(bytes)).unwrap();
            file
        }
        /// A program that goes on after the agent's turn.
        fn serves(&self, owner: &str) -> std::process::Child {
            let server = hidden("ping", &["-n", "61", "127.0.0.1"]);
            self.sup.follow_programs(server.id(), owner);
            server
        }
        /// The two programs of a turn that pings: its shell and the ping.
        fn programs(&self, m: &Member) -> [u32; 2] {
            let shell = self.sup.inner.lock().unwrap().temp_turn(&m.id).unwrap().1.unwrap();
            let ping = || ends_with(shell).into_iter().find(|pid| process_identity(*pid).is_some_and(|(name, _)| name == "ping"));
            self.until("the turn works", || ping().is_some());
            [shell, ping().unwrap()]
        }
        /// A look with so much room missing, and what the owner has been told to save until then.
        fn asked_to_save(&self, limits: &Limits, short: u64) -> Vec<String> {
            self.sup.clear_leftovers(limits, |_| Some(GB - short));
            self.told().into_iter().filter(|text| text.contains("Spara det du vill ha kvar i")).collect()
        }
        fn until(&self, what: &str, done: impl Fn() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(30);
            while !done() {
                assert!(Instant::now() < deadline, "never happened: {what}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        fn told(&self) -> Vec<String> {
            self.s.messages(crate::assistant::ID, 50).unwrap_or_default().into_iter()
                .chain(self.s.messages(&self.lead.team_id, 50).unwrap()).filter(|m| m.to == USER).map(|m| m.text).collect()
        }
    }

    fn hidden(program: &str, args: &[&str]) -> std::process::Child {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(std::process::Command::new(program).args(args).stdout(std::process::Stdio::null()), CREATE_NO_WINDOW)
            .spawn().unwrap()
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.sup.stop_all_and_wait(Duration::from_secs(5));
        }
    }

    const PROFILES: &str = "for /L %i in (1,1,20) do (mkdir %TEMP%\\edge-%i && type page.txt > %TEMP%\\edge-%i\\cache)";

    #[test]
    fn much_that_a_turn_leaves_goes_when_it_is_over_and_little_stays_a_day() {
        let f = Fixture::new(PROFILES);
        std::fs::write(f.tmp.path().join("page.txt"), "x".repeat(100)).unwrap();
        f.start();
        f.until("the turn ended", || !f.sup.is_running(&f.lead.id));
        let own = f.own();
        assert_eq!(std::fs::read_dir(&own).unwrap().count(), 20, "the agent's files are in its own folder");
        // Git keeps its files read-only.
        let object = own.join("edge-1").join("cache");
        let mut rights = object.metadata().unwrap().permissions();
        rights.set_readonly(true);
        std::fs::set_permissions(&object, rights).unwrap();
        let answer = quick(&f.lead.team_id);
        f.left(&answer, 2000);
        // The stand-in gave no answer, so Anton would try again with the same files. Then the work is done.
        f.sup.clear_leftovers(&SMALL, |_| None);
        assert_eq!(std::fs::read_dir(&own).unwrap().count(), 20);
        let asked: Vec<String> = f.s.pending_inbox(&f.lead.id).unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!(asked.len(), 1);
        f.s.mark_delivered(&f.lead.id, &asked).unwrap();
        // Windows takes a moment to end the console that the program ran in.
        f.until("twenty browser profiles went", || { f.sup.clear_leftovers(&SMALL, |_| None); !own.exists() });
        assert!(!f.of(&answer).exists());
        assert_eq!(std::fs::read_dir(own.parent().unwrap()).unwrap().count(), 0, "all of it is gone, not only moved");

        std::fs::create_dir_all(own.join("matning")).unwrap();
        std::fs::write(own.join("matning").join("mat.mjs"), "1").unwrap();
        f.sup.clear_leftovers(&SMALL, |_| None);
        assert!(own.join("matning").join("mat.mjs").exists(), "a small file that the next turn can need went");
    }

    #[test]
    fn nothing_goes_while_a_program_has_one_of_the_files_open() {
        let f = Fixture::new("rem");
        let own = f.own();
        for name in ["open", "done"] {
            std::fs::create_dir_all(own.join(name)).unwrap();
            std::fs::write(own.join(name).join("log"), "x".repeat(2000)).unwrap();
        }
        std::fs::write(own.join("loose"), "x").unwrap();
        // Rust lets others remove what it has open, like Node and Chrome do.
        for file in [own.join("open").join("log"), own.join("loose")] {
            let open = std::fs::File::open(&file).unwrap();
            f.sup.clear_leftovers(&SMALL, |_| None);
            assert!(file.exists() && own.join("done").join("log").exists());
            drop(open);
        }
        f.sup.clear_leftovers(&SMALL, |_| None);
        assert!(!own.exists());
    }

    #[test]
    fn nothing_goes_while_a_program_from_the_turn_still_runs() {
        let f = Fixture::new("rem");
        let file = f.left(&f.lead.id, 2000);
        let mut shell = std::process::Command::new("cmd").args(["/C", "ping -n 61 127.0.0.1 > ready.txt"]).current_dir(f.tmp.path()).spawn().unwrap();
        f.sup.follow_programs(shell.id(), &f.lead.id);
        let job = f.sup.inner.lock().unwrap().leftovers_from[&f.lead.id].clone().unwrap();
        let server = || job.pids().into_iter().find(|pid| process_identity(*pid).is_some_and(|(name, _)| name == "ping"));
        // One that has only just begun can end together with its shell.
        f.until("the server works", || f.tmp.path().join("ready.txt").metadata().is_ok_and(|meta| meta.len() > 0) && server().is_some());
        // The agent's own program ends and the server that it started goes on.
        shell.kill().unwrap();
        shell.wait().unwrap();
        f.until("the shell ended", || !job.pids().contains(&shell.id()));
        f.sup.clear_leftovers(&SMALL, |_| Some(1));
        assert!(file.exists() && server().is_some());
        // Also a server is stopped before the disk is full, and the owner may have been using it.
        std::fs::write(&file, "x".repeat(6000)).unwrap();
        f.sup.clear_leftovers(&SMALL, |_| Some(1));
        let told = f.told();
        assert!(told.len() == 1 && told[0].ends_with("kördes efter ett arbete av lead (Webbtest): ping."), "{told:?}");
        f.until("the server ended and its files went", || {
            f.sup.clear_leftovers(&SMALL, |_| None);
            server().is_none() && !f.own().exists()
        });
    }

    #[test]
    fn a_program_that_outlived_an_earlier_anton_keeps_the_files() {
        // Windows, the owner's desktop from 10, a program from the desktop at 50, and Anton closed at 60.
        let desktop = [(4, 0, None), (100, 4, Some(5)), (200, 77, Some(10)), (300, 200, Some(50)), (301, 300, Some(51))];
        assert!(!left_alone(&desktop, 20, 60));
        let with = |one: (u32, u32, Option<u64>)| desktop.iter().copied().chain([one]).collect::<Vec<_>>();
        assert!(left_alone(&with((400, 999, Some(40))), 20, 60), "a server whose agent has ended");
        assert!(left_alone(&with((400, 301, Some(40))), 20, 60), "the agent's number belongs to a newer program");
        assert!(!left_alone(&with((400, 999, Some(19))), 20, 60), "it was there before the folder");
        assert!(!left_alone(&with((400, 999, Some(60))), 20, 60), "it came after Anton started again");
        assert!(!left_alone(&with((400, 100, Some(40))), 20, 60) && !left_alone(&with((400, 4, Some(40))), 20, 60), "Windows started it");
        // Nothing lives through signing out.
        if let Some(at) = winproc::signed_in() {
            assert!(at < clock());
            assert!(!may_run_from_before(Path::new("C:\\nowhere"), at - 1, clock()));
        }
    }

    /// A second Anton can wait a while for the first one to close.
    #[test]
    fn a_program_that_came_while_this_anton_waited_for_the_other_one_keeps_the_files() {
        let f = Fixture::new("rem");
        let file = f.left(&f.lead.id, 2000);
        let mut shell = hidden("cmd", &["/C", "start /B ping -n 61 127.0.0.1"]);
        let server = || winproc::parents().into_iter().find(|&(pid, parent)| parent == shell.id() && process_identity(pid).is_some_and(|(name, _)| name == "ping"));
        f.until("the server works", || server().is_some());
        let (server, _) = server().unwrap();
        shell.wait().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let next = Supervisor::new(f.tmp.path().join("jarvis.db"), f.tmp.path().join("data"), "unused".into(), Arc::new(|_| None));
        next.clear_leftovers(&SMALL, |_| None);
        let kept = file.exists();
        kill_tree(server);
        assert!(kept);
    }

    #[test]
    fn a_proper_close_without_programs_lets_the_files_from_before_go() {
        use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
        const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let f = Fixture::new("rem");
        let data = f.tmp.path().join("data");
        let known = || std::fs::read_to_string(note(&data)).ok();
        let ours = f.sup.inner.lock().unwrap().leftovers_began;
        // Before the first turn there is nothing to say.
        f.sup.leave_no_programs();
        assert_eq!((known(), known_from(&data, ours)), (None, 0));
        f.start();
        f.until("the turn ended", || !f.sup.is_running(&f.lead.id));
        assert_eq!(known(), Some(ours.to_string()));
        assert_eq!((known_from(&data, ours), known_from(&data, ours - 1)), (ours, 0), "the clock can have been set back");
        for asked in f.s.pending_inbox(&f.lead.id).unwrap() {
            f.s.mark_delivered(&f.lead.id, &[asked.id]).unwrap();
        }
        // A server that an agent left, and then one that Windows could not say anything about.
        let mut server = f.serves(&f.other.id);
        f.sup.leave_no_programs();
        assert_eq!(known(), Some(ours.to_string()));
        server.kill().unwrap();
        server.wait().unwrap();
        f.sup.inner.lock().unwrap().leftovers_from.insert(f.lead.id.clone(), None);
        f.sup.leave_no_programs();
        assert_eq!(known(), Some(ours.to_string()));
        f.sup.inner.lock().unwrap().leftovers_from.remove(&f.lead.id);
        f.sup.leave_no_programs();
        assert_eq!(known().as_deref(), Some(NONE));

        // The next run finds a folder from the one before.
        let file = f.left(&f.lead.id, 2000);
        std::fs::OpenOptions::new().access_mode(FILE_WRITE_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(f.own()).unwrap()
            .set_times(std::fs::FileTimes::new().set_created(SystemTime::now() - Duration::from_secs(60 * 60))).unwrap();
        assert!(made(&f.own()).unwrap() < ours);
        f.sup.clear_leftovers(&SMALL, |_| None);
        assert!(!file.exists());
        // Its first turn can leave a program when it crashes.
        f.start();
        f.until("the turn ended", || !f.sup.is_running(&f.lead.id));
        assert_eq!(known(), Some(ours.to_string()));
        // A list of folders that cannot be read can have had an old one in it.
        let all = folder(&data);
        std::fs::remove_dir_all(&all).unwrap();
        std::fs::write(&all, "").unwrap();
        f.sup.leave_no_programs();
        assert_eq!(known(), Some(ours.to_string()));
        std::fs::remove_file(&all).unwrap();
        f.sup.shutdown(Duration::from_secs(5));
        assert_eq!(known().as_deref(), Some(NONE));
    }

    #[test]
    fn work_that_was_cut_off_keeps_its_files_until_it_has_gone_on() {
        let f = Fixture::new("if exist refused.txt (sort > said.txt) else (echo x > refused.txt & exit 1)");
        let held = |ids: &str| f.s.set_meta(&format!("interrupted:{}", f.lead.id), ids).unwrap();
        held(r#"["message"]"#);
        let file = f.left(&f.lead.id, 2000);
        f.sup.clear_leftovers(&SMALL, |_| Some(2 * GB));
        assert!(file.exists());
        // The files of finished work go first when the disk runs out, and that can be enough.
        let done = f.left(&f.other.id, 2000);
        f.sup.clear_leftovers(&SMALL, |_| Some(if done.exists() { 1 } else { 2 * GB }));
        assert!(file.exists() && !done.exists());
        // Its work can go on too, after an answer. Only the agent needs to know.
        assert!(lost(&f.s, &f.other.id).unwrap());
        // Little does not help the disk, but the work can need it.
        std::fs::write(&file, "x".repeat(900)).unwrap();
        f.sup.clear_leftovers(&SMALL, |_| Some(1));
        assert!(file.exists() && f.told().is_empty() && !lost(&f.s, &f.lead.id).unwrap());
        std::fs::write(&file, "x".repeat(2000)).unwrap();
        // The owner hears it also when the chat cannot be written at that moment.
        f.s.conn().execute_batch("CREATE TRIGGER no_chat BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT, 'no chat now'); END").unwrap();
        f.sup.clear_leftovers(&SMALL, |_| Some(1));
        assert!(!f.own().exists() && f.told().is_empty());
        f.s.conn().execute_batch("DROP TRIGGER no_chat").unwrap();
        for _ in 0..2 {
            f.sup.clear_leftovers(&SMALL, |_| Some(1));
            let told = f.told();
            assert!(told.len() == 1 && told[0].contains("ett arbete som ska fortsätta: lead (Webbtest)."), "{told:?}");
        }
        // The service refuses the first turn at once, so the agent has not heard it yet.
        f.start();
        f.until("the turn was refused", || !f.sup.is_running(&f.lead.id));
        assert!(f.tmp.path().join("refused.txt").exists() && lost(&f.s, &f.lead.id).unwrap());
        // Then it hears it, once.
        for hears in [true, false] {
            f.start();
            f.until("the turn ended", || !f.sup.is_running(&f.lead.id));
            let said = String::from_utf8_lossy(&std::fs::read(f.tmp.path().join("said.txt")).unwrap()).into_owned();
            assert_eq!(said.contains("[Temporary files]"), hears, "{said}");
        }
        for asked in f.s.pending_inbox(&f.lead.id).unwrap() {
            f.s.mark_delivered(&f.lead.id, &[asked.id]).unwrap();
        }

        let file = f.left(&f.lead.id, 2000);
        held("[]");
        // What the owner has asked for and the agent has not begun with counts too.
        let asked = f.ask(&f.lead);
        f.sup.clear_leftovers(&SMALL, |_| Some(2 * GB));
        assert!(file.exists());
        // Anton crashed in the middle of it, and its team has not started again.
        assert!(f.s.commit_turn_start(&f.lead.id, &[asked.id], 1, "", None).unwrap());
        assert!(!recover::has_work(&f.s, &f.lead.id).unwrap());
        f.sup.clear_leftovers(&SMALL, |_| Some(2 * GB));
        assert!(file.exists());
        f.s.drop_running_turn(&f.lead.id).unwrap();
        f.sup.clear_leftovers(&SMALL, |_| Some(2 * GB));
        assert!(!f.own().exists());
    }

    #[test]
    fn a_turn_without_a_process_does_not_count_as_stopped_for_room() {
        let tmp = tempfile::tempdir().unwrap();
        let sup = Supervisor::new(tmp.path().join("jarvis.db"), tmp.path().join("data"), "unused".into(), Arc::new(|_| None));
        let owner = new_id();
        let cancelled = Arc::new(AtomicBool::new(false));
        sup.inner.lock().unwrap().running.insert(owner.clone(), Running {
            team: new_id(), pid: None, token: 1, cancelled: cancelled.clone(),
        });
        let pulse = sup.start_pulse(&owner);

        assert!(!sup.stop_for_room(&owner, None, None), "the same disk check must be able to try another agent");
        assert_eq!(sup.inner.lock().unwrap().temp_turn(&owner), Some((1, None)));
        assert!(!cancelled.load(Ordering::SeqCst) && !pulse.filled());
    }

    #[test]
    fn of_several_agents_that_fill_the_disk_together_the_largest_is_stopped() {
        let f = Fixture::new("ping -n 31 127.0.0.1 >nul");
        for (m, bytes) in [(&f.lead, 2600), (&f.other, 3000)] {
            f.start_one(m);
            f.left(&m.id, bytes);
        }
        f.sup.clear_leftovers(&SMALL, |_| Some(2 * GB));
        assert!(f.sup.is_running(&f.lead.id) && f.sup.is_running(&f.other.id));
        f.sup.clear_leftovers(&SMALL, |_| Some(1));
        f.until("the largest stopped", || !f.sup.is_running(&f.other.id));
        f.until("its files went", || { f.sup.clear_leftovers(&SMALL, |_| Some(1)); !f.of(&f.other.id).exists() });
        assert!(f.sup.is_running(&f.lead.id) && f.own().exists());
    }

    #[test]
    fn files_that_cannot_go_yet_are_told_about_once_and_do_not_shield_another_agent() {
        let f = Fixture::new("ping -n 31 127.0.0.1 >nul");
        crate::assistant::ensure(&mut f.sup.store().unwrap(), &f.tmp.path().join("data")).unwrap();
        let heard = || f.told().iter().filter(|text| text.starts_with("Agenternas tillfälliga filer tar ungefär 1 GB.")).count();
        // Windows could not say which programs this agent has started.
        let unknown = || f.sup.inner.lock().unwrap().leftovers_from.insert(f.lead.id.clone(), None);
        unknown();
        let file = f.left(&f.lead.id, 2000);
        f.sup.clear_leftovers(&SMALL, |_| Some(2 * GB));
        assert_eq!(heard(), 0);
        f.sup.clear_leftovers(&SMALL, |_| Some(1));
        assert_eq!(heard(), 1);
        // It has the most, but the other one can be stopped.
        std::fs::write(&file, "x".repeat(9000)).unwrap();
        f.start_one(&f.other);
        f.left(&f.other.id, 6000);
        f.sup.clear_leftovers(&SMALL, |_| Some(1));
        f.until("the other agent stopped", || !f.sup.is_running(&f.other.id));
        assert!(file.exists());
        assert_eq!(heard(), 1);
        // When they have gone, the next time is news again.
        f.sup.inner.lock().unwrap().leftovers_from.remove(&f.lead.id);
        f.sup.clear_leftovers(&SMALL, |_| Some(2 * GB));
        assert!(!file.exists());
        unknown();
        f.left(&f.lead.id, 6000);
        f.sup.clear_leftovers(&SMALL, |_| Some(2 * GB));
        assert_eq!(heard(), 2);
    }

    #[test]
    fn a_program_with_a_window_is_never_closed_and_another_agent_is_stopped() {
        let f = Fixture::new("ping -n 31 127.0.0.1 >nul");
        let mut editor = f.serves(&f.lead.id);
        let file = f.left(&f.lead.id, 9000);
        f.start_one(&f.other);
        f.left(&f.other.id, 6000);
        static SEEN: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
        SEEN.lock().unwrap().push(editor.id());
        let with_editor = Limits { seen: || Some(SEEN.lock().unwrap().iter().copied().collect()), ..SMALL };
        for _ in 0..2 {
            f.sup.clear_leftovers(&with_editor, |_| Some(1));
            let told: Vec<String> = f.told().into_iter().filter(|text| text.contains("förrän du har stängt")).collect();
            assert!(told.len() == 1 && told[0].contains("ett arbete av lead (Webbtest) förrän du har stängt ping."), "{told:?}");
        }
        f.until("the other agent stopped", || !f.sup.is_running(&f.other.id));
        // Not knowing is no reason to close it either.
        f.sup.clear_leftovers(&Limits { seen: || None, ..SMALL }, |_| Some(1));
        assert!(editor.try_wait().unwrap().is_none() && file.exists());
        f.sup.clear_leftovers(&SMALL, |_| Some(1));
        editor.wait().unwrap();
        f.until("its files went", || { f.sup.clear_leftovers(&SMALL, |_| None); !file.exists() });
    }

    #[test]
    fn an_agent_with_a_window_is_stopped_last_and_after_a_notice() {
        let f = Fixture::new("ping -n 61 127.0.0.1 >nul");
        static SEEN: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
        let seen = Limits { seen: || Some(SEEN.lock().unwrap().iter().copied().collect()), ..SMALL };
        let look = |limits: &Limits, short: u64| f.asked_to_save(limits, short);
        for (m, bytes) in [(&f.lead, 6000), (&f.other, 3000)] {
            f.start_one(m);
            f.left(&m.id, bytes);
        }
        let [shell, editor] = f.programs(&f.lead);
        SEEN.lock().unwrap().push(editor);

        // The other one is too small to help, so it goes on. The owner hears it once.
        for _ in 0..2 {
            let told = look(&seen, 4000);
            assert!(told.len() == 1 && told[0].contains("i ping. ") && told[0].ends_with("arbetet av lead (Webbtest), och då stängs ping."), "{told:?}");
            assert!(f.sup.is_running(&f.lead.id) && f.sup.is_running(&f.other.id));
        }
        // When it is enough to stop that one, the window stays, whatever the owner has been told.
        look(&Limits { notice: Duration::ZERO, ..seen }, 2000);
        f.until("the agent without a window stopped", || !f.sup.is_running(&f.other.id));
        assert!(f.sup.is_running(&f.lead.id));
        assert_eq!(look(&seen, 4000).len(), 1, "he has just heard it");
        // Another program can hold something else, and then he gets the time again.
        SEEN.lock().unwrap().push(shell);
        for _ in 0..2 {
            let told = look(&seen, 4000);
            assert!(told.len() == 2 && told.iter().any(|text| text.ends_with("och då stängs cmd, ping.")), "{told:?}");
        }
        // Files that go back and forth around the limit do not make him hear it each time.
        for bytes in [100, 6000, 100, 6000] {
            f.left(&f.lead.id, bytes);
            assert_eq!(look(&seen, 4000).len(), 2, "{bytes}");
        }
        // But an old notice never counts, however long he had.
        let at_once = Limits { notice: Duration::ZERO, ..seen };
        assert_eq!(look(&Limits { counts: Duration::ZERO, ..at_once }, 4000).len(), 3);
        assert!(f.sup.is_running(&f.lead.id) && f.own().exists());
        // The notice is for this turn only.
        let turn = f.sup.inner.lock().unwrap().temp_turn(&f.lead.id).unwrap().0;
        assert!(!f.sup.stop_for_room(&f.lead.id, Some(turn + 1), None) && f.sup.is_running(&f.lead.id));
        look(&at_once, 4000);
        f.until("the agent stopped", || f.s.runtime(&f.lead.id).status == RunStatus::Error);
        assert_eq!(humanize_error(&f.s.runtime(&f.lead.id).last_error.unwrap()), STOPPED);
    }

    #[test]
    fn two_agents_with_windows_that_grow_together_do_not_take_turns() {
        let f = Fixture::new("ping -n 61 127.0.0.1 >nul");
        for (m, bytes) in [(&f.lead, 6000), (&f.other, 5000)] {
            f.start_one(m);
            f.left(&m.id, bytes);
            f.programs(m);
        }
        // Windows cannot say which windows there are, so each of them can have one.
        let unseen = Limits { seen: || None, ..SMALL };
        assert_eq!(f.asked_to_save(&unseen, 4000).len(), 1);
        f.left(&f.other.id, 7000);
        assert_eq!(f.asked_to_save(&unseen, 4000).len(), 1);
        f.asked_to_save(&Limits { notice: Duration::ZERO, ..unseen }, 4000);
        f.until("the first one stopped", || !f.sup.is_running(&f.lead.id));
        assert!(f.sup.is_running(&f.other.id));
    }

    #[test]
    fn a_note_that_another_program_holds_for_a_moment_stops_no_agent() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        std::fs::create_dir_all(data.join("runtime")).unwrap();
        std::fs::write(note(data), NONE).unwrap();
        let hold = || std::fs::OpenOptions::new().read(true).share_mode(0).open(note(data)).unwrap();
        let (mut scanner, mut pauses) = (Some(hold()), 0);
        know_from_now(data, 5, || {
            pauses += 1;
            if pauses == 3 { drop(scanner.take()); }
        }).unwrap();
        assert_eq!(known_from(data, 9), 5);
        let _scanner = hold();
        assert!(know_from_now(data, 5, || {}).is_err(), "it never let go");
    }

    #[test]
    fn a_window_that_the_owner_can_see_is_found() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE};
        let ours = || with_window().unwrap().contains(&std::process::id());
        let before = ours();
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // One pixel far outside the screen, so nobody is disturbed.
        let window = unsafe {
            CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), std::ptr::null(), WS_POPUP | WS_VISIBLE, -32000, -32000, 1, 1,
                std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
        };
        assert!(!window.is_null() && ours());
        assert!(unsafe { DestroyWindow(window) } != 0);
        assert_eq!(ours(), before);
    }

    #[test]
    fn an_agent_that_starts_programs_all_the_time_is_still_followed() {
        let f = Fixture::new("rem");
        let mut busy = hidden("cmd", &["/C", "for /L %i in (1,1,400) do @cmd /C rem"]);
        std::thread::sleep(Duration::from_millis(100));
        f.sup.follow_programs(busy.id(), &f.lead.id);
        let followed = f.sup.inner.lock().unwrap().leftovers_from[&f.lead.id].clone();
        assert!(busy.try_wait().unwrap().is_none(), "it ended before it could be followed");
        followed.expect("too many programs at once").end().unwrap();
        busy.wait().unwrap();
    }

    /// A folder outside with a file, and a junction to it. Windows needs no right to make one.
    fn link(target: &Path, at: &Path) {
        std::fs::create_dir_all(target).unwrap();
        std::fs::write(target.join("mine"), "x".repeat(5000)).unwrap();
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(at).arg(target).output().unwrap();
        assert!(made.status.success() && at.join("mine").exists(), "{made:?}");
    }

    #[test]
    fn what_a_link_leads_to_is_never_cleared() {
        let f = Fixture::new("rem");
        let project = f.tmp.path().join("project");
        let own = f.own();
        // Straight in the folder, and deep in a folder with much else.
        link(&project, &own.join("shortcut"));
        link(&project, &own.join("site").join("node_modules").join("lib"));
        std::fs::write(own.join("site").join("cache"), "x".repeat(2000)).unwrap();
        f.sup.clear_leftovers(&SMALL, |_| None);
        assert!(!own.exists() && project.join("mine").exists());

        // A link where the agent's own folder should be, and then where all of them should be.
        link(&project, &own);
        f.sup.clear_leftovers(&SMALL, |_| None);
        assert!(!own.is_symlink() && project.join("mine").exists());
        let all = own.parent().unwrap();
        std::fs::remove_dir(all).unwrap();
        let outside = f.tmp.path().join("outside");
        link(&outside, all);
        link(&project, &outside.join("site"));
        std::fs::create_dir_all(outside.join("real")).unwrap();
        std::fs::write(outside.join("real").join("mine"), "x".repeat(5000)).unwrap();
        f.sup.clear_leftovers(&SMALL, |_| None);
        assert!(outside.join("real").join("mine").exists() && outside.join("site").join("mine").exists());
        // The same one step up.
        std::fs::remove_dir(all).unwrap();
        let runtime = all.parent().unwrap();
        std::fs::remove_dir(runtime).unwrap();
        let outside = f.tmp.path().join("elsewhere");
        link(&outside, runtime);
        let file = f.left(&f.lead.id, 5000);
        f.sup.clear_leftovers(&SMALL, |_| None);
        assert!(file.exists() && outside.join("temp").join(&f.lead.id).exists());
    }

    #[test]
    fn stopping_and_cleaning_touch_only_the_folder_for_temporary_files() {
        let f = Fixture::new("ping -n 31 127.0.0.1 >nul");
        let data = f.tmp.path().join("data");
        let others = [f.tmp.path().join("project"), f.of("notes"), f.of("old-notes"), data.join("projects").join("a"), data.join("worktrees").join("a"), data.join("runtime").join("front")];
        for dir in &others {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("mine"), "x".repeat(6000)).unwrap();
        }
        f.start();
        std::fs::write(f.own().join("cache"), "x".repeat(6000)).unwrap();
        f.sup.clear_leftovers(&SMALL, |_| Some(1));
        f.until("the turn ended", || !f.sup.is_running(&f.lead.id));
        f.until("its files went", || { f.sup.clear_leftovers(&SMALL, |_| Some(1)); !f.own().exists() });
        assert!(others.iter().all(|dir| dir.join("mine").exists()));
    }

    #[test]
    fn a_working_agent_keeps_its_files_and_the_owner_hears_once_that_they_are_many() {
        let f = Fixture::new("ping -n 31 127.0.0.1 >nul");
        f.start();
        std::fs::write(f.own().join("cache"), "x".repeat(6000)).unwrap();
        for _ in 0..3 {
            f.sup.clear_leftovers(&SMALL, |_| Some(2 * GB));
        }
        assert!(f.own().join("cache").exists() && f.sup.is_running(&f.lead.id));
        let told = f.told();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].starts_with("lead i Webbtest har skapat mer än 0 GB tillfälliga filer."), "{told:?}");
    }

    #[test]
    fn an_agent_that_is_about_to_fill_the_disk_is_stopped_and_says_why() {
        let f = Fixture::new("ping -n 31 127.0.0.1 >nul");
        f.start();
        std::fs::write(f.own().join("cache"), "x".repeat(400)).unwrap();
        f.sup.clear_leftovers(&SMALL, |_| Some(1));
        assert!(f.sup.is_running(&f.lead.id), "an agent with few files was stopped for somebody else's");

        std::fs::write(f.own().join("cache"), "x".repeat(6000)).unwrap();
        f.sup.clear_leftovers(&SMALL, |_| Some(1));
        f.until("the agent stopped", || f.s.runtime(&f.lead.id).status == RunStatus::Error);
        assert_eq!(humanize_error(&f.s.runtime(&f.lead.id).last_error.unwrap()), STOPPED);
        f.until("the turn ended", || !f.sup.is_running(&f.lead.id));
        f.until("its files went", || { f.sup.clear_leftovers(&SMALL, |_| Some(1)); !f.own().exists() });
        // It does not begin to fill the disk again by itself.
        f.sup.tick_at(now_ms() + 2 * 60 * 60_000).unwrap();
        assert!(!f.sup.is_running(&f.lead.id));
        assert!(f.told().iter().any(|text| text.contains(STOPPED)), "{:?}", f.told());
        // The owner can let it go on, with a new folder and the same request.
        f.sup.resume(&f.lead.id).unwrap();
        f.until("the agent goes on", || { f.sup.tick().unwrap(); f.sup.is_running(&f.lead.id) && f.s.runtime(&f.lead.id).pid.is_some() });
        assert!(f.own().is_dir());
        assert_eq!(f.s.runtime(&f.lead.id).last_error, None);
    }
}
