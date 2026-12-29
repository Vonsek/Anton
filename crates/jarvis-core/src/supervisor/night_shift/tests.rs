use super::*;
use crate::quota::{self, AccountQuota, QuotaWindow};

struct Night {
    _dir: tempfile::TempDir,
    sup: Supervisor,
    s: Store,
    project: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(args)
        .current_dir(dir).output().unwrap().status.success();
    assert!(ok, "git {args:?}");
}

/// The owner has said good night, and the service has 80 % of the week left.
fn night() -> Night {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("shop");
    std::fs::create_dir(&project).unwrap();
    git(&project, &["init", "-q"]);
    std::fs::write(project.join("a.txt"), "a").unwrap();
    git(&project, &["add", "."]);
    git(&project, &["commit", "-qm", "first"]);
    let db = dir.path().join("jarvis.db");
    let mut s = Store::open(&db).unwrap();
    crate::assistant::ensure(&mut s, dir.path()).unwrap();
    let sup = Supervisor::new(db, dir.path().into(), "fixture".into(), Arc::new(|_| None));
    sup.inner.lock().unwrap().launched.insert(crate::assistant::ID.into());
    night::begin(&s, now_ms()).unwrap();
    let night = Night { _dir: dir, sup, s, project };
    night.week(80);
    night
}

impl Night {
    fn week(&self, left: u8) {
        for p in [Provider::Claude, Provider::Codex] {
            quota::save(&self.s, &AccountQuota { provider: p, account_id: None, plan: Some("Max".into()), note: None, checked_at_ms: now_ms(),
                windows: vec![QuotaWindow { label: "Veckogräns".into(), remaining_pct: Some(if p == Provider::Claude { left } else { 80 }),
                    resets_at_ms: Some(now_ms() + 86_400_000), status: "allowed".into() }] });
        }
    }

    fn add(&self, text: &str) -> String {
        night::add(&self.s, text, &self.project.display().to_string(), now_ms()).unwrap()
    }

    /// One pass on a computer that is idle.
    fn pass(&mut self) {
        self.pass_at(now_ms());
    }

    fn pass_at(&mut self, now: i64) {
        let jobs = night::queue(&self.s).unwrap();
        match jobs.first() {
            Some(job) if job.state == State::Running => self.sup.follow_night_job(&self.s, job, now).unwrap(),
            _ => {
                let plan = Plan::load(&self.s);
                self.sup.next_night_job(&mut self.s, &jobs, &plan, now).unwrap()
            }
        }
    }

    fn job(&self, id: &str) -> Job {
        night::job(&self.s, id).unwrap().unwrap()
    }

    fn anton(&self, id: &str) -> Member {
        self.s.member_by_name(self.job(id).thread.as_deref().unwrap(), NAME).unwrap().unwrap()
    }

    fn status(&self, id: &str, status: RunStatus) {
        self.s.update_runtime(&self.anton(id).id, |rt| rt.status = status).unwrap();
    }

    /// The turn takes up its messages and starts to work.
    fn works(&self, id: &str) {
        self.s.conn().execute("UPDATE inbox SET delivered_at=1 WHERE member_id=?1", [self.anton(id).id]).unwrap();
        self.status(id, RunStatus::Working);
    }

    fn answers(&self, id: &str, text: &str) {
        self.s.post_display_message(self.job(id).thread.as_deref().unwrap(), NAME, USER, text).unwrap();
        self.status(id, RunStatus::Idle);
    }
}

#[test]
fn jobs_run_one_at_a_time_in_threads_with_their_own_checkout() {
    let mut n = night();
    let (first, second) = (n.add("Laga knappen"), n.add("Städa"));
    n.pass();
    assert_eq!((n.job(&first).state, n.job(&second).state), (State::Running, State::Waiting));
    let me = n.anton(&first);
    assert!(me.worktree, "the job would write in the project's own folder");
    let chat = me.team_id.clone();
    assert!(night::unattended(&n.s, &chat));
    let brief = &n.s.pending_inbox(&me.id).unwrap()[0];
    assert!(brief.from == REQUEST && brief.text.contains("Laga knappen"));
    assert!(!owner_job::covers(&n.s, &me, std::slice::from_ref(brief)).unwrap(), "a night job may not use what is saved for the owner");
    n.works(&first);
    n.pass();
    assert_eq!(n.job(&first).state, State::Running);
    n.answers(&first, "Knappen är lagad.\n\nDetaljer.");
    n.pass();
    assert_eq!((n.job(&first).state, n.job(&first).said.as_str()), (State::Done, "Knappen är lagad."));
    assert!(!night::unattended(&n.s, &chat));
    n.pass();
    assert_eq!(n.job(&second).state, State::Running);
}

#[test]
fn the_owners_limit_stops_the_work_until_the_next_night() {
    let mut n = night();
    Plan { limit: 5, ..Plan::load(&n.s) }.save(&n.s).unwrap();
    let (first, second) = (n.add("Stort jobb"), n.add("Nästa"));
    n.pass();
    n.works(&first);
    n.week(76);
    n.pass();
    assert_eq!(n.job(&first).state, State::Running);
    n.week(75);
    n.pass();
    let job = n.job(&first);
    assert_eq!((job.state, job.said.as_str(), job.used), (State::Paused, OVER, 5.));
    assert_eq!(n.s.runtime(&n.anton(&first).id).status, RunStatus::Paused);
    n.pass();
    assert_eq!((n.job(&first).state, n.job(&second).state), (State::Paused, State::Waiting), "something started after the limit");
    // The next night it goes on in the same conversation.
    let (chat, tomorrow) = (job.thread, now_ms() + 86_400_000);
    n.pass_at(tomorrow);
    assert_eq!((n.job(&first).state, n.job(&first).thread), (State::Running, chat));
    assert!(n.s.pending_inbox(&n.anton(&first).id).unwrap().iter().any(|m| m.text == night::GO_ON));
}

#[test]
fn a_whole_chat_stop_after_a_night_pause_cannot_restart_the_brief_elsewhere() -> Result<()> {
    let mut n = night();
    Plan { limit: 5, ..Plan::load(&n.s) }.save(&n.s)?;
    let id = n.add("Behåll stoppet");
    n.pass();
    n.works(&id);
    n.week(75);
    n.pass();
    let paused = n.job(&id);
    assert_eq!((paused.state, paused.said.as_str()), (State::Paused, OVER));
    let chat = paused.thread.unwrap();
    let me = n.anton(&id);
    n.sup.stop(&chat)?;
    assert!(crate::delegation::is_owner_stopped(&n.s, &chat));
    let threads = crate::threads::list(&n.s)?.len();

    n.pass_at(now_ms() + 86_400_000);
    let job = n.job(&id);
    assert_eq!((job.state, job.said.as_str()), (State::Failed, STOPPED));
    assert_eq!((job.thread, job.tries), (Some(chat.clone()), 1));
    assert_eq!(crate::threads::list(&n.s)?.len(), threads, "a stopped brief was copied to a new chat");
    assert!(crate::delegation::is_owner_stopped(&n.s, &chat));
    assert!(n.s.pending_inbox(&me.id)?.is_empty());
    Ok(())
}

#[test]
fn a_member_stop_after_a_night_pause_cannot_be_undone_by_the_scheduler() -> Result<()> {
    let (mut n, id, me) = quota_paused_job()?;
    n.sup.inner.lock().unwrap().launched.insert(me.team_id.clone());
    n.sup.owner_stop(&me.id)?;
    assert_eq!(n.s.runtime(&me.id).activity, recover::STOPPED);
    check_owner_decision(&mut n, &id, &me)?;
    assert_eq!(n.s.runtime(&me.id).activity, recover::STOPPED);
    Ok(())
}

#[test]
fn a_late_night_pause_cannot_replace_the_owners_stop() -> Result<()> {
    let mut n = night();
    let id = night::add(&n.s, "Behåll mitt stopp", "", now_ms())?;
    n.pass();
    let me = n.anton(&id);
    n.s.set_meta(&crate::delegation::start_key(&me.team_id), "")?;
    n.works(&id);
    let brief = n.s.messages(&me.team_id, 1)?.pop().unwrap();
    assert_eq!(brief.from, REQUEST);

    // The scheduler already saw a busy turn. The owner's Stop commits
    // before the two writes in follow_night_job's hold closure.
    n.sup.owner_stop(&me.id)?;
    assert!(recover::is_before_stop(&n.s, &me, &brief.id)?);
    n.sup.interrupt_with_reason(&me.id, NIGHT_PAUSE, false)?;
    night::ended(&n.s, &id, State::Paused, OVER, now_ms())?;
    check_owner_decision(&mut n, &id, &me)?;
    assert!(recover::is_before_stop(&n.s, &me, &brief.id)?);
    Ok(())
}

#[test]
fn an_archived_night_job_is_not_reopened_after_a_quota_pause() -> Result<()> {
    let (mut n, id, me) = quota_paused_job()?;
    // The UI can archive a conversation that is no longer launched without another stop.
    assert!(!n.sup.is_launched(&me.team_id));
    crate::threads::set_archived(&n.s, &me.team_id, true)?;
    check_owner_decision(&mut n, &id, &me)?;
    assert!(crate::threads::archived(&n.s, &me.team_id));
    assert!(!n.sup.is_launched(&me.team_id));
    Ok(())
}

fn quota_paused_job() -> Result<(Night, String, Member)> {
    let mut n = night();
    n.sup.resolver = Arc::new(|_| Some(CliCommand::plain("fake-cli")));
    Plan { limit: 5, ..Plan::load(&n.s) }.save(&n.s)?;
    let id = n.add("Behåll mitt val");
    n.pass();
    let me = n.anton(&id);
    // As in a claimed launch, the start request has been consumed by the first turn.
    n.s.set_meta(&crate::delegation::start_key(&me.team_id), "")?;
    n.works(&id);
    n.week(75);
    n.pass();
    assert_eq!((n.job(&id).state, n.job(&id).said.as_str()), (State::Paused, OVER));
    Ok((n, id, me))
}

fn check_owner_decision(n: &mut Night, id: &str, me: &Member) -> Result<()> {
    let threads = crate::threads::list(&n.s)?.len();
    n.pass_at(now_ms() + 86_400_000);
    let job = n.job(id);
    assert_eq!((job.state, job.said.as_str()), (State::Failed, STOPPED));
    assert_eq!((job.thread.as_ref(), job.tries), (Some(&me.team_id), 1));
    assert_eq!(crate::threads::list(&n.s)?.len(), threads);
    assert!(n.s.pending_inbox(&me.id)?.is_empty());
    assert!(!crate::delegation::requested_starts(&n.s)?.contains(&me.team_id));
    Ok(())
}

#[test]
fn an_unread_night_brief_stays_alone_in_the_inbox_after_dawn() -> Result<()> {
    use chrono::{Local, TimeZone};

    let mut n = night();
    let at = |day, hour| Local.with_ymd_and_hms(2026, 3, day, hour, 0, 0).unwrap().timestamp_millis();
    Plan { limit: 5, open_until: 0 }.save(&n.s)?;
    let id = night::add(&n.s, "Granska tidtabellen", "", at(2, 22))?;
    n.pass_at(at(2, 23));
    let me = n.anton(&id);
    let brief = n.s.pending_inbox(&me.id)?;
    assert_eq!(brief.len(), 1);
    assert!(brief[0].from == REQUEST && brief[0].text.contains("Granska tidtabellen"));

    // The conversation has been requested, but no turn has read the brief yet.
    for day in [3, 4] {
        n.sup.night_shift(&mut n.s, at(day, 6))?;
        assert_eq!((n.job(&id).state, n.job(&id).said.as_str()), (State::Paused, DAY));
        assert!(n.s.held_inputs(&me.id)?.is_empty());
        n.pass_at(at(day, 23));
        assert_eq!((n.job(&id).state, n.job(&id).thread.as_ref()), (State::Running, Some(&me.team_id)));
        assert_eq!(n.s.pending_inbox(&me.id)?, brief, "an unread night brief does not need a continuation");
        assert!(crate::delegation::requested_starts(&n.s)?.contains(&me.team_id));
    }
    Ok(())
}

#[test]
fn a_cold_night_restart_does_not_replay_the_quota_held_brief() -> Result<()> {
    let mut n = night();
    n.sup.resolver = Arc::new(|_| Some(CliCommand::plain("fake-cli")));
    let earlier = now_ms() - 36 * 3_600_000;
    Plan { limit: 5, ..Plan::load(&n.s) }.save(&n.s)?;
    let id = night::add(&n.s, "Granska tidtabellen", "", earlier)?;
    n.pass_at(earlier);
    let me = n.anton(&id);
    let ids = [n.s.pending_inbox(&me.id)?[0].id.clone()];
    n.s.set_meta(&crate::delegation::start_key(&me.team_id), "")?;
    n.works(&id);
    recover::hold(&n.s, &me.id, &ids)?;
    limit_wait::save(&n.s, &me.id, &ids, earlier + 1, false)?;
    n.status(&id, RunStatus::Error);
    n.week(75);
    n.pass_at(earlier + 2);
    assert_eq!((n.job(&id).state, n.job(&id).said.as_str()), (State::Paused, OVER));

    n.pass();
    let queued = n.s.pending_inbox(&me.id)?;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].text, night::GO_ON);
    assert!(!n.sup.is_launched(&me.team_id));
    n.sup.start_queued(&n.s)?;
    n.sup.wait_for_workers(Duration::from_secs(10));
    assert!(n.sup.is_launched(&me.team_id));
    assert_eq!(n.s.pending_inbox(&me.id)?, queued, "cold launch replayed the original night brief");
    Ok(())
}

#[test]
fn a_quota_wait_that_reaches_the_nightly_limit_stays_paused_through_morning() -> Result<()> {
    use chrono::{Local, TimeZone};

    let mut n = night();
    let morning = Local.with_ymd_and_hms(2026, 3, 3, 6, 0, 0).unwrap().timestamp_millis();
    Plan { limit: 5, open_until: 0 }.save(&n.s)?;
    let (first, second) = (n.add("Stort jobb"), n.add("Nästa"));
    n.pass_at(morning - 120_000);
    let me = n.anton(&first);
    let ids = [n.s.pending_inbox(&me.id)?[0].id.clone()];
    n.works(&first);
    recover::hold(&n.s, &me.id, &ids)?;
    limit_wait::save(&n.s, &me.id, &ids, morning - 60_000, false)?;
    n.status(&first, RunStatus::Error);
    n.week(76);
    n.sup.night_shift(&mut n.s, morning - 60_000)?;
    assert!(limit_wait::waits(&n.s, &me.id)?);
    assert_eq!(n.job(&first).state, State::Running);

    // The final quota reading arrives while the turn is waiting to retry.
    n.week(75);
    n.sup.night_shift(&mut n.s, morning - 1_000)?;
    let at_limit = n.job(&first);
    assert_eq!((at_limit.state, at_limit.said.as_str(), at_limit.used), (State::Paused, OVER, 5.));
    assert!(!limit_wait::waits(&n.s, &me.id)?);
    n.sup.night_shift(&mut n.s, morning)?;
    assert_eq!((n.job(&first).state, n.job(&second).state), (State::Paused, State::Waiting));
    Ok(())
}

#[test]
fn a_zero_limit_or_an_unknown_quota_starts_nothing() {
    let mut n = night();
    let id = n.add("Jobb");
    Plan { limit: 0, ..Plan::load(&n.s) }.save(&n.s).unwrap();
    n.pass();
    assert_eq!(n.job(&id).state, State::Waiting);
    Plan { limit: 10, ..Plan::load(&n.s) }.save(&n.s).unwrap();
    n.s.conn().execute("DELETE FROM meta WHERE key GLOB 'quota:*'", []).unwrap();
    n.pass();
    assert_eq!(n.job(&id).state, State::Waiting);
}

#[test]
fn what_is_saved_for_the_owner_is_not_used_at_night() {
    let mut n = night();
    n.week(12);
    let id = n.add("Jobb");
    n.pass();
    n.works(&id);
    n.week(10);
    n.pass();
    assert_eq!((n.job(&id).state, n.job(&id).said.as_str()), (State::Paused, RESERVED));
}

#[test]
fn stops_errors_questions_and_the_owners_own_words_end_a_job() {
    let mut n = night();
    let ids: Vec<String> = ["stoppas", "felar", "tas över", "avbryts"].iter().map(|t| n.add(t)).collect();
    n.pass();
    n.works(&ids[0]);
    n.status(&ids[0], RunStatus::Paused);
    n.pass();
    assert_eq!((n.job(&ids[0]).state, n.job(&ids[0]).said.as_str()), (State::Failed, STOPPED));
    n.pass();
    n.works(&ids[1]);
    n.s.update_runtime(&n.anton(&ids[1]).id, |rt| { rt.status = RunStatus::Error; rt.last_error = Some("boom".into()); }).unwrap();
    n.pass();
    assert_eq!(n.job(&ids[1]).state, State::Failed);
    assert!(!n.job(&ids[1]).said.is_empty());
    n.pass();
    n.works(&ids[2]);
    let chat = n.job(&ids[2]).thread.unwrap();
    n.s.send_message(&chat, USER, NAME, "Jag är vaken").unwrap();
    assert!(!night::unattended(&n.s, &chat));
    n.pass();
    assert_eq!((n.job(&ids[2]).state, n.job(&ids[2]).said.as_str()), (State::Done, TAKEN));
    // Work without an answer is tried again a few times, and then the owner hears about it.
    for _ in 0..TRIES {
        n.pass();
        n.works(&ids[3]);
        n.status(&ids[3], RunStatus::Idle);
        n.pass_at(now_ms() + 2 * SETTLE_MS);
    }
    assert_eq!((n.job(&ids[3]).state, n.job(&ids[3]).said.as_str()), (State::Failed, CUT_AGAIN));
}

#[test]
fn nothing_that_needs_a_yes_happens_at_night() {
    use crate::mcp::{call_tool, McpContext};
    let mut n = night();
    let id = n.add("Jobb");
    n.pass();
    n.works(&id);
    let chat = n.job(&id).thread.unwrap();
    let db = n.s.path().display().to_string();
    let ctx = McpContext::from_args(&["--db", &db, "--team", &chat, "--member", NAME].map(String::from)).unwrap();
    let mut say = |name: &str, args: Value| call_tool(&ctx, &mut n.s, name, &args).to_string();
    for (tool, args) in [
        ("send_email", serde_json::json!({"subject":"x","text":"x"})), ("discord_post", serde_json::json!({"text":"x"})),
        ("ssh_run", serde_json::json!({"host":"x","command":"ls"})), ("screenshot", serde_json::json!({})),
        ("send_to_team", serde_json::json!({"team":"x","text":"x"})), ("notify_owner", serde_json::json!({"text":"x"})),
        ("start_team", serde_json::json!({"team":"x"})), ("remind_owner", serde_json::json!({"text":"x","in_minutes":5})),
    ] {
        let said = say(tool, args);
        assert!(said.contains("owner is asleep"), "{tool} ran at night: {said}");
    }
    let mut ask = |tool: &str, input: Value| say("approve", serde_json::json!({"tool_name":tool,"input":input}));
    assert!(ask("Bash", serde_json::json!({"command":"git push origin main"})).contains("owner is asleep"));
    assert!(ask("mcp__mail__send", serde_json::json!({"to":"x"})).contains("owner is asleep"));
    assert!(ask("Bash", serde_json::json!({"command":"git status"})).contains("allow"));
    assert!(n.s.pending_permissions(Some(&chat)).unwrap().is_empty(), "a question waited all night");
    // In the morning the same conversation is an ordinary one again.
    n.answers(&id, "Klart.");
    n.pass();
    assert!(crate::gate::check_tool(&n.s, &chat, "send_email").is_ok());
}

#[test]
fn a_night_job_without_git_keeps_the_selected_projects_service_rules() -> Result<()> {
    use crate::service_rules::{self as rules, Rule, Scope};
    let mut n = night();
    let plain = n.project.parent().unwrap().join("plain");
    std::fs::create_dir(&plain)?;
    let id = night::add(&n.s, "Read the catalogue", plain.to_str().unwrap(), now_ms())?;
    n.pass();
    let mut me = n.anton(&id);
    assert_ne!(PathBuf::from(n.s.team(&me.team_id)?.project_path), plain);
    me.provider = Provider::Claude;
    me.model = Provider::Claude.default_model().into();
    me.account_id = None;
    crate::assistant::configure(&n.s, &me)?;
    let route = || n.sup.account_for_turn(&n.s, &me, &n.s.runtime(&me.id), n.s.pending_inbox(&me.id)?);
    assert!(route()?.is_some(), "the unrestricted subscription must be available");
    let scope = Scope::Project(plain.to_string_lossy().into_owned());
    rules::set(&n.s, &scope, Rule::only(&[]))?;
    assert!(route()?.is_none(), "the working folder replaced the selected project's service rules");
    Ok(())
}

#[test]
fn a_night_job_without_git_recalls_only_the_selected_projects_history() -> Result<()> {
    let mut n = night();
    let plain = n.project.parent().unwrap().join("plain");
    std::fs::create_dir(&plain)?;
    let path = plain.to_str().unwrap();
    let chat = crate::threads::create(&mut n.s, n._dir.path(), "Catalogue", Some(path))?;
    n.s.post_display_message(&chat.id, USER, NAME, "Kajaken ligger vid norra kajen")?;
    n.s.post_display_message(crate::assistant::ID, USER, NAME, "Kajaken ligger i min hemliga bod")?;
    let id = night::add(&n.s, "Read the catalogue", path, now_ms())?;
    n.pass();
    let me = n.anton(&id);
    assert_ne!(PathBuf::from(n.s.team(&me.team_id)?.project_path), plain);
    let recalled = crate::brain::search(&n.s, &me, "Var ligger kajaken?", &[])?;
    assert!(!recalled.contains("hemliga bod"), "main chat reached a project job: {recalled}");
    assert!(recalled.contains("norra kajen"), "the selected project's history was missing: {recalled}");
    Ok(())
}

#[test]
fn a_night_job_without_git_keeps_its_project_after_expiry_and_reopen() -> Result<()> {
    use crate::service_rules::{self as rules, Access, Rule, Scope};
    let mut n = night();
    let plain = n._dir.path().join("plain");
    std::fs::create_dir(&plain)?;
    let path = plain.to_str().unwrap();
    let sibling = crate::threads::create(&mut n.s, n._dir.path(), "Catalogue", Some(path))?;
    let unrelated = crate::threads::create(&mut n.s, n._dir.path(), "General", None)?;
    n.s.post_display_message(&sibling.id, USER, NAME, "Kajaken ligger vid norra kajen")?;
    n.s.post_display_message(crate::assistant::ID, USER, NAME, "Kajaken ligger i min hemliga bod")?;
    let id = night::add(&n.s, "Read the catalogue", path, now_ms())?;
    n.pass();
    let thread = n.anton(&id).team_id;
    n.works(&id);
    n.answers(&id, "Done");
    n.pass();
    std::fs::rename(&plain, n._dir.path().join("moved"))?;
    night::add(&n.s, "Later job", "", now_ms() + 31 * 86_400_000)?;
    assert!(night::job(&n.s, &id)?.is_none(), "old queue item still present");
    let db = n.s.path().to_owned();
    drop(n.s);
    let s = Store::open(&db)?;
    let me = s.member_by_name(&thread, NAME)?.unwrap();
    let other = s.member_by_name(&unrelated.id, NAME)?.unwrap();
    let search = |reader: &Member| crate::brain::search(&s, reader, "Var ligger kajaken?", &[]);
    let general = search(&other)?;
    assert!(general.contains("hemliga bod") && !general.contains("norra kajen"), "{general}");
    let recalled = search(&me)?;
    assert!(!recalled.contains("hemliga bod") && recalled.contains("norra kajen"), "{recalled}");
    rules::set(&s, &Scope::Project(path.into()), Rule::only(&[]))?;
    let reader = s.member_by_name(crate::assistant::ID, NAME)?.unwrap();
    let access = Access::of(&s, &reader);
    assert!(access.check(&s.team(&thread)?).is_err(), "old thread lost project restrictions");
    access.check(&unrelated)?;
    Ok(())
}

#[test]
fn a_project_without_history_is_only_read() {
    let mut n = night();
    let plain = n.project.parent().unwrap().join("plain");
    std::fs::create_dir(&plain).unwrap();
    let id = night::add(&n.s, "Skriv om texten", &plain.display().to_string(), now_ms()).unwrap();
    n.pass();
    let team = n.s.team(n.job(&id).thread.as_deref().unwrap()).unwrap();
    assert_ne!(PathBuf::from(&team.project_path), plain);
    assert!(n.s.pending_inbox(&n.anton(&id).id).unwrap()[0].text.contains("change nothing in it"));
}

#[test]
fn a_missed_night_task_moves_to_the_next_night_and_says_so() -> Result<()> {
    use chrono::{Local, TimeZone};

    let mut n = night();
    night::wait_for_night(&n.s)?;
    let at = |day, hour| Local.with_ymd_and_hms(2026, 3, day, hour, 0, 0).unwrap().timestamp_millis();
    let pass = |n: &mut Night, now| {
        n.sup.resources.lock().unwrap().update_telemetry(crate::resources::TelemetrySnapshot {
            taken_ms: now, ..Default::default()
        });
        n.sup.night_shift(&mut n.s, now)
    };
    let notices = |n: &Night| -> Result<usize> {
        Ok(n.s.messages(crate::assistant::ID, 20)?.into_iter()
            .filter(|m| m.to == USER && m.text.to_lowercase().contains("shop")).count())
    };
    let project = n.project.display().to_string();
    let first = night::add(&n.s, "Shop: run the slow tests", &project, at(2, 12))?;
    assert_eq!(night::evening_before(night::morning_after(at(2, 12))?)?, at(2, 23));
    n.sup.pause_heavy();
    pass(&mut n, at(2, 23))?;
    pass(&mut n, at(3, 5))?;
    assert_eq!(notices(&n)?, 0, "the owner is still asleep");
    pass(&mut n, at(3, 6))?;
    pass(&mut n, at(3, 7))?;
    assert_eq!((n.job(&first).state, n.job(&first).tries), (State::Waiting, 0));
    assert_eq!(notices(&n)?, 1, "the owner needs to know that the job missed its night");
    pass(&mut n, at(4, 7))?;
    assert_eq!(notices(&n)?, 1, "another missed night is not another job");
    night::remove(&n.s, &first)?;

    // A new assignment gets its own notice, even when it arrived shortly before dawn.
    let late = night::add(&n.s, "Shop: check checkout", &project, at(5, 5))?;
    n.sup.resume_heavy();
    pass(&mut n, at(5, 7))?;
    assert_eq!(n.job(&late).state, State::Waiting);
    assert_eq!(notices(&n)?, 2);
    // After several days away a stale job waits until the next evening.
    pass(&mut n, at(7, 1))?;
    assert_eq!((n.job(&late).state, n.job(&late).tries), (State::Waiting, 0));
    pass(&mut n, at(7, 23))?;
    assert_eq!((n.job(&late).state, n.job(&late).tries), (State::Running, 1));
    assert_eq!(notices(&n)?, 2);
    Ok(())
}

#[test]
fn migrated_night_assignment_respects_its_original_teams_stop() -> Result<()> {
    check_migrated_team_stop(true)
}

#[test]
fn migrated_night_assignment_ignores_another_teams_stop_in_the_same_folder() -> Result<()> {
    check_migrated_team_stop(false)
}

fn check_migrated_team_stop(stop_source: bool) -> Result<()> {
    use chrono::{Local, TimeZone};
    use crate::{delegation, workday};

    let mut n = night();
    night::wait_for_night(&n.s)?;
    let due = Local.with_ymd_and_hms(2026, 3, 2, 23, 0, 0).unwrap().timestamp_millis();
    let team = |name: &str| Team { id: new_id(), name: name.into(), project_path: n.project.display().to_string(),
        description: String::new(), permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: 0 };
    let source = team("Shop");
    let other = team("Catalogue");
    for t in [&source, &other] {
        n.s.create_team(t, &[Member::new(&t.id, "lead", true)])?;
    }
    workday::remember(&n.s, &source.id, "Run UI tests")?;
    n.s.conn().execute("UPDATE workday SET assignment='Check the timetable',due=?1 WHERE team_id=?2",
        rusqlite::params![due, source.id])?;
    // The old release saved this flag after the assignment had been queued.
    let stopped = if stop_source { &source.id } else { &other.id };
    delegation::set_owner_stopped(&n.s, stopped, true)?;
    let db = n.s.path().to_owned();
    drop(n.s);
    drop(Store::open(&db)?);
    n.s = Store::open(&db)?;
    assert!(delegation::owner_stop_flag(&n.s, stopped)?);
    assert_eq!(workday::notes(&n.s, &source.id)?, "Run UI tests");
    let (count, id): (i64, String) = n.s.conn().query_row(
        "SELECT count(*),min(id) FROM night_jobs WHERE text='Check the timetable'", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    assert_eq!(count, 1);
    assert_eq!(n.job(&id).project, source.project_path);
    let threads = crate::threads::list(&n.s)?.len();
    let starts = delegation::requested_starts(&n.s)?;
    for now in [due, due + 1] {
        n.sup.resources.lock().unwrap().update_telemetry(crate::resources::TelemetrySnapshot {
            taken_ms: now, ..Default::default()
        });
        n.sup.night_shift(&mut n.s, now)?;
    }
    let job = n.job(&id);
    assert!(delegation::owner_stop_flag(&n.s, stopped)?);
    if stop_source {
        assert!(job.thread.is_none(), "a stopped team's old assignment started in a new chat");
        assert_eq!(job.tries, 0);
        assert_eq!(crate::threads::list(&n.s)?.len(), threads);
        assert_eq!(delegation::requested_starts(&n.s)?, starts);
        assert!(n.s.pending_inbox(&n.s.lead(&source.id)?.id)?.is_empty());
    } else {
        assert_eq!((job.state, job.tries), (State::Running, 1));
        let me = n.anton(&id);
        let pending = n.s.pending_inbox(&me.id)?;
        assert_eq!(pending.len(), 1);
        assert!(pending[0].from == REQUEST && pending[0].text.contains("Check the timetable"));
        assert!(delegation::requested_starts(&n.s)?.contains(&me.team_id));
    }
    Ok(())
}

#[test]
fn migrated_night_assignment_cannot_start_after_its_team_is_deleted() -> Result<()> {
    let (mut n, source, due) = migrated_night_pair(true)?;
    let jobs = night::queue(&n.s)?;
    assert_eq!(jobs[0].text, "Check the timetable");
    n.s.delete_team(&source)?;
    assert!(n.s.workspace(&source)?.is_none());
    assert!(!crate::delegation::owner_stop_flag(&n.s, &source)?);
    dispatch_migrated_pair(&mut n, due)?;
    let old = n.job(&jobs[0].id);
    assert!(old.thread.is_none(), "deleting the source team released its stopped assignment");
    assert_eq!(old.tries, 0);
    Ok(())
}

#[test]
fn migrated_night_stop_does_not_block_the_next_teams_assignment() -> Result<()> {
    let (mut n, source, due) = migrated_night_pair(true)?;
    let jobs = night::queue(&n.s)?;
    assert_eq!((jobs[0].text.as_str(), jobs[1].text.as_str()), ("Check the timetable", "Check the catalogue"));
    dispatch_migrated_pair(&mut n, due)?;
    assert!(crate::delegation::owner_stop_flag(&n.s, &source)?);
    let next = n.job(&jobs[1].id);
    assert_eq!((next.state, next.tries), (State::Running, 1), "the first team's stop blocked a different team");
    assert!(n.job(&jobs[0].id).thread.is_none());
    let me = n.anton(&next.id);
    let pending = n.s.pending_inbox(&me.id)?;
    assert_eq!(pending.len(), 1);
    assert!(pending[0].from == REQUEST && pending[0].text.contains("Check the catalogue"));
    assert_eq!(crate::delegation::requested_starts(&n.s)?, vec![me.team_id]);
    Ok(())
}

#[test]
fn migrated_night_assignment_observes_a_stop_after_import_before_dispatch() -> Result<()> {
    let (mut n, source, due) = migrated_night_pair(false)?;
    let jobs = night::queue(&n.s)?;
    assert!(!crate::delegation::owner_stop_flag(&n.s, &source)?);
    n.sup.stop(&source)?;
    assert!(crate::delegation::owner_stop_flag(&n.s, &source)?);
    dispatch_migrated_pair(&mut n, due)?;
    let stopped = n.job(&jobs[0].id);
    assert_eq!(stopped.tries, 0, "a stop after import was ignored at dispatch");
    assert!(stopped.thread.is_none());
    let active = n.job(&jobs[1].id);
    assert_eq!((active.state, active.tries), (State::Running, 1));
    assert_eq!(n.s.pending_inbox(&n.anton(&active.id).id)?.len(), 1);
    Ok(())
}

fn migrated_night_pair(stop_before_import: bool) -> Result<(Night, String, i64)> {
    use chrono::{Local, TimeZone};
    let mut n = night();
    night::wait_for_night(&n.s)?;
    let due = Local.with_ymd_and_hms(2026, 3, 2, 23, 0, 0).unwrap().timestamp_millis();
    let first = new_id();
    for (id, name, text) in [(first.clone(), "Shop", "Check the timetable"), (new_id(), "Catalogue", "Check the catalogue")] {
        let team = Team { id, name: name.into(), project_path: n.project.display().to_string(),
            description: String::new(), permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: 0 };
        n.s.create_team(&team, &[Member::new(&team.id, "lead", true)])?;
        n.s.conn().execute("INSERT INTO workday(team_id,assignment,due) VALUES(?1,?2,?3)",
            rusqlite::params![team.id, text, due])?;
    }
    if stop_before_import {
        crate::delegation::set_owner_stopped(&n.s, &first, true)?;
    }
    night::take_over_assignments(&n.s)?;
    assert_eq!(night::queue(&n.s)?.len(), 2);
    Ok((n, first, due))
}

fn dispatch_migrated_pair(n: &mut Night, due: i64) -> Result<()> {
    for now in [due, due + 1] {
        n.sup.resources.lock().unwrap().update_telemetry(crate::resources::TelemetrySnapshot {
            taken_ms: now, ..Default::default()
        });
        n.sup.night_shift(&mut n.s, now)?;
    }
    Ok(())
}

#[test]
fn workday_is_scoped_once_and_expires() -> Result<()> {
    use chrono::{Local, TimeZone};
    use crate::{monitor, workday};

    let mut n = night();
    let team = Team { id: new_id(), name: "Shop".into(), project_path: n.project.display().to_string(),
        description: String::new(), permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: 0 };
    n.s.create_team(&team, &[Member::new(&team.id, "lead", true)])?;
    workday::remember(&n.s, &team.id, "Run UI tests")?;
    let due = Local.with_ymd_and_hms(2026, 3, 2, 23, 0, 0).unwrap().timestamp_millis();
    n.s.conn().execute("UPDATE workday SET assignment='night task',due=?1 WHERE team_id=?2", rusqlite::params![due, team.id])?;
    night::take_over_assignments(&n.s)?;
    night::take_over_assignments(&n.s)?;
    assert_eq!(workday::notes(&n.s, &team.id)?, "Run UI tests");
    assert!(workday::notes(&n.s, "other")?.is_empty());
    let jobs = night::queue(&n.s)?;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].project, team.project_path);
    let id = &jobs[0].id;

    night::wait_for_night(&n.s)?;
    let pass = |n: &mut Night, now| {
        n.sup.resources.lock().unwrap().update_telemetry(crate::resources::TelemetrySnapshot {
            taken_ms: now, ..Default::default()
        });
        n.sup.night_shift(&mut n.s, now)
    };
    pass(&mut n, due - 1)?;
    assert_eq!(n.job(id).state, State::Waiting);
    monitor::set_anton_paused(&n.s, true)?;
    pass(&mut n, due)?;
    assert_eq!(n.job(id).state, State::Waiting);
    monitor::set_anton_paused(&n.s, false)?;
    pass(&mut n, due)?;
    pass(&mut n, due + 1)?;
    assert_eq!((n.job(id).state, n.job(id).tries), (State::Running, 1));
    let me = n.anton(id);
    assert_eq!(n.s.pending_inbox(&me.id)?.len(), 1);
    n.works(id);
    n.answers(id, "Done");
    pass(&mut n, due + 2)?;
    let report = night::of_night(&n.s, night::morning_after(due)?)?;
    assert_eq!((report.len(), report[0].state, report[0].said.as_str()), (1, State::Done, "Done"));

    let late = night::add(&n.s, "expired", &team.project_path, due + 3)?;
    pass(&mut n, night::morning_after(due)?)?;
    assert_eq!((n.job(&late).state, n.job(&late).tries), (State::Waiting, 0));
    assert!(n.s.pending_inbox(&me.id)?.is_empty());
    night::remove(&n.s, &late)?;
    assert!(night::queue(&n.s)?.is_empty());
    Ok(())
}

#[test]
fn a_paused_night_assignment_starts_once_when_heavy_work_resumes() -> Result<()> {
    let n = night();
    let id = n.add("night check");
    // Keep the test independent of a real machine's load and the 06:00 boundary.
    Plan { open_until: now_ms() + 60_000, ..Plan::load(&n.s) }.save(&n.s)?;
    n.sup.resources.lock().unwrap().update_telemetry(crate::resources::TelemetrySnapshot::default());
    assert!(n.sup.quiet_enough(now_ms(), true));
    n.sup.pause_heavy();
    n.sup.tick_at(now_ms())?;
    let waiting = n.job(&id);
    assert_eq!((waiting.state, waiting.thread, waiting.tries), (State::Waiting, None, 0));

    n.sup.resume_heavy();
    n.sup.tick_at(now_ms())?;
    let started = n.job(&id);
    assert_eq!((started.state, started.tries), (State::Running, 1));
    let inbox = n.s.pending_inbox(&n.anton(&id).id)?;
    assert_eq!(inbox.len(), 1);
    assert!(inbox[0].from == REQUEST && inbox[0].text.contains("night check"));
    Ok(())
}

#[test]
fn a_job_waits_while_heavy_work_is_paused_or_the_computer_was_not_looked_at() {
    let n = night();
    n.sup.pause_heavy();
    assert!(!n.sup.quiet_enough(now_ms(), true));
    assert!(!n.sup.quiet_enough(now_ms() + 3_600_000, true), "an old reading of the computer counted");
}

#[test]
fn continuing_a_night_job_is_not_an_owner_retry_of_a_blocked_account() -> Result<()> {
    let mut n = night();
    let earlier = now_ms() - 36 * 3_600_000;
    Plan { limit: 5, ..Plan::load(&n.s) }.save(&n.s)?;
    let id = night::add(&n.s, "Kontrollera tidtabellen", "", earlier)?;
    n.pass_at(earlier);
    let mut me = n.anton(&id);
    (me.provider, me.model, me.account_id) = (Provider::Claude, Provider::Claude.default_model().into(), None);
    n.s.update_member(&me)?;
    n.sup.inner.lock().unwrap().launched.insert(me.team_id.clone());
    n.works(&id);
    n.week(75);
    n.pass_at(earlier + 1);
    assert_eq!((n.job(&id).state, n.job(&id).said.as_str()), (State::Paused, OVER));

    // Another turn just hit a limit with no reported reset. There is no
    // other available service, and the owner has not asked to try again.
    accounts::refused(&n.s, &me, "usage limit reached");
    assert!(matches!(accounts::status(&n.s, me.provider, None, now_ms()), accounts::Status::Full(_)));
    let key = format!("account_retry:{}", me.id);
    let before = n.s.read_meta(&key)?;
    n.pass();
    let inbox = n.s.pending_inbox(&me.id)?;
    assert!(inbox.iter().any(|m| m.from == REQUEST && m.text == night::GO_ON));
    assert!(night::unattended(&n.s, &me.team_id));
    assert!(!n.sup.has_room(&n.s, &me, &inbox)?);
    let rt = n.s.runtime(&me.id);
    assert!(n.sup.account_for_turn(&n.s, &me, &rt, inbox)?.is_none(),
        "the automatic continuation retried a blocked account without an owner click");
    assert_eq!(n.s.read_meta(&key)?, before);
    Ok(())
}

#[test]
fn a_night_pause_keeps_an_open_owner_question_waiting() -> Result<()> {
    check_night_pause(OwnerChoice::Waiting)
}

#[test]
fn a_night_pause_never_follows_the_owners_no_with_go_on() -> Result<()> {
    check_night_pause(OwnerChoice::No)
}

#[test]
fn a_night_pause_respects_a_new_owner_message() -> Result<()> {
    check_night_pause(OwnerChoice::Message)
}

enum OwnerChoice { Waiting, No, Message }

fn check_night_pause(choice: OwnerChoice) -> Result<()> {
    use crate::asks;
    let mut n = night();
    Plan { limit: 5, ..Plan::load(&n.s) }.save(&n.s)?;
    let id = night::add(&n.s, "Förbered tidtabellen", "", now_ms())?;
    n.pass();
    let me = n.anton(&id);
    let chat = &me.team_id;
    n.sup.inner.lock().unwrap().launched.insert(chat.clone());
    n.s.set_meta(&crate::delegation::start_key(chat), "")?;
    n.works(&id);
    if !matches!(choice, OwnerChoice::Message) {
        asks::call(&n.s, chat, "ask_owner", &serde_json::json!({
            "question": "Vill du att jag publicerar tidtabellen?",
            "options": [{"label": "Ja"}, {"label": "Nej"}]
        }))?;
        assert_eq!(asks::waiting(&n.s, chat)?, 1);
    }
    n.week(75);
    n.pass();
    assert_eq!((n.job(&id).state, n.job(&id).said.as_str()), (State::Paused, OVER));
    match choice {
        OwnerChoice::Waiting => {}
        OwnerChoice::No => {
            let question = asks::all(&n.s, chat)?.into_keys().next().unwrap();
            asks::answer(&mut n.s, &n.sup, chat, &question, 1)?;
            assert_eq!(asks::all(&n.s, chat)?[&question].state, asks::State::Chosen(1));
            assert!(n.s.pending_inbox(&me.id)?.iter().any(|m| m.from == USER && m.text.ends_with("Nej")));
        }
        OwnerChoice::Message => n.sup.deliver_personal(&mut n.s, chat, "Jag tar över nu".into())?,
    }
    let before = n.s.pending_inbox(&me.id)?;
    n.pass_at(now_ms() + 36 * 3_600_000);
    let job = n.job(&id);
    assert_eq!(n.s.pending_inbox(&me.id)?, before, "the scheduler added GO_ON after an owner decision or question");
    assert_eq!((job.tries, job.thread.as_ref()), (1, Some(chat)));
    assert!(!crate::delegation::requested_starts(&n.s)?.contains(chat));
    match choice {
        OwnerChoice::Waiting => {
            assert_eq!(job.state, State::Asks);
            assert_eq!(asks::waiting(&n.s, chat)?, 1);
        }
        OwnerChoice::No | OwnerChoice::Message => assert_eq!((job.state, job.said.as_str()), (State::Done, TAKEN)),
    }
    Ok(())
}

#[test]
fn selected_account_quota_cannot_be_borrowed_from_another_night_service() -> Result<()> {
    check_selected_account(false, true)
}

#[test]
fn selected_account_quota_allows_a_measured_night_service() -> Result<()> {
    check_selected_account(true, true)
}

#[test]
fn selected_account_quota_does_not_apply_the_night_cap_to_owner_work() -> Result<()> {
    check_selected_account(false, false)
}

fn check_selected_account(measured: bool, unattended: bool) -> Result<()> {
    let mut n = night();
    n.sup.resolver = Arc::new(|p| (p == Provider::Claude).then(|| CliCommand::plain("unused")));
    let now = now_ms();
    Plan { limit: 5, ..Plan::load(&n.s) }.save(&n.s)?;
    if !measured {
        n.s.conn().execute("DELETE FROM meta WHERE key=?1", [quota::meta_key(Provider::Claude, None)])?;
    }
    // Codex has a reading but is not installed. Only Claude can do the work.
    assert!(night::measurable(&n.s, Provider::Codex, None, now));
    assert_eq!(night::measurable(&n.s, Provider::Claude, None, now), measured);
    let chat = if unattended {
        let id = night::add(&n.s, "Kontrollera tidtabellen", "", now)?;
        n.pass_at(now);
        n.job(&id).thread.unwrap()
    } else {
        let chat = crate::threads::create(&mut n.s, n._dir.path(), "Resa", None)?;
        n.s.send_message(&chat.id, USER, NAME, "Kontrollera tidtabellen")?;
        chat.id
    };
    let mut me = n.s.member_by_name(&chat, NAME)?.unwrap();
    (me.provider, me.model, me.account_id) = (Provider::Claude, Provider::Claude.default_model().into(), None);
    crate::assistant::configure(&n.s, &me)?;
    assert_eq!(night::unattended(&n.s, &chat), unattended);
    let inbox = n.s.pending_inbox(&me.id)?;
    assert_eq!(inbox.len(), 1);
    let route = n.sup.account_for_turn(&n.s, &me, &n.s.runtime(&me.id), inbox)?;
    if unattended && !measured {
        assert!(route.is_none(), "another service's reading admitted an unmeasurable night turn");
        assert_eq!(n.s.pending_inbox(&me.id)?.len(), 1);
    } else {
        assert_eq!(route.unwrap().0.provider, Provider::Claude);
    }
    Ok(())
}

fn night_with_question() -> Result<(Night, String, Member, String)> {
    let mut n = night();
    Plan { limit: 5, ..Plan::load(&n.s) }.save(&n.s)?;
    let id = night::add(&n.s, "Förbered tidtabellen", "", now_ms())?;
    n.pass();
    let me = n.anton(&id);
    n.sup.inner.lock().unwrap().launched.insert(me.team_id.clone());
    n.s.set_meta(&crate::delegation::start_key(&me.team_id), "")?;
    n.works(&id);
    crate::asks::call(&n.s, &me.team_id, "ask_owner", &serde_json::json!({
        "question": "Vill du att jag publicerar tidtabellen?",
        "options": [{"label": "Ja"}, {"label": "Nej"}]
    }))?;
    let question = crate::asks::all(&n.s, &me.team_id)?.into_keys().next().unwrap();
    Ok((n, id, me, question))
}

#[test]
fn closed_night_question_is_not_a_completion_report() -> Result<()> {
    let (mut n, id, me, question) = night_with_question()?;
    crate::asks::dismiss(&n.s, &me.team_id, &question)?;
    assert_eq!(crate::asks::all(&n.s, &me.team_id)?[&question].state, crate::asks::State::Closed);
    // The turn ends without saying anything besides the question.
    n.status(&id, RunStatus::Idle);
    n.pass_at(now_ms() + 2 * SETTLE_MS);
    assert_eq!(n.job(&id).state, State::Failed, "the only report was an unanswered question");
    assert!(n.s.pending_inbox(&me.id)?.is_empty());
    Ok(())
}

#[test]
fn closed_night_question_does_not_authorize_another_attempt_after_a_pause() -> Result<()> {
    let (mut n, id, me, question) = night_with_question()?;
    n.week(75);
    n.pass();
    assert_eq!((n.job(&id).state, n.job(&id).said.as_str()), (State::Paused, OVER));
    crate::asks::dismiss(&n.s, &me.team_id, &question)?;
    assert_eq!(crate::asks::waiting(&n.s, &me.team_id)?, 0);
    n.pass_at(now_ms() + 36 * 3_600_000);
    assert!(n.s.pending_inbox(&me.id)?.is_empty(), "closing a question caused a new GO_ON");
    assert!(!crate::delegation::requested_starts(&n.s)?.contains(&me.team_id));
    assert_eq!((n.job(&id).tries, n.job(&id).state), (1, State::Failed));
    Ok(())
}

#[test]
fn closed_night_question_can_be_followed_by_a_real_report() -> Result<()> {
    let (mut n, id, me, question) = night_with_question()?;
    crate::asks::call(&n.s, &me.team_id, "close_questions", &serde_json::json!({"question": question}))?;
    assert_eq!(crate::asks::waiting(&n.s, &me.team_id)?, 0);
    let report = "Tidtabellen är förberedd och sparad lokalt.";
    n.answers(&id, report);
    n.pass();
    assert_eq!((n.job(&id).state, n.job(&id).said.as_str()), (State::Done, report));
    Ok(())
}
