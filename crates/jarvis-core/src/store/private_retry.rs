//! A private retry can share its argument list with fresh deliveries. Only the
//! worker that takes the reservation may spawn. Until then Stop can undo it.
use super::*;

#[derive(serde::Serialize, serde::Deserialize)]
enum Claim {
    Reserved { launcher: String, ids: Vec<String>, previous: Vec<String> },
    Admitted(Vec<String>),
    Returned(Vec<String>),
    Uncertain(Vec<String>),
}

// Neither a PID nor a matching batch proves that a reservation left by an
// earlier process can still be revoked by this one.
fn launcher() -> &'static str {
    static INSTANCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    INSTANCE.get_or_init(|| uuid::Uuid::new_v4().to_string())
}

fn key(member: &str) -> String {
    format!("private_retry:{member}")
}

impl Store {
    fn private_claim(&self, member: &str) -> Result<Option<Claim>> {
        self.read_meta(&key(member))?.map(|json| serde_json::from_str(&json).map_err(Into::into)).transpose()
    }

    fn forget_claim(&self, member: &str) -> Result<()> {
        self.conn.execute("DELETE FROM meta WHERE key=?1", [key(member)])?;
        Ok(())
    }

    pub(super) fn reserve_private_retry(&self, member: &str, ids: &[String], previous: &[String]) -> Result<()> {
        let claim = Claim::Reserved { launcher: launcher().into(), ids: ids.to_vec(), previous: previous.to_vec() };
        self.set_meta(&key(member), &serde_json::to_string(&claim)?)
    }

    /// Once this commits a crash may hide a successful spawn, even without a PID.
    pub(crate) fn take_private_retry(&self, member: &Member, ids: &[String], cancelled: &AtomicBool) -> Result<bool> {
        self.write(|| {
            if !matches!(self.private_claim(&member.id)?, Some(Claim::Reserved { launcher: who, ids: own, .. })
                if who == launcher() && own == ids)
                || self.held_inputs(&member.id)? != ids || crate::delegation::is_owner_stopped(self, &member.team_id)
                || cancelled.load(Ordering::SeqCst) {
                return Ok(false);
            }
            self.set_meta(&key(&member.id), &serde_json::to_string(&Claim::Admitted(ids.to_vec()))?)?;
            Ok(true)
        })
    }

    pub(crate) fn acknowledge_private_retry(&self, member: &str) -> Result<()> {
        if let Some(Claim::Uncertain(ids)) = self.private_claim(member)? {
            self.set_meta(&key(member), &serde_json::to_string(&Claim::Returned(ids))?)?;
        }
        Ok(())
    }

    /// The PID write shares this transaction. A whole-chat stop may have won
    /// since the child was registered in memory.
    pub(super) fn publish_private_retry(&self, member: &str, ids: &[String]) -> Result<bool> {
        match self.private_claim(member)? {
            Some(Claim::Admitted(own)) if own == ids => self.forget_claim(member)?,
            Some(Claim::Uncertain(own) | Claim::Returned(own) | Claim::Reserved { ids: own, .. }) if own == ids => {
                return Ok(false);
            }
            _ => {}
        }
        Ok(true)
    }

    /// Called within the whole-chat stop. True if the held work can be discarded.
    pub(crate) fn stop_private_retry(&self, member: &str) -> Result<bool> {
        let ids = self.held_inputs(member)?;
        if ids.is_empty() { return Ok(false); }
        match self.private_claim(member)? {
            Some(Claim::Reserved { launcher: who, ids: own, previous }) if who == launcher() && own == ids => {
                self.requeue(member, &ids)?;
                self.withdraw_queued(member, &previous)?;
                self.set_meta(&key(member), &serde_json::to_string(&Claim::Returned(ids))?)?;
                return Ok(true);
            }
            Some(Claim::Uncertain(own)) if own == ids => return Ok(false),
            Some(Claim::Admitted(own) | Claim::Reserved { ids: own, .. }) if own == ids => {
                self.set_meta(&key(member), &serde_json::to_string(&Claim::Uncertain(ids))?)?;
                return Ok(false);
            }
            _ => {}
        }
        let queued = self.pending_inbox(member)?;
        if self.read_runtime(member)?.status.halted() || ids.iter().all(|id| queued.iter().any(|m| m.id == *id)) {
            self.withdraw_queued(member, &ids)?;
            return Ok(true);
        }
        // An older build or an already admitted spawn. Only an explicit retry
        // may put these IDs back in the inbox, even if a new message arrives.
        self.set_meta(&key(member), &serde_json::to_string(&Claim::Uncertain(ids))?)?;
        Ok(false)
    }

    pub(crate) fn has_private_retry(&self, member: &str) -> Result<bool> {
        Ok(self.private_claim(member)?.is_some())
    }

    pub(crate) fn private_retry_needs_review(&self, member: &str) -> Result<bool> {
        Ok(matches!(self.private_claim(member)?, Some(Claim::Uncertain(ids)) if ids == self.held_inputs(member)?))
    }

    pub(super) fn release_stopped_retry(&self, member: &str, ids: &[String], previous: &[String]) -> Result<bool> {
        match self.private_claim(member)? {
            Some(Claim::Returned(own)) if own == ids => {
                self.forget_claim(member)?;
                Ok(true)
            }
            Some(Claim::Uncertain(own)) if own == ids && self.held_inputs(member)? == ids => {
                // Stop won after admission, but spawn itself failed.
                self.requeue(member, ids)?;
                self.withdraw_queued(member, previous)?;
                self.conn.execute("DELETE FROM meta WHERE key=?1", [format!("interrupted:{member}")])?;
                let team = self.member(member)?.team_id;
                if crate::supervisor::recover::is_private_interruption(&team, &self.read_runtime(member)?) {
                    self.update_runtime(member, |rt| {
                        (rt.status, rt.activity, rt.last_error) = (RunStatus::Idle, "Redo".into(), None);
                    })?;
                }
                self.forget_claim(member)?;
                Ok(true)
            }
            Some(Claim::Reserved { launcher: who, ids: own, .. }) if own == ids && who != launcher() => {
                bail!("The reservation belongs to another launch.");
            }
            Some(Claim::Reserved { ids: own, .. } | Claim::Admitted(own)) if own == ids => {
                self.forget_claim(member)?;
                Ok(false)
            }
            _ => Ok(false),
        }
    }
}
