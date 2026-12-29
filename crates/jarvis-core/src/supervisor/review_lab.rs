//! The persistent queue owns waiting requests. Take one short-lived permit only
//! when the machine can admit work. Never retain the shared lock during a test.
use super::*;
use crate::{
    resources::{AcquireOutcome, JobClass},
    review_proof::automatic,
};

struct LabSlot {
    supervisor: Supervisor,
    lease: Option<String>,
}

impl Drop for LabSlot {
    fn drop(&mut self) {
        if let Some(id) = self.lease.take() {
            self.supervisor.release_resource(&id);
        }
        self.supervisor.inner.lock().unwrap().lab_busy = false;
    }
}

/// Longer between two tries than this means that Anton was closed or the computer slept.
const NOT_RUNNING_MS: i64 = 5 * 60_000;

/// How long the computer has been too busy for one queued test.
pub(super) struct LabWait {
    round: String,
    since: i64,
    last: i64,
}

impl Supervisor {
    pub(super) fn dispatch_review_lab(&self, s: &Store, team: &Team) -> Result<()> {
        self.dispatch_review_lab_at(s, team, now_ms())
    }

    /// There was no place for the test now. After hours of that the reviewer goes on without it.
    fn put_off_lab(&self, s: &Store, team: &str, job: &automatic::Job, now: i64) -> Result<()> {
        let since = {
            let mut inner = self.inner.lock().unwrap();
            let fresh = || LabWait { round: job.round.clone(), since: now, last: now };
            let wait = inner.lab_waits.entry(team.to_owned()).or_insert_with(fresh);
            if wait.round != job.round || now - wait.last > NOT_RUNNING_MS {
                *wait = fresh();
            }
            wait.last = now;
            wait.since
        };
        if now - since <= automatic::MAX_WAIT_MS {
            return Ok(());
        }
        self.inner.lock().unwrap().lab_waits.remove(team);
        job.give_up(s, team)
    }

    pub(super) fn dispatch_review_lab_at(&self, s: &Store, team: &Team, now: i64) -> Result<()> {
        let Some(job) = automatic::queued(s, &team.id)? else {
            return Ok(());
        };
        if !crate::delegation::can_auto_start(s, &team.id)? {
            return Ok(());
        }
        if self.inner.lock().unwrap().lab_busy {
            return Ok(());
        }
        let room = self.resources.lock().unwrap().admit_heavy();
        if !room {
            return self.put_off_lab(s, &team.id, &job, now);
        }
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.lab_busy || !inner.launched.contains(&team.id) {
                return Ok(());
            }
            inner.lab_busy = true;
        }
        let mut slot = LabSlot {
            supervisor: self.clone(),
            lease: None,
        };
        match self.claim_or_request_resource(
            &team.name,
            "@review-lab",
            JobClass::Tests,
            "Project review",
        ) {
            AcquireOutcome::Granted(lease) => slot.lease = Some(lease.id),
            AcquireOutcome::Queued { id, .. } => {
                self.release_resource(&id);
                return self.put_off_lab(s, &team.id, &job, now);
            }
        }
        self.inner.lock().unwrap().lab_waits.remove(&team.id);
        let id = team.id.clone();
        self.spawn_worker(move || {
            let sup = &slot.supervisor;
            if sup.is_launched(&id) {
                if let Err(e) = sup
                    .store()
                    .and_then(|store| job.run(&store, &id, &sup.data_dir, || sup.is_launched(&id)))
                {
                    eprintln!("Review lab {id}: {e:#}");
                }
            }
        });
        Ok(())
    }
}
