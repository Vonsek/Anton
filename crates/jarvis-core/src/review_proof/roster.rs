//! Member edits and imports can change the reviewer without using the
//! subscription picker. Reconcile test evidence in the same write as the
//! roster so an old verdict cannot slip in between the two changes.
use crate::{
    adaptive,
    model::{new_id, now_ms, Provider},
    store::Store,
};
use anyhow::Result;
use rusqlite::{params, Transaction, TransactionBehavior};

#[derive(PartialEq)]
struct Reviewer {
    id: String,
    provider: Provider,
    account: Option<String>,
    model: String,
}

fn assigned(s: &Store, team: &str) -> Result<Option<Reviewer>> {
    let Some(member) = s.member_by_name(team, "reviewer")? else { return Ok(None) };
    let lead = s.lead(team)?;
    if member.is_lead || !adaptive::managed(&lead.prompt)
        || lead.provider != member.provider || !adaptive::SERVICES.contains(&member.provider)
    {
        return Ok(None);
    }
    Ok(Some(Reviewer {
        id: member.id,
        provider: member.provider,
        account: member.account_id,
        model: member.model,
    }))
}

/// Board edits can continue between removing and replacing a reviewer.
/// Installing the replacement opens a fresh round for pending reviews.
pub(crate) fn has_reviewer(s: &Store, team: &str) -> Result<bool> {
    Ok(assigned(s, team)?.is_some())
}

pub(crate) fn edit<T>(s: &Store, team: &str, change: impl FnOnce() -> Result<T>) -> Result<T> {
    let tx = s.conn().is_autocommit().then(|| {
        Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)
    }).transpose()?;
    let before = assigned(s, team)?;
    let result = change()?;
    let after = assigned(s, team)?;
    if before != after {
        reset(s, team, after)?;
    }
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok(result)
}

pub(crate) fn account_removed(s: &Store, team: &str) -> Result<()> {
    if let Some(reviewer) = assigned(s, team)? {
        reset(s, team, Some(reviewer))?;
    }
    Ok(())
}

fn reset(s: &Store, team: &str, reviewer: Option<Reviewer>) -> Result<()> {
    let db = s.conn();
    db.execute("DELETE FROM meta WHERE key=?1", [super::automatic::queue_key(team)])?;
    for task in s.pending_reviews(team)? {
        super::reviewer_changed(s, &task)?;
        let Some(current) = &reviewer else { continue };
        s.add_comment(&task.id, "[review]", "A new review is required after a reviewer change.")?;
        let id = new_id();
        db.execute(
            "INSERT INTO messages(id,team_id,sender,recipient,text,created_at)
             VALUES(?1,?2,'lead','reviewer',?3,?4)",
            params![id, team, format!("Review #{} after a reviewer change. Inspect the diff and run tests.", task.number), now_ms()],
        )?;
        db.execute(
            "INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)",
            params![id, current.id],
        )?;
    }
    Ok(())
}
