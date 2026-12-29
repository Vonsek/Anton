//! Why queued work has not started. The owner sees the reason instead of "Ready", the work goes on by
//! itself later, and one button helps now. A new reason needs all three, and a place in `ALL`.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waiting {
    /// Goes on with a new month or a higher budget.
    MonthBudget,
    /// Several turns in a row failed. The next try is a few minutes away.
    Failures,
    /// Codex has not said yet whether it runs Anton's check before every call.
    Codex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Help {
    OpenBudget,
    /// `Supervisor::try_now`
    TryNow,
}

impl Waiting {
    pub const ALL: [Waiting; 3] = [Waiting::MonthBudget, Waiting::Failures, Waiting::Codex];

    /// Saved as the agent's activity.
    pub const fn text(self) -> &'static str {
        match self {
            Waiting::MonthBudget => "Väntar på månadsbudgeten",
            Waiting::Failures => "Väntar en stund efter flera fel",
            Waiting::Codex => "Väntar på svar från Codex",
        }
    }

    pub const fn goes_on(self) -> &'static str {
        match self {
            Waiting::MonthBudget => "Arbetet fortsätter av sig självt när budgeten höjs eller en ny månad börjar.",
            Waiting::Failures => "Arbetet provas igen av sig självt inom fem minuter.",
            Waiting::Codex => "Arbetet börjar av sig självt när Codex har svarat, senast om tio minuter.",
        }
    }

    pub const fn help(self) -> Help {
        match self {
            Waiting::MonthBudget => Help::OpenBudget,
            Waiting::Failures | Waiting::Codex => Help::TryNow,
        }
    }

    pub fn of(rt: &MemberRuntime) -> Option<Self> {
        Self::ALL.into_iter().find(|w| rt.status == RunStatus::Idle && rt.activity == w.text())
    }
}

/// An error or a pause that this work waits behind says more, and its retry depends on it.
fn says_more(rt: &MemberRuntime) -> bool {
    rt.status.halted() && !stopped_by_budget(rt)
}

/// An agent that has never had a turn is offline, and the reason is only shown for one that is idle.
fn shows(rt: &mut MemberRuntime, why: Waiting) {
    rt.status = RunStatus::Idle;
    rt.activity = why.text().into();
    rt.last_error = None;
}

impl Supervisor {
    pub(super) fn put_off(&self, s: &Store, m: &Member, why: Waiting) -> Result<StartResult> {
        let rt = s.runtime(&m.id);
        if !says_more(&rt) && Waiting::of(&rt) != Some(why) {
            s.update_runtime_quietly(&m.id, |r| {
                // The owner can pause the agent in between.
                if says_more(r) {
                    return;
                }
                shows(r, why);
            })?;
        }
        Ok(StartResult::Deferred)
    }

    /// The settings that put Anton's check in front of every call in Codex, empty when Codex does not take them.
    /// It waits for Codex, so never on the scheduler's thread. `None` when the turn was stopped meanwhile.
    pub(super) fn codex_check(&self, s: &Store, m: &Member, cli: &CliCommand, account: Option<&str>, cancelled: &AtomicBool) -> Result<Option<Vec<String>>> {
        let (start, mut told) = (Instant::now(), false);
        loop {
            if cancelled.load(Ordering::SeqCst) {
                return Ok(None);
            }
            if let Some(settings) = crate::gate::calls::codex_settings(cli, &self.mcp_exe, account) {
                return Ok(Some(settings));
            }
            // Mostly it answers in a few seconds, and a reason that comes and goes says nothing.
            if !told && start.elapsed() > Duration::from_secs(5) {
                let _ = s.update_runtime_quietly(&m.id, |r| if !says_more(r) && !cancelled.load(Ordering::SeqCst) {
                    shows(r, Waiting::Codex);
                });
                told = true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The owner does not want to wait for the next try after several failures, or for a Codex that does not answer.
    pub fn try_now(&self, team: &str) -> Result<()> {
        crate::gate::calls::ask_again();
        let s = self.store()?;
        s.retry_write(|| {
            s.conn().execute("UPDATE org_run_brakes SET next_probe_at=0 WHERE team_id=?1 AND state='open'", [team])?;
            Ok(())
        })
    }
}
