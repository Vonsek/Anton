//! Moves the approved change forward: branch, work, tests, review, build, checks. Each step
//! can be repeated after a restart. A failure ends the change and leaves the running program,
//! its data and the main line as they were.
use super::{changes::{self, Change, State}, find_team, guard, release, source};
use crate::{
    assistant, delegation,
    model::{now_ms, TaskStatus, USER},
    prefs::Prefs,
    review_proof,
    store::Store,
    supervisor::{budget_state, Budget},
};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

const ATTEMPTS: u32 = 4;
const RETRY: i64 = 10 * 60_000;
pub(super) const TOOLS: &str = "check-tools";
const STOPPED: &str = "Stopped";
const NO_SHELL: &str = "PowerShell 7 is missing";

/// What Anton runs himself. The scripts come from his main line, not from the change.
pub enum Job<'a> {
    Test { folder: &'a Path, output: &'a Path },
    Build { folder: &'a Path, output: &'a Path },
    SingleInstance { program: &'a Path },
    Rehearsal { folder: &'a Path, output: &'a Path },
    Upgrade { program: &'a Path, profile: &'a Path },
}

pub enum Outcome {
    Passed,
    Failed(String),
    /// Not a verdict: the machine was busy, or Anton is closing.
    Later(String),
}

pub type Runner<'a> = &'a dyn Fn(&Path, Job<'_>) -> Result<Outcome>;

fn say(s: &Store, text: &str) -> Result<()> {
    if s.workspace(assistant::ID)?.is_some() {
        s.post_display_message(assistant::ID, assistant::NAME, USER, text)?;
    }
    Ok(())
}

/// Ends the change and says so in plain words.
fn give_up(s: &Store, c: &mut Change, code: &str, why: &str) -> Result<()> {
    c.note(code, why);
    changes::close(s, c, State::Failed)?;
    let step = match code {
        "attempts" => "Agenterna klarade inte testerna eller granskningen efter flera försök.",
        "build" => "Den nya versionen gick inte att bygga.",
        "single_instance" | "rehearsal" | "upgrade" => "Den nya versionen klarade inte kontrollerna före installation.",
        _ => "Något gick fel.",
    };
    say(s, &format!("Ändringen ”{}” blev inte av. {step} Versionen du kör är orörd.", c.title))
}

/// Return the task to the developer with the reason.
fn send_back(s: &Store, c: &mut Change, team: &str, why: &str) -> Result<()> {
    c.attempts += 1;
    if c.attempts >= ATTEMPTS { return give_up(s, c, "attempts", why); }
    let id = c.task.clone().context("Missing task")?;
    let mut task = s.task(&id)?;
    (task.status, task.assignee) = (TaskStatus::Todo, Some("developer".into()));
    s.update_task(&task)?;
    s.add_comment(&id, "[anton]", why)?;
    c.state = State::Work;
    changes::save(s, c)?;
    changes::tell(s, team, "developer", &format!("Task #{} is not ready.\n{why}\nFix it, commit, and move the task to review again.", task.number))
}

fn state_of(folder: &Path) -> Result<(String, bool)> {
    Ok((source::git(folder, &["rev-parse", "HEAD"])?, source::git(folder, &["status", "--porcelain"])?.is_empty()))
}

/// One step. Returns true when agents of the change must stop now.
pub fn advance(s: &Store, data: &Path, run: Runner<'_>) -> Result<bool> {
    let current = changes::current(s)?;
    if current.as_ref().is_none_or(|c| c.state == State::Approved) { release::sweep(s)?; }
    let Some(mut c) = current else { return Ok(false) };
    if c.state == State::Ready { return behind(s, &mut c).map(|_| false); }
    if c.retry_at > now_ms() || matches!(c.state, State::Installing | State::Undoing | State::Grown) {
        return Ok(false);
    }
    if !changes::approved(s, &c)? {
        // The text is no longer the one the owner said yes to. Ask again.
        c.approval = None;
        c.note("edited", "");
        changes::close(s, &mut c, State::Proposed)?;
        return Ok(true);
    }
    let (main, _) = match source::ready(s) {
        Ok(found) => found,
        Err(e) => return wait(s, &mut c, &e.to_string(), ""),
    };
    let Some(team) = find_team(s)?.filter(|t| Path::new(&t.project_path) == main) else {
        return wait(s, &mut c, "no_team", "");
    };
    // Only an installation or an undo moves the main line. An agent that commits there would
    // otherwise move the point his work is compared with.
    let line = source::git(&main, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let known = s.get_meta(source::LINE);
    if known.as_deref() != Some(line.as_str()) { return ask_about_line(s, &mut c, &main, known.as_deref(), line); }
    if c.line.is_some() {
        c.resume();
        changes::save(s, &mut c)?;
    }
    if !delegation::can_auto_start(s, &team.id)? { return Ok(false); }
    if budget_state(s, &Prefs::load(s)) == Budget::Out { return wait(s, &mut c, "budget", ""); }
    if let Some(folder) = c.folder.clone().filter(|_| matches!(c.state, State::Work | State::Test | State::Review)) {
        let before = (c.used, c.lines);
        c.used = changes::used(s, &team.id, c.started_at)?;
        // What the owner himself added to the main line does not count as this change.
        let base = source::git(&folder, &["merge-base", &line, "HEAD"]).unwrap_or_else(|_| c.base.clone());
        c.lines = guard::lines(&folder, &base, "HEAD").unwrap_or(c.lines);
        if c.too_large() {
            c.state = State::Grown;
            changes::save(s, &mut c)?;
            say(s, &format!("Ändringen ”{}” har blivit större än du godkände. Jag har pausat den och väntar på ditt svar.", c.title))?;
            return Ok(true);
        }
        if before != (c.used, c.lines) { changes::save(s, &mut c)?; }
    }
    match c.state {
        State::Approved => begin(s, &mut c, &team, &main),
        State::Work => work(s, &mut c, &team.id, &line),
        State::Test => test(s, &mut c, &team.id, data, &main, run),
        State::Review => review(s, &mut c, &team.id, &main),
        State::Owner => {
            if c.owner_commit.as_deref() == Some(&c.commit) {
                // Asked before the tests, or after the review.
                let reviewed = c.task.as_deref().is_some_and(|id| s.get_meta(&changes::reviewed_key(id)).as_deref() == Some(&c.commit));
                (c.state, c.note) = (if reviewed { State::Build } else { State::Test }, None);
                changes::save(s, &mut c)?;
            }
            Ok(())
        }
        State::Build => build(s, &mut c, data, &main, run),
        State::Verify => verify(s, &mut c, data, &main, run),
        _ => Ok(()),
    }?;
    Ok(false)
}

/// Stops everything until the owner has said whether the new main line is his.
fn ask_about_line(s: &Store, c: &mut Change, main: &Path, known: Option<&str>, line: String) -> Result<bool> {
    if c.state == State::Owner && c.line.as_ref() == Some(&line) { return Ok(false); }
    let known = known.unwrap_or(&c.base).to_owned();
    c.guarded = if known.is_empty() { vec![] } else { guard::scan(main, &known, &line).unwrap_or_else(|e| vec![format!("{e:#}")]) };
    let commits = source::git(main, &["log", "-n", "30", "--format=%h %an: %s", &format!("{known}..{line}")]).unwrap_or_default();
    c.note("line_moved", commits);
    (c.state, c.line) = (State::Owner, Some(line));
    changes::save(s, c)?;
    say(s, &format!("Min källkod har ändrats utanför en godkänd ändring. ”{}” väntar på att du svarar i Inställningar.", c.title))?;
    Ok(true)
}

/// An update that lacks code from the running version would take it away. Says why it waits.
fn behind(s: &Store, c: &mut Change) -> Result<()> {
    let why = release::behind(s, &c.commit);
    if c.note == why { return Ok(()); }
    c.note = why;
    c.detail.clear();
    changes::save(s, c)
}

/// Nothing is lost while the change waits for something outside it.
fn wait(s: &Store, c: &mut Change, code: &str, why: &str) -> Result<bool> {
    if c.note.as_deref() != Some(code) || c.detail != why {
        c.note(code, why);
        changes::save(s, c)?;
    }
    Ok(false)
}

fn later(s: &Store, c: &mut Change, why: &str) -> Result<()> {
    // Closed or stopped. The step starts over next time.
    if why == STOPPED { return Ok(()); }
    c.note(if why == NO_SHELL { "no_shell" } else { "busy" }, why);
    c.retry_at = now_ms() + RETRY;
    changes::save(s, c)
}

fn begin(s: &Store, c: &mut Change, team: &crate::model::Team, main: &Path) -> Result<()> {
    let reviewed = crate::adaptive::managed(&s.lead(&team.id)?.prompt)
        && s.member_by_name(&team.id, "developer")?.is_some()
        && s.member_by_name(&team.id, "reviewer")?.is_some_and(|m| !m.is_lead);
    if !reviewed { return wait(s, c, "no_reviewer", "").map(|_| ()); }
    if s.members(&team.id)?.iter().any(|m| s.runtime(&m.id).status.is_busy()) { return Ok(()); }
    let line = source::git(main, &["rev-parse", "HEAD"])?;
    if let Some(why) = release::behind(s, &line) { return wait(s, c, &why, "").map(|_| ()); }
    match source::branch_off(main, &format!("change-{}-{}", c.id, c.run)) {
        Ok((folder, branch, base)) => (c.folder, c.branch, c.base) = (Some(folder), branch, base),
        Err(e) => {
            let text = e.to_string();
            let known = matches!(text.as_str(), "source_dirty" | "checkout_used");
            return wait(s, c, if known { &text } else { "checkout" }, if known { "" } else { &text }).map(|_| ());
        }
    }
    c.note = None;
    changes::open_work(s, c, team)
}

fn work(s: &Store, c: &mut Change, team: &str, line: &str) -> Result<()> {
    let task = s.task(c.task.as_deref().context("Missing task")?)?;
    if !matches!(task.status, TaskStatus::Review | TaskStatus::Done) {
        return Ok(());
    }
    let folder = c.folder.clone().context("Missing checkout")?;
    let (head, clean) = state_of(&folder)?;
    if source::git(&folder, &["symbolic-ref", "--short", "HEAD"]).ok().as_deref() != Some(&c.branch) {
        return send_back(s, c, team, &format!("Switch back to the branch {} and put the work there.", c.branch));
    }
    if !clean { return send_back(s, c, team, "There are changes that are not committed."); }
    if head == c.base { return send_back(s, c, team, "The branch has no commits yet."); }
    if !source::contains(&folder, &head, line) || !source::contains(&folder, &head, &c.base) {
        return send_back(s, c, team, &format!("The main line has moved. Merge {line} into the branch and resolve conflicts."));
    }
    // The first base stays, so the check sees everything since the owner's approval.
    (c.commit, c.state, c.note) = (head, State::Test, None);
    changes::save(s, c)
}

fn output(main: &Path) -> Result<PathBuf> {
    super::release_dir(main).parent().map(Path::to_owned).context("Missing build folder")
}

fn log_file(data: &Path, c: &Change, step: &str) -> Result<PathBuf> {
    let dir = data.join("self").join("logs");
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join(format!("change-{}-{}-{step}.log", c.id, c.run)))
}

/// The agents' folder still holds the revision that they handed in, as far as Git can tell. What
/// is tested, scanned and built is always a copy of that revision, never the folder.
fn unchanged(c: &Change) -> Result<bool> {
    Ok(state_of(c.folder.as_deref().context("Missing checkout")?)? == (c.commit.clone(), true))
}

fn copy(c: &Change, main: &Path) -> Result<PathBuf> {
    source::copy(main, &format!("check-{}-{}", c.id, c.run), &c.commit)
}

fn test(s: &Store, c: &mut Change, team: &str, data: &Path, main: &Path, run: Runner<'_>) -> Result<()> {
    let folder = c.folder.clone().context("Missing checkout")?;
    let id = c.task.clone().context("Missing task")?;
    if returned(s, c, &id)? { return Ok(()); }
    if !unchanged(c)? { return send_back(s, c, team, "The checkout changed before the tests ran."); }
    let source = copy(c, main)?;
    // The tests run before anybody has read them. One that can reach something waits for the owner.
    let reaching = guard::reaching_tests(&source, &c.base, &c.commit)?;
    if !reaching.is_empty() && c.owner_commit.as_deref() != Some(&c.commit) {
        // One yes covers the whole revision, so he sees every file that needs him.
        let all: std::collections::BTreeSet<_> = reaching.into_iter().chain(guard::scan(&source, &c.base, &c.commit)?).collect();
        (c.guarded, c.state) = (all.into_iter().collect(), State::Owner);
        c.note("test_reaches", "");
        changes::save(s, c)?;
        return say(s, &format!("Ändringen ”{}” har ett nytt test som kan göra mer än att jämföra värden. Jag har inte kört det. Granska det i Inställningar.", c.title));
    }
    let log = log_file(data, c, "test")?;
    match run(&log, Job::Test { folder: &source, output: &output(main)? })? {
        Outcome::Later(why) => later(s, c, &why),
        Outcome::Failed(why) => send_back(s, c, team, &format!("The full test suite failed.\n{why}")),
        Outcome::Passed => {
            if returned(s, c, &id)? { return Ok(()); }
            let task = s.task(&id)?;
            if task.status != TaskStatus::Review { s.set_task_status(&task.id, TaskStatus::Review)?; }
            review_proof::accept(s, &task.id, &c.commit, &c.branch, &log)?;
            (c.state, c.note) = (State::Review, None);
            changes::save(s, c)?;
            changes::tell(s, team, "reviewer", &format!(
                "Review task #{} independently. The checkout is {} at {}. All tests passed on that revision.\n\
Compare `git diff {}..{}` with the approved text in the task. Return it if it does more or less than the text, weakens a check or a test, or lacks a test that fails without the change.\n\
To approve, comment `TEST PASS: <what you checked> on {}` and set the task to done. Do not edit or commit.",
                task.number, folder.display(), c.commit, c.base, c.commit, c.commit))
        }
    }
}

/// The reviewer returned the task while its tests waited or ran. The next step reads that answer.
fn returned(s: &Store, c: &mut Change, task: &str) -> Result<bool> {
    let returned = !matches!(s.task(task)?.status, TaskStatus::Review | TaskStatus::Done);
    if returned {
        c.state = State::Review;
        changes::save(s, c)?;
    }
    Ok(returned)
}

fn review(s: &Store, c: &mut Change, team: &str, main: &Path) -> Result<()> {
    let id = c.task.clone().context("Missing task")?;
    let task = s.task(&id)?;
    match task.status {
        TaskStatus::Review if review_proof::accepted(s, &id, &c.commit)? => return Ok(()),
        // The reviewer was moved or the task edited, so the new round needs tests of its own.
        TaskStatus::Review => {
            c.state = State::Test;
            return changes::save(s, c);
        }
        TaskStatus::Done => {}
        // The reviewer already told the developer what to fix.
        _ => {
            c.attempts += 1;
            if c.attempts >= ATTEMPTS { return give_up(s, c, "attempts", "The reviewer returned the work."); }
            c.state = State::Work;
            return changes::save(s, c);
        }
    }
    if !unchanged(c)? { return send_back(s, c, team, "The checkout changed after the tests. Test and review the new revision."); }
    if s.get_meta(&changes::reviewed_key(&id)).as_deref() != Some(&c.commit) {
        // Moved to done on the board. The reviewer has not approved this revision.
        c.state = State::Test;
        s.set_task_status(&id, TaskStatus::Review)?;
        return changes::save(s, c);
    }
    c.guarded = guard::scan(&copy(c, main)?, &c.base, &c.commit)?;
    let ask = !c.guarded.is_empty() && c.owner_commit.as_deref() != Some(&c.commit);
    c.state = if ask { State::Owner } else { State::Build };
    changes::save(s, c)?;
    if ask {
        say(s, &format!("Ändringen ”{}” rör delar som skyddar dig eller mina egna tester. Den väntar på att du granskar den i Inställningar.", c.title))?;
    }
    Ok(())
}

fn build(s: &Store, c: &mut Change, data: &Path, main: &Path, run: Runner<'_>) -> Result<()> {
    let folder = copy(c, main)?;
    let out = output(main)?;
    let built = out.join("release");
    // An older program must never pass for the new one.
    for name in super::PROGRAMS { let _ = std::fs::remove_file(built.join(name)); }
    match run(&log_file(data, c, "build")?, Job::Build { folder: &folder, output: &out })? {
        Outcome::Later(why) => return later(s, c, &why),
        Outcome::Failed(why) => return give_up(s, c, "build", &why),
        Outcome::Passed => {}
    }
    let staged = release::stage(&built, &release::folder(data, c, "release"), &c.commit);
    match staged {
        Ok(pair) => (c.release, c.state, c.note) = (Some(pair), State::Verify, None),
        Err(e) => return give_up(s, c, "build", &format!("{e:#}")),
    }
    changes::save(s, c)
}

fn verify(s: &Store, c: &mut Change, data: &Path, main: &Path, run: Runner<'_>) -> Result<()> {
    let pair = c.release.clone().context("Missing release")?;
    if let Err(e) = release::intact(&pair) { return give_up(s, c, "build", &format!("{e:#}")); }
    let folder = copy(c, main)?;
    let out = output(main)?;
    let program = pair.folder.join(super::PROGRAMS[0]);
    let work = data.join("self");
    let copy = tempfile::Builder::new().prefix("upgrade-").tempdir_in(&work)?;
    let before = release::copy_profile(s, &copy.path().join("jarvis.db"))?;
    for (code, job) in [
        ("single_instance", Job::SingleInstance { program: &program }),
        ("rehearsal", Job::Rehearsal { folder: &folder, output: &out }),
        ("upgrade", Job::Upgrade { program: &program, profile: copy.path() }),
    ] {
        match run(&log_file(data, c, code)?, job)? {
            Outcome::Later(why) => return later(s, c, &why),
            Outcome::Failed(why) => return give_up(s, c, code, &why),
            Outcome::Passed => {}
        }
    }
    if let Err(e) = release::kept(&copy.path().join("jarvis.db"), &before) {
        return give_up(s, c, "upgrade", &format!("{e:#}"));
    }
    release::intact(&pair)?;
    (c.state, c.note) = (State::Ready, release::behind(s, &c.commit));
    changes::save(s, c)?;
    source::discard(&folder)?;
    if let Some(theirs) = &c.folder { source::clean(main, theirs); }
    say(s, &format!("Den nya versionen med ”{}” är byggd, testad och granskad. Du kan installera den när du vill.", c.title))
}

/// The real tools with the scripts of the approved main line. The folder itself can hold an edit
/// that nobody has seen, so they come from a copy of that revision.
pub fn approved_tools<'a>(s: &'a Store, main: &'a Path, alive: &'a dyn Fn() -> bool) -> impl Fn(&Path, Job<'_>) -> Result<Outcome> + 'a {
    move |log, job| {
        let line = s.get_meta(source::LINE).context("Missing main line")?;
        let approved = source::copy(main, TOOLS, &line)?;
        let result = tools(&approved, alive)(log, job);
        let _ = source::discard(&approved);
        result
    }
}

/// The real tools. `alive` turns false when Anton closes or the owner stops the change.
pub fn tools<'a>(main: &'a Path, alive: &'a dyn Fn() -> bool) -> impl Fn(&Path, Job<'_>) -> Result<Outcome> + 'a {
    tools_in("pwsh", main, alive)
}

pub(super) fn tools_in<'a>(shell: &'a str, main: &'a Path, alive: &'a dyn Fn() -> bool) -> impl Fn(&Path, Job<'_>) -> Result<Outcome> + 'a {
    move |log, job| {
        use std::process::{Command, Stdio};
        let text = |p: &Path| p.to_string_lossy().into_owned();
        // Write it fresh each time. It belongs to the running program, not to the change.
        let script = log.with_file_name("step.ps1");
        std::fs::write(&script, format!("\u{feff}{}", include_str!("step.ps1")))?;
        let mut c = Command::new(shell);
        c.args(["-NoProfile", "-NonInteractive", "-File"]).arg(&script);
        let (step, folder, target) = match &job {
            Job::Test { folder, output } => ("test", text(folder), text(output)),
            Job::Build { folder, output } => ("build", text(folder), text(output)),
            Job::Rehearsal { folder, output } => ("rehearsal", text(folder), text(output)),
            Job::SingleInstance { program } => ("single", text(program), String::new()),
            Job::Upgrade { program, profile } => {
                if !release::can_check(program) {
                    return Ok(Outcome::Failed("The new version cannot check a profile.".into()));
                }
                ("upgrade", text(program), text(profile))
            }
        };
        c.args(["-Main", &text(main), "-Step", step, "-Target", &folder]);
        if !target.is_empty() { c.args(["-Output", &target]); }
        crate::providers::hide_window(&mut c);
        let file = std::fs::File::create(log)?;
        c.stdin(Stdio::null()).stdout(file.try_clone()?).stderr(file);
        let stopped = std::cell::Cell::new(false);
        let status = crate::lab::guarded_status(&mut c, &|| {
            if !alive() { stopped.set(true); anyhow::bail!(STOPPED); }
            Ok(())
        }, log, &crate::lab::STEP_LIMIT);
        if stopped.get() { return Ok(Outcome::Later(STOPPED.into())); }
        if status.as_ref().err().and_then(|e| e.downcast_ref::<std::io::Error>()).is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            return Ok(Outcome::Later(NO_SHELL.into()));
        }
        // The step ran and hung. The log ends with the reason.
        let hung = status.as_ref().is_err_and(|e| e.downcast_ref::<std::io::Error>().is_none());
        let output = String::from_utf8_lossy(&std::fs::read(log)?).into_owned();
        let tail = output.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        if hung { return Ok(Outcome::Failed(tail)); }
        Ok(match status?.code() {
            Some(0) => Outcome::Passed,
            // The step script uses this code when the guard or the machine refused to start.
            Some(75) => Outcome::Later(tail),
            _ => Outcome::Failed(tail),
        })
    }
}
