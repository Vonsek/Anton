//! Starts the jobs of the night one at a time and follows them. `crate::night` has the queue and the limits.
use super::*;
use crate::assistant::NAME;
use crate::delegation::REQUEST;
use crate::night::{self, Job, Plan, State};

/// A turn that just ended may not have saved its answer yet.
const SETTLE_MS: i64 = 60_000;
/// Work that ends this many times without an answer needs the owner.
const TRIES: i64 = 3;

const OVER: &str = "Nattens gräns är nådd. Jobbet fortsätter nästa natt.";
const RESERVED: &str = "Resten av kvoten sparas åt dig. Jobbet fortsätter nästa natt.";
const UNKNOWN: &str = "Kvoten på det här kontot går inte att mäta, så jobbet väntar till nästa natt.";
const DAY: &str = "Natten tog slut innan jobbet kunde fortsätta. Det väntar till nästa natt.";
pub(super) const NIGHT_PAUSE: &str = "Väntar till nästa natt";
const CUT: &str = "Arbetet avbröts innan det var klart. Jag fortsätter när jag kan.";
const CUT_AGAIN: &str = "Arbetet avbröts flera gånger innan det blev klart.";
const STOPPED: &str = "Du stoppade jobbet.";
const TAKEN: &str = "Du tog över samtalet.";
const GONE: &str = "Samtalet finns inte längre.";
const REVIEW: &str = "Det finns avbrutet arbete som du behöver granska.";

fn is_night_request(message: &Message, job: &Job, me: &Member) -> bool {
    message.team_id == me.team_id && message.from == REQUEST && message.to == NAME
        && (message.text == night::GO_ON || message.text == night::brief(job, me.worktree))
}

/// Queued launch restores held inputs. A continuation replaces only the
/// exact night request it follows, never an owner's retry or a mixed batch.
fn retire_night_request(s: &Store, job: &Job, me: &Member, resumed: bool) -> Result<()> {
    let held = s.held_inputs(&me.id)?;
    if held.is_empty() { return Ok(()); }
    let [id] = held.as_slice() else { anyhow::bail!(REVIEW) };
    anyhow::ensure!(resumed && !s.has_private_retry(&me.id)?, REVIEW);
    let message = s.message(id)?.ok_or_else(|| anyhow!(REVIEW))?;
    anyhow::ensure!(is_night_request(&message, job, me), REVIEW);
    s.withdraw_queued(&me.id, &held)?;
    recover::drop_request(s, &me.id, id)
}

/// A question appears in the conversation just like a report. Closing its
/// buttons leaves it there, but a later report can still finish the job.
fn night_reply(s: &Store, chat: &str, since: i64) -> Result<Option<(State, String)>> {
    let answer = s.conversation_window(chat, 20)?.into_iter()
        .rfind(|m| m.from == NAME && m.to == USER && m.created_at >= since && !crate::reminders::is_notice(m));
    let questions = crate::asks::all(s, chat)?;
    let open = questions.values().any(|q| q.state == crate::asks::State::Open);
    Ok(match answer {
        Some(m) if !open && questions.get(&m.id).is_some_and(|q| q.state == crate::asks::State::Closed) =>
            Some((State::Failed, "Frågan stängdes utan svar.".into())),
        Some(m) => Some((if open { State::Asks } else { State::Done }, night::first_lines(&m.text))),
        None if open => Some((State::Asks, String::new())),
        None => None,
    })
}

impl Supervisor {
    pub(super) fn night_shift(&self, s: &mut Store, now: i64) -> Result<()> {
        let mut jobs = night::queue(s)?;
        let Some(first) = jobs.first() else { return Ok(()) };
        if first.state == State::Running {
            return self.follow_night_job(s, first, now);
        }
        let plan = Plan::load(s);
        if now >= plan.open_until {
            night::move_missed(s, &mut jobs, now)?;
        }
        if !plan.is_open(now) || !crate::delegation::can_auto_start(s, crate::assistant::ID)?
            || !self.is_launched(crate::assistant::ID) || !self.quiet_enough(now, now < plan.open_until) {
            return Ok(());
        }
        self.next_night_job(s, &jobs, &plan, now)
    }

    fn next_night_job(&self, s: &mut Store, jobs: &[Job], plan: &Plan, now: i64) -> Result<()> {
        // What stopped at the limit waits for a new night, and so does everything after it.
        if night::spent(s, now)? >= f64::from(plan.limit) || night::accounts(s, now)?.is_empty() {
            return Ok(());
        }
        let morning = night::morning_after(now)?;
        let Some(job) = jobs.iter().find(|j| match j.state {
            State::Waiting => now < plan.open_until || j.deferred_until.is_none_or(|due| now >= due),
            _ => j.morning != Some(morning) || j.said == CUT,
        }) else { return Ok(()) };
        if let Err(e) = self.start_night_job(s, job, now) {
            // It would only fail again, and the jobs after it could never begin.
            night::could_not_start(s, &job.id, &format!("{e:#}"), now)?;
        }
        Ok(())
    }

    /// `chosen`: the owner started the night, so it does not matter that the computer was just used.
    fn quiet_enough(&self, now: i64, chosen: bool) -> bool {
        let status = self.resource_status();
        let sample = &status.telemetry;
        status.admit_heavy && !status.paused_heavy && !status.pause_heavy_requested
            && status.pressure == crate::resources::PressureLevel::Normal
            && (chosen || !sample.owner_active) && !sample.game_lock_active && !sample.external_cargo_guard_held
            && (0..=30_000).contains(&now.saturating_sub(sample.taken_ms))
            && status.active.is_empty() && status.queued.is_empty()
    }

    fn start_night_job(&self, s: &mut Store, job: &Job, now: i64) -> Result<()> {
        let check_source = |s: &Store| -> Result<()> {
            if let Some(team) = &job.source_team {
                anyhow::ensure!(s.workspace(team)?.is_some() && !crate::delegation::owner_stop_flag(s, team)?
                    && !self.inner.lock().unwrap().unsaved_stops.contains(team), STOPPED);
            }
            Ok(())
        };
        if let Some(thread) = job.thread.as_deref() {
            let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
            check_source(s)?;
            // A stopped or archived conversation is never a request for a fresh one.
            anyhow::ensure!(!crate::delegation::owner_stop_flag(s, thread)?
                && !crate::threads::read_archived(s, thread)?, STOPPED);
            let me = s.member_by_name(thread, NAME)?.ok_or_else(|| anyhow!(GONE))?;
            {
                let inner = self.inner.lock().unwrap();
                anyhow::ensure!(!inner.unsaved_stops.contains(thread) && !inner.unsaved_pauses.contains_key(&me.id), STOPPED);
            }
            if night::finish_if_taken(s, &job.id, thread, TAKEN, now)? {
                return Ok(tx.commit()?);
            }
            if let Some((State::Failed, why)) = night_reply(s, thread, job.started.unwrap_or(now))? {
                anyhow::bail!(why);
            }
            // Only undo our own pause. A manual retry would also release held inputs
            // and let a blocked account through as if the owner had clicked Retry.
            let mut resumed = false;
            let rt = s.update_runtime_quietly(&me.id, |rt| {
                if rt.status == RunStatus::Paused && rt.activity == NIGHT_PAUSE {
                    resumed = true;
                    rt.status = RunStatus::Idle;
                    rt.activity = "Redo".into();
                    rt.last_error = None;
                    rt.updated_at = now;
                }
            })?;
            anyhow::ensure!(!rt.status.halted(), STOPPED);
            retire_night_request(s, job, &me, resumed)?;
            let unread = s.pending_inbox(&me.id)?.iter().any(|m| is_night_request(m, job, &me));
            night::started(s, &job.id, thread, now)?;
            if unread {
                // Dawn can arrive before the first turn. Wake the original request in place.
                if crate::delegation::can_auto_start(s, thread)? {
                    s.set_meta(&crate::delegation::start_key(thread), thread)?;
                }
            } else {
                crate::threads::deliver(s, thread, &new_id(), REQUEST, night::GO_ON)?;
            }
            tx.commit()?;
        } else {
            check_source(s)?;
            // Without Git nothing could be taken back, so the project is only read.
            let copy = !job.project.is_empty() && crate::threads::has_history(Path::new(&job.project));
            let project = copy.then_some(job.project.as_str());
            crate::threads::create_with(s, &self.data_dir, &one_line(&job.text, 60), project, |s, team| {
                // A stop during preparation must roll back both the conversation and its first request.
                check_source(s)?;
                if team.permission_mode == PermissionMode::Full {
                    s.update_team(&Team { permission_mode: PermissionMode::Auto, ..team.clone() })?;
                }
                night::started(s, &job.id, &team.id, now)?;
                crate::threads::deliver(s, &team.id, &new_id(), REQUEST, &night::brief(job, copy))
            })?;
        }
        night::measure(s, now, true)?;
        Ok(())
    }

    fn follow_night_job(&self, s: &Store, job: &Job, now: i64) -> Result<()> {
        let before = night::spent(s, now)?;
        let total = night::measure(s, now, false)?;
        let used = (total - before).max(0.);
        night::add_used(s, &job.id, used)?;
        let end = |state, said: &str| night::ended(s, &job.id, state, said, now);
        let Some(chat) = job.thread.as_deref() else { return end(State::Failed, GONE) };
        let Some(me) = s.member_by_name(chat, NAME)? else { return end(State::Failed, GONE) };
        if !night::unattended(s, chat) {
            return end(State::Done, TAKEN);
        }
        let rt = s.runtime(&me.id);
        let since = job.started.unwrap_or(now);
        let hold = |why: &str| {
            // The next night gives new orders, so nothing is kept of the turn that is cut off.
            self.interrupt_with_reason(&me.id, NIGHT_PAUSE, false)?;
            end(State::Paused, why)
        };
        if rt.status.is_busy() || self.is_running(&me.id) {
            let limit = f64::from(Plan::load(s).limit);
            if total >= limit {
                return hold(OVER);
            }
            if !accounts::uses_subscription(s, &me) || (now - since > SETTLE_MS && !night::measurable(s, me.provider, me.account_id.as_deref(), now)) {
                return hold(UNKNOWN);
            }
            let room = crate::quota::load(s, me.provider, me.account_id.as_deref()).and_then(|q| crate::quota::room(&q, now));
            if room.is_some_and(|left| f64::from(left) <= accounts::reserve(s)) {
                return hold(RESERVED);
            }
            return Ok(());
        }
        // The database has not taken the answer yet.
        if self.ends_late(&me.id) { return Ok(()); }
        if crate::delegation::is_owner_stopped(s, chat) || rt.status == RunStatus::Paused {
            return end(State::Failed, STOPPED);
        }
        // It waits for quota or for another try. That is the night's business, not the day's.
        let waits = !s.pending_inbox(&me.id)?.is_empty() || limit_wait::waits(s, &me.id)? || recover::waits(s, &me.id)?
            || accounts::continues_by_itself(s, &me, &rt);
        if waits {
            let plan = Plan::load(s);
            if total >= f64::from(plan.limit) {
                return hold(OVER);
            }
            return if plan.is_open(now) { Ok(()) } else { hold(DAY) };
        }
        if rt.status == RunStatus::Error {
            return end(State::Failed, &humanize_error(rt.last_error.as_deref().unwrap_or_default()));
        }
        match night_reply(s, chat, since)? {
            Some((state, said)) => end(state, &said),
            None if now - rt.updated_at.max(since) < SETTLE_MS => Ok(()),
            None if job.tries < TRIES => end(State::Paused, CUT),
            None => end(State::Failed, CUT_AGAIN),
        }
    }
}

#[cfg(test)]
mod tests;
