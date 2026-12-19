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

impl Supervisor {
    pub(super) fn dispatch_review_lab(&self, s: &Store, team: &Team) -> Result<()> {
        let Some(job) = automatic::queued(s, &team.id)? else {
            return Ok(());
        };
        if !crate::delegation::can_auto_start(s, &team.id)?
            || !self.resources.lock().unwrap().admit_heavy()
        {
            return Ok(());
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
                return Ok(());
            }
        }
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
