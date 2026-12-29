//! Resume only the teams and interrupted turns belonging to this update.
use super::*;

const BUSY: &str = "The profile is busy. Retry the update once writes finish.";
pub(super) const UNCONFIRMED_NOTE: &str = "Anton restarted during an update and cut off your turn. The running version could not be confirmed. Carry on where you were; do not build or release the update again.";

#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct Checkpoint {
    teams: Vec<String>,
    busy: Vec<(String, String)>,
    // Older versions only saved the two lists. Assign their operation on first recovery.
    operation: Option<String>,
    updated: Option<bool>,
    /// Commit stamped into the build being installed. None if it has no stamp.
    expected_build: Option<String>,
}

fn read(store: &Store) -> Result<Option<String>> {
    Ok(store.conn().query_row(
        "SELECT (SELECT value FROM meta WHERE key=?1)", [RELAUNCH_KEY], |row| row.get(0),
    )?)
}

fn pending(store: &Store) -> Result<Option<(String, Checkpoint)>> {
    let Some(raw) = read(store)? else { return Ok(None) };
    if raw.trim() == "{}" { return Ok(None); }
    let checkpoint: Checkpoint = serde_json::from_str(&raw).context("Invalid update checkpoint")?;
    anyhow::ensure!(checkpoint.busy.iter().all(|(team, _)| checkpoint.teams.contains(team)),
        "A pending update has turns without a team");
    Ok((!checkpoint.teams.is_empty()).then_some((raw, checkpoint)))
}

pub(super) fn check_current(store: &Store, expected: &str) -> Result<()> {
    anyhow::ensure!(read(store)?.as_deref() == Some(expected),
        "The update checkpoint changed during recovery. The newer request was preserved.");
    Ok(())
}

// Called only inside an IMMEDIATE transaction, including send_system_with.
fn acknowledge(store: &Store, expected: &str, next: &str) -> Result<()> {
    check_current(store, expected)?;
    store.set_meta(RELAUNCH_KEY, next)
}

fn can_send_resume(store: &Store, team: &str, member: &str) -> Result<bool> {
    let Some(agent) = store.member_by_name(team, member)? else { return Ok(false) };
    // A speculative resume note would supersede the owner's retry of a turn
    // that may already have acted before the update interrupted it.
    let waiting = store.pending_inbox(&agent.id)?;
    let goes_on = store.held_inputs(&agent.id)?.iter().all(|id| waiting.iter().any(|m| m.id == *id));
    Ok(crate::control::state(store, &agent.id)? != "retired" && goes_on)
}

/// The update tells this member to carry on, so its turn is not lost.
pub(super) fn goes_on(store: &Store, m: &Member) -> bool {
    matches!(pending(store), Ok(Some((_, update)))
        if update.busy.iter().any(|(team, name)| *team == m.team_id && *name == m.name))
}

impl Checkpoint {
    /// The swap script restores the old build after a crash, and both builds
    /// start the same way. Only the running revision proves the update.
    fn note(&self, store: &Store) -> Result<&'static str> {
        if !self.updated.context("Missing update outcome")? {
            return Ok(relaunch_note(false));
        }
        let confirmed = self.expected_build.as_deref().is_some_and(|expected| {
            expected.len() >= 40 && crate::status::running_release_commit(store)
                .is_some_and(|running| running.eq_ignore_ascii_case(expected))
        });
        Ok(if confirmed { relaunch_note(true) } else { UNCONFIRMED_NOTE })
    }

    fn absorb(&mut self, left: Checkpoint) {
        self.teams.extend(left.teams);
        self.busy.extend(left.busy);
        let mut seen = HashSet::new();
        self.teams.retain(|team| seen.insert(team.clone()));
        let mut seen = HashSet::new();
        self.busy.retain(|turn| seen.insert(turn.clone()));
    }

    fn encode(&self) -> Result<String> {
        if self.teams.is_empty() { return Ok("{}".into()); }
        Ok(serde_json::to_string(self)?)
    }

    fn advance(
        &mut self, store: &mut Store, raw: &mut String, team: &str, member: Option<&str>, deliver: bool,
    ) -> Result<()> {
        let mut next = self.clone();
        next.busy.retain(|(id, name)| id != team || member.is_some_and(|target| target != name));
        if !next.busy.iter().any(|(id, _)| id == team) {
            next.teams.retain(|id| id != team);
        }
        let encoded = next.encode()?;
        if let Some(name) = member.filter(|_| deliver) {
            let note = self.note(store)?;
            store.send_system_with(team, name, note, |s| {
                anyhow::ensure!(crate::delegation::can_auto_start(s, team)?, "Team stopped during recovery");
                anyhow::ensure!(can_send_resume(s, team, name)?, "Turn changed during recovery");
                acknowledge(s, raw, &encoded)
            })?;
        } else {
            store.try_write_now(|| acknowledge(store, raw, &encoded))?.context(BUSY)?;
        }
        *raw = encoded;
        *self = next;
        Ok(())
    }
}

/// A new checkout may take ten minutes, see `git_text`, and then the other start is over.
const OTHER_START: Duration = Duration::from_secs(11 * 60);

/// These teams belong to an update that takes them back. When an update does not come, the next
/// worker can begin before the one before it has ended, often with the same teams.
struct Relaunching<'a>(&'a Supervisor, Vec<String>);

impl<'a> Relaunching<'a> {
    fn new(sup: &'a Supervisor, teams: Vec<String>) -> Self {
        let mut inner = sup.inner.lock().unwrap();
        for team in &teams {
            *inner.relaunching.entry(team.clone()).or_default() += 1;
        }
        drop(inner);
        Self(sup, teams)
    }
}

impl Drop for Relaunching<'_> {
    fn drop(&mut self) {
        let mut inner = self.0.inner.lock().unwrap();
        for team in &self.1 {
            if let Some(workers) = inner.relaunching.get_mut(team) { *workers -= 1; }
        }
        inner.relaunching.retain(|_, workers| *workers > 0);
    }
}

#[test]
fn a_worker_that_ends_leaves_the_teams_of_the_next_one_alone() {
    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let held = |team: &str| sup.inner.lock().unwrap().relaunching.contains_key(team);
    let old = Relaunching::new(&sup, vec!["both".into(), "old".into()]);
    let new = Relaunching::new(&sup, vec!["both".into(), "new".into()]);
    drop(old);
    assert!(held("both") && held("new") && !held("old"));
    drop(new);
    assert!(sup.inner.lock().unwrap().relaunching.is_empty());
}

/// Something that did not start again by itself.
#[derive(Debug)]
pub struct Problem {
    /// The team the owner can start now that the cause is known.
    pub team: Option<String>,
    pub text: String,
}

impl Supervisor {
    /// While on, messages wait in the inbox instead of starting new work.
    pub fn set_draining(&self, on: bool) {
        self.inner.lock().unwrap().draining = on;
    }

    pub fn is_draining(&self) -> bool {
        self.inner.lock().unwrap().draining
    }

    /// Before the agents are stopped for an update, and off again if the update does not come.
    /// While on, no start and no turn begins, and a start that is under way ends without its
    /// agents. Otherwise it would work in a profile that has been copied already.
    pub fn hold_starts(&self, on: bool) {
        self.inner.lock().unwrap().held = on;
    }

    /// Nothing can start, because Anton closes, changes version or has not recovered yet.
    pub fn starts_held(&self) -> bool {
        self.inner.lock().unwrap().starts_held()
    }

    /// Do not interrupt a single turn until its restart plan is durable. While another program
    /// writes this fails as busy after a click's wait, and nothing has been stopped.
    pub fn stop_all_for_update(&self, expected_build: Option<String>) -> Result<()> {
        let mut store = self.store()?;
        let teams = self.launched_teams();
        let mut busy = Vec::new();
        for id in &teams {
            for member in store.members(id)? {
                if self.is_running(&member.id) {
                    busy.push((id.clone(), member.name));
                }
            }
        }
        let checkpoint = Checkpoint { teams, busy, operation: Some(new_id()), updated: None, expected_build };
        let limit = store.wait_at_most(Some(crate::store::CLICK_WAIT));
        store.write(|| {
            let mut next = checkpoint.clone();
            // What the last update could not take back comes along. It must never stop the next one.
            match pending(&store) {
                Ok(Some((_, left))) => next.absorb(left),
                Ok(None) => {}
                Err(e) => eprintln!("Dropped an unreadable update checkpoint: {e:#}"),
            }
            store.set_meta(RELAUNCH_KEY, &next.encode()?)
        })?;
        store.wait_at_most(limit);
        // The copy never blocks the update. A failure is kept and shown to the owner.
        if let Err(e) = crate::profile_backup::daily::before_update(&store) {
            eprintln!("Could not back up before the update: {e:#}");
        }
        self.stop_all();
        Ok(())
    }

    /// An unsuccessful swap resumes here too. A later retry must keep its original outcome.
    pub fn relaunch_after_update(&self, updated: bool) -> Vec<Problem> {
        let mut problems = Vec::new();
        if let Err(error) = self.resume_checkpoint(updated, &mut problems) {
            problems.push(Problem { team: None, text: format!("{error:#}") });
        }
        problems
    }

    fn resume_checkpoint(&self, updated: bool, problems: &mut Vec<Problem>) -> Result<()> {
        let mut store = self.store()?;
        let Some((mut raw, mut checkpoint)) = pending(&store)? else { return Ok(()) };
        // It can be the plan of the update that has just begun.
        if self.starts_held() { return Ok(()); }
        let _relaunching = Relaunching::new(self, checkpoint.teams.clone());
        if checkpoint.updated.is_none() || checkpoint.operation.is_none() {
            checkpoint.updated.get_or_insert(updated);
            checkpoint.operation.get_or_insert_with(new_id);
            let encoded = checkpoint.encode()?;
            store.try_write_now(|| acknowledge(&store, &raw, &encoded))?.context(BUSY)?;
            raw = encoded;
        }
        let mut failed = Vec::new();
        // Never hold the database writer across provider discovery or a launch.
        for team in checkpoint.teams.clone() {
            check_current(&store, &raw)?;
            if store.workspace(&team)?.is_none() || !crate::delegation::can_auto_start(&store, &team)? {
                checkpoint.advance(&mut store, &mut raw, &team, None, false)?;
                continue;
            }
            if !self.is_launched(&team) {
                let since = Instant::now();
                let started = loop {
                    match self.launch_checked(&team, LaunchOptions::default(), LaunchIntent::Update(&raw), None) {
                        // The owner starts or stops it at this moment, and that is what counts.
                        Err(e) if e.to_string() == IN_TRANSITION && !self.starts_held() && since.elapsed() < OTHER_START => std::thread::sleep(Duration::from_millis(50)),
                        result => break result,
                    }
                };
                // Anton closes, and that says nothing about the team. The next start goes on from here.
                if self.starts_held() { return Ok(()); }
                if let Err(error) = started {
                    check_current(&store, &raw)?;
                    if workspace::in_use(&error) {
                        store.set_meta(&crate::delegation::start_key(&team), &team)?;
                    } else {
                        let name = store.team(&team)?.name;
                        // Tried once. The interrupted agents find their note when the team starts.
                        let chat = crate::threads::origin_of_team(&store, &team)?;
                        let _ = store.post_display_message(&chat, crate::assistant::NAME, USER,
                            &format!("Jag kunde inte starta {name} efter uppdateringen. Avbrutet arbete ligger kvar och fortsätter när teamet startas. {error:#}"));
                        problems.push(Problem { team: Some(team.clone()), text: format!("{name}: {error:#}") });
                    }
                    failed.push(team.clone());
                }
            }
            check_current(&store, &raw)?;
            let recipients: Vec<_> = checkpoint.busy.iter()
                .filter(|(id, _)| *id == team).map(|(_, name)| name.clone()).collect();
            let launched = self.is_launched(&team);
            if self.starts_held() { return Ok(()); }
            if recipients.is_empty() || !launched && !failed.contains(&team) {
                checkpoint.advance(&mut store, &mut raw, &team, None, false)?;
                continue;
            }
            for member in recipients {
                let deliver = can_send_resume(&store, &team, &member)?;
                if let Err(error) = checkpoint.advance(&mut store, &mut raw, &team, Some(&member), deliver) {
                    check_current(&store, &raw)?;
                    problems.push(Problem { team: None, text: format!("{member}: {error:#}") });
                }
            }
        }
        Ok(())
    }
}
