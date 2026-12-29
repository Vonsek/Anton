//! Runs the next step of a change Anton makes to himself, one at a time in the background.
use super::*;
use crate::selfbuild::{changes, release, source, steps};
use std::cell::Cell;

const EVERY: Duration = Duration::from_secs(15);

impl Supervisor {
    pub(super) fn drive_self_change(&self, s: &Store) -> Result<()> {
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.self_change_busy || !inner.launched.iter().any(|id| crate::assistant::is_direct(id))
                || inner.self_change_at.is_some_and(|last| last.elapsed() < EVERY) {
                return Ok(());
            }
            inner.self_change_at = Some(Instant::now());
        }
        if crate::monitor::anton_paused(s)? || !changes::due(s)? { return Ok(()); }
        self.inner.lock().unwrap().self_change_busy = true;
        let sup = self.clone();
        self.spawn_worker(move || {
            if let Err(e) = sup.self_change_step() { eprintln!("Self change: {e:#}"); }
            sup.inner.lock().unwrap().self_change_busy = false;
        });
        Ok(())
    }

    fn self_change_step(&self) -> Result<()> {
        let s = self.store()?;
        let now = now_ms();
        changes::notice(&s, &learning_db_path_for(&self.data_dir).0, now)?;
        let Some(c) = changes::current(&s)? else { return release::sweep(&s) };
        let watch = self.store()?;
        let checked = Cell::new(Instant::now());
        // A stop by the owner, or closing Anton, ends a test or build within seconds.
        let alive = || {
            if self.inner.lock().unwrap().shutting_down { return false; }
            if checked.get().elapsed() < Duration::from_secs(2) { return true; }
            checked.set(Instant::now());
            changes::get(&watch, c.id).is_ok_and(|now| now.state == c.state)
        };
        let main = match source::status(&s) { source::Source::Ready(dir, _) => dir, _ => PathBuf::new() };
        let run = steps::approved_tools(&s, &main, &alive);
        match steps::advance(&s, &self.data_dir, &run) {
            Ok(false) => Ok(()),
            Ok(true) => self.halt_self_change(&s),
            // Shown to the owner, and tried again in a while instead of every few seconds.
            Err(e) => { changes::trouble(&s, c.id, &e)?; Err(e) }
        }
    }

    fn halt_self_change(&self, s: &Store) -> Result<()> {
        let Some(team) = crate::selfbuild::find_team(s)? else { return Ok(()) };
        for m in s.members(&team.id)? {
            if self.is_running(&m.id) { self.interrupt_with_reason(&m.id, "Ändringen är stoppad", false)?; }
            // Also what the owner stopped earlier. Nobody goes on with a change that is over.
            recover::drop_held(s, &m.id)?;
        }
        Ok(())
    }

    /// The owner stops a change. Its agents and builds end, and nothing is installed.
    pub fn stop_self_change(&self, id: i64) -> Result<()> {
        let s = self.store()?;
        changes::stop(&s, id)?;
        self.halt_self_change(&s)
    }
}
