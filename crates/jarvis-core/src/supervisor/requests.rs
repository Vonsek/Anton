//! Follows the work that Anton gave to projects, so each request gets an answer.
use super::*;
use crate::{delegation::follow, review_proof::automatic};

const CHECK_EVERY: Duration = Duration::from_secs(60);

impl Supervisor {
    /// Nothing runs, waits or is queued for anyone in the team except `me`, who has just finished.
    pub(super) fn team_rests(&self, s: &Store, team: &str, me: Option<&str>) -> Result<bool> {
        if !s.pending_permissions(Some(team))?.is_empty() || automatic::queued(s, team)?.is_some() {
            return Ok(false);
        }
        for m in s.members(team)? {
            // A close has ended everybody, and what was cut off then goes on after it.
            if me != Some(m.id.as_str()) && (self.is_running(&m.id) || s.running_turn(&m.id)?.is_some()) {
                return Ok(false);
            }
            if crate::control::state(s, &m.id)? != "active" {
                continue;
            }
            if !s.pending_inbox(&m.id)?.is_empty() || limit_wait::waits(s, &m.id)? || recover::waits(s, &m.id)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn lead_answered(&self, s: &Store, lead: &Member, read: &[String], reply: Option<&str>) -> Result<()> {
        let quiet = self.team_rests(s, &lead.team_id, Some(&lead.id))?;
        follow::lead_finished(s, &lead.team_id, read, reply, quiet)
    }

    /// The owner asks for an answer. That is also a yes to a lead that is paused or stopped.
    pub fn ask_again(&self, request: &str) -> Result<()> {
        let s = self.store()?;
        let lead = follow::lead_of(&s, request)?;
        if s.runtime(&lead.id).status.halted() {
            self.resume(&lead.id)?;
        }
        follow::ask_again(&s, request)
    }

    /// The scheduler calls this about once a minute for a running team.
    pub(super) fn follow_team(&self, s: &Store, team: &Team, members: &[Member]) -> Result<()> {
        let Some(lead) = members.iter().find(|m| m.is_lead) else { return Ok(()) };
        if crate::assistant::is_direct(&team.id)
            || matches!(s.runtime(&lead.id).status, RunStatus::Error | RunStatus::Paused)
            || crate::control::state(s, &lead.id)? != "active"
            || !self.team_rests(s, &team.id, None)?
        {
            return Ok(());
        }
        follow::team_is_quiet(s, &team.id)
    }

    /// Projects that do not run are included, so a request can not be forgotten there either.
    pub(super) fn follow_overdue(&self, s: &Store, now: i64) {
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.follow_at.is_some_and(|at| at.elapsed() < CHECK_EVERY) {
                return;
            }
            inner.follow_at = Some(Instant::now());
        }
        let busy = |team: &str| -> Result<bool> {
            if !s.pending_permissions(Some(team))?.is_empty() { return Ok(true); }
            for m in s.members(team)? {
                if self.is_running(&m.id) { return Ok(true); }
                // Somebody stopped it, so its next try never comes.
                if crate::control::state(s, &m.id)? != "active" { continue; }
                if limit_wait::waits(s, &m.id)? || recover::waits(s, &m.id)? { return Ok(true); }
            }
            Ok(false)
        };
        if let Err(e) = follow::overdue(s, now, busy) {
            eprintln!("Could not follow up unanswered requests: {e:#}");
        }
    }
}
