//! Work that a limit or a silent service cut off after it had started. It goes on by itself when an
//! account has room, or once at once after silence, through the same guarded prompt as the owner's click. Every other interruption stays manual.
//! This is only the record. `accounts` decides when and where the work can go on.

use super::Store;
use crate::model::{Member, MemberRuntime, RunStatus};
use anyhow::Result;

fn key(member: &str) -> String {
    format!("limit_held:{member}")
}

/// Stored with the messages of the turn, so a restart of Anton keeps the reason and a newer turn
/// makes it void.
pub(super) fn save(s: &Store, member: &str, ids: &[String], now: i64, silent: bool) -> Result<()> {
    s.set_meta(&key(member), &serde_json::to_string(&(now, ids, silent))?)
}

fn load(s: &Store, member: &str) -> Result<Option<(i64, bool)>> {
    let Some((at, ids, silent)) = s.get_meta(&key(member))
        .and_then(|raw| serde_json::from_str::<(i64, Vec<String>, bool)>(&raw).ok()) else {
        return Ok(None);
    };
    Ok((!ids.is_empty() && s.held_inputs(member)? == ids).then_some((at, silent)))
}

/// The wait goes on with only `ids`. Call it before the held messages change.
pub(super) fn narrow(s: &Store, member: &str, ids: &[String]) -> Result<()> {
    match load(s, member)? {
        Some((at, silent)) => save(s, member, ids, at, silent),
        None => Ok(()),
    }
}

/// The owner stopped the agent, so nothing goes on by itself.
pub(super) fn forget(s: &Store, member: &str) -> Result<()> {
    s.retry_write(|| {
        s.conn().execute("DELETE FROM meta WHERE key=?1", [key(member)])?;
        Ok(())
    })
}

/// The cut-off work waits and goes on by itself.
pub(crate) fn waits(s: &Store, member: &str) -> Result<bool> {
    Ok(load(s, member)?.is_some())
}

/// When the work was cut off, and whether silence did it. None when nothing may go on by itself.
/// `accounts::route` decides whether an account can take it now.
pub(super) fn cut_off(s: &Store, m: &Member, rt: &MemberRuntime) -> Result<Option<(i64, bool)>> {
    if rt.status != RunStatus::Error || !crate::delegation::can_auto_start(s, &m.team_id)? {
        return Ok(None);
    }
    load(s, &m.id)
}
