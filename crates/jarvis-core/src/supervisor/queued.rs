//! Projects and threads that Anton starts by himself. A new checkout of a large project takes
//! minutes, so a start runs beside the scheduler and every other conversation goes on.
use super::*;

/// More starts than this at once would only wait for the same disk.
pub(super) const AT_ONCE: usize = 3;

/// The place of one start. It is free again when the start has ended, also after a crash.
struct Place {
    sup: Supervisor,
    team: String,
}

impl Drop for Place {
    fn drop(&mut self) {
        self.sup.inner.lock().unwrap().starting.remove(&self.team);
    }
}

impl Supervisor {
    pub(super) fn start_queued(&self, s: &Store) -> Result<()> {
        let direct = self.launched_teams().iter().any(|id| crate::assistant::is_direct(id));
        for id in crate::delegation::requested_starts(s)? {
            // A project waits until Anton himself runs. A conversation with the owner does not.
            if !direct && !crate::assistant::is_direct(&id) {
                continue;
            }
            // Its stop counts until that start is done, and the request can be for after it.
            if self.inner.lock().unwrap().launching.contains_key(&id) {
                continue;
            }
            if self.is_launched(&id) || crate::delegation::is_owner_stopped(s, &id) {
                self.claim_queued_start(s, &id)?;
                continue;
            }
            // The owner can bring the thread back, and its work then goes on.
            if crate::threads::archived(s, &id) {
                continue;
            }
            {
                let mut inner = self.inner.lock().unwrap();
                // The request is saved, so the new version starts what an update holds back.
                if inner.shutting_down || inner.draining || inner.starting.len() >= AT_ONCE
                    || inner.relaunching.contains_key(&id)
                    || !inner.starting.insert(id.clone()) {
                    continue;
                }
            }
            let place = Place { sup: self.clone(), team: id };
            self.spawn_worker(move || place.start());
        }
        Ok(())
    }
}

impl Place {
    fn start(self) {
        let start = || self.sup.launch_checked(&self.team, LaunchOptions::default(), LaunchIntent::Queued, None);
        match crate::background::caught(start) {
            // The next pass starts the first turn and takes the request away.
            Ok(_) => if self.sup.is_launched(&self.team) { self.sup.signal_work() },
            Err(e) => if let Err(e) = self.failed(&e) {
                eprintln!("Could not tell about the start of {}: {e:#}", self.team);
            }
        }
    }

    /// Tells the owner once. A start that only met somebody else's work stays queued.
    fn failed(&self, why: &anyhow::Error) -> Result<()> {
        let text = format!("{why:#}");
        if crate::store::is_busy_anyhow(why) || workspace::in_use(why)
            || self.sup.inner.lock().unwrap().start_ended(&self.team, true) {
            return Ok(());
        }
        let s = self.sup.store()?;
        s.write(|| {
            if !self.sup.claim_queued_start(&s, &self.team)? {
                return Ok(());
            }
            let name = s.team(&self.team).map(|t| t.name).unwrap_or_else(|_| self.team.clone());
            s.post_display_message(&crate::threads::origin_of_team(&s, &self.team)?, crate::assistant::NAME, USER,
                &format!("Jag kunde inte starta {name}. Uppdraget ligger kvar i kön. {text}"))?;
            Ok(())
        })
    }
}
