//! Read positions are shared by the desktop and its paired devices.
//! Keep the old timestamp key for older clients. A message id preserves the
//! order of replies that arrived in the same millisecond without storing rowids.
use crate::model::{Message, USER};
use crate::store::Store;
use anyhow::{ensure, Result};
use rusqlite::{params, OptionalExtension};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Receipt {
    at: i64,
    id: Option<String>,
}

#[derive(Debug)]
pub struct UnreadReply {
    pub count: i64,
    pub from: String,
    pub text: String,
    pub at: i64,
}

#[derive(Clone, Debug)]
pub struct Change {
    team: String,
    before: Receipt,
    pub current: Receipt,
}

impl Receipt {
    pub fn load(store: &Store, team: &str) -> Result<Self> {
        Ok(Self::ordered(store, team)?.0)
    }

    fn ordered(store: &Store, team: &str) -> Result<(Self, i64)> {
        let saved = store.conn().query_row(
            "SELECT CAST(t.value AS INTEGER), m.id, m.rowid FROM meta t
             LEFT JOIN meta i ON i.key=?2
             LEFT JOIN messages m ON m.id=i.value AND m.team_id=?3
                  AND m.created_at=CAST(t.value AS INTEGER) AND m.recipient=?4 AND m.sender!=?4
             WHERE t.key=?1",
            params![format!("seen_user:{team}"), format!("seen_reply:{team}"), team, USER],
            |r| Ok((Self { at: r.get(0)?, id: r.get(1)? }, r.get::<_, Option<i64>>(2)?.unwrap_or(i64::MAX))),
        ).optional()?;
        Ok(saved.unwrap_or_default())
    }

    fn save(&self, store: &Store, team: &str) -> Result<()> {
        store.set_meta(&format!("seen_user:{team}"), &self.at.to_string())?;
        store.set_meta(&format!("seen_reply:{team}"), self.id.as_deref().unwrap_or_default())
    }

    /// The snapshot is a chronological suffix ordered by (created_at, rowid).
    pub fn unread<'a>(&self, messages: &'a [Message]) -> Vec<&'a Message> {
        let start = match &self.id {
            Some(id) => messages.iter().rposition(|m| &m.id == id).map(|pos| pos + 1)
                .unwrap_or_else(|| messages.partition_point(|m| m.created_at < self.at)),
            None => messages.partition_point(|m| m.created_at <= self.at),
        };
        messages[start..].iter().filter(|m| m.to == USER && m.from != USER && !crate::claude_import::is_history(m)).collect()
    }

    /// Count all pending replies, only loading the latest reply's body.
    /// Read together with the chat preview in the same store snapshot.
    pub fn unread_summary(store: &Store, team: &str) -> Result<Option<UnreadReply>> {
        let (seen, through) = Self::ordered(store, team)?;
        // Keep both the count and the latest row on the messages_chat index.
        // Materializing this CTE would copy the full text of every unread reply.
        let mut query = store.conn().prepare_cached(&format!(
            "WITH unread AS NOT MATERIALIZED (
                 SELECT rowid AS seq,sender,text,created_at FROM messages
                 WHERE team_id=?1 AND recipient='user' AND sender!=?2
                       AND (created_at,rowid)>(?3,?4) AND {}
             )
             SELECT (SELECT COUNT(*) FROM unread),sender,text,created_at
             FROM unread ORDER BY created_at DESC,seq DESC LIMIT 1", crate::claude_import::NOT_HISTORY,
        ))?;
        let latest = query.query_row(params![team, USER, seen.at, through], |row| {
            Ok(UnreadReply {
                count: row.get(0)?,
                from: row.get(1)?,
                text: row.get(2)?,
                at: row.get(3)?,
            })
        }).optional()?;
        Ok(latest)
    }

    /// The caller holds an IMMEDIATE transaction, so a delayed device cannot
    /// overwrite a more recent read between the comparison and the write.
    pub(crate) fn advance(store: &Store, team: &str, through: &str) -> Result<Change> {
        let candidate: Option<(i64, i64)> = store.conn().query_row(
            "SELECT created_at, rowid FROM messages
             WHERE id=?1 AND team_id=?2 AND recipient=?3 AND sender!=?3",
            params![through, team, USER], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?;
        let (at, row) = candidate.ok_or_else(|| anyhow::anyhow!("Okänt svar i samtalet."))?;
        let (before, previous_row) = Self::ordered(store, team)?;
        let current = if (at, row) > (before.at, previous_row) {
            let next = Self { at, id: Some(through.to_owned()) };
            next.save(store, team)?;
            next
        } else {
            before.clone()
        };
        Ok(Change { team: team.to_owned(), before, current })
    }

    pub fn try_advance(store: &Store, team: &str, through: &str) -> Result<Option<Change>> {
        store.try_write_now(|| Self::advance(store, team, through))
    }

    pub fn record(store: &Store, team: &str, through: Option<&str>) -> Result<()> {
        Self::record_if(store, team, through, || true).map(|_| ())
    }

    /// Check the owner's preference after waiting for the writer. A disabled
    /// companion must leave the shared read position untouched.
    pub fn record_if(
        store: &Store, team: &str, through: Option<&str>, enabled: impl FnOnce() -> bool,
    ) -> Result<bool> {
        store.write(|| {
            if !enabled() {
                return Ok(false);
            }
            if let Some(id) = through {
                Self::advance(store, team, id)?;
            } else {
                // Previous clients sent just the team id.
                let latest: Option<String> = store.conn().query_row(
                    "SELECT id FROM messages WHERE team_id=?1 AND recipient=?2 AND sender!=?2
                     ORDER BY created_at DESC, rowid DESC LIMIT 1",
                    params![team, USER], |r| r.get(0),
                ).optional()?;
                if let Some(id) = latest {
                    Self::advance(store, team, &id)?;
                }
            }
            Ok(true)
        })
    }
}

impl Change {
    pub fn advanced(&self) -> bool {
        self.before != self.current
    }

    pub fn undo(&self, store: &Store) -> Result<()> {
        store.try_interactive_write(|| {
            ensure!(Receipt::load(store, &self.team)? == self.current,
                "Samtalet har lästs igen. Det nya läskvittot sparades.");
            self.before.save(store, &self.team)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{new_id, Member, PermissionMode, Team};

    #[test]
    fn phone_unread_summary_preserves_legacy_timestamps_and_explicit_reply_ids() {
        let mut store = Store::open_in_memory().unwrap();
        let team = Team {
            id: new_id(), name: "Fixture".into(), description: String::new(),
            project_path: String::new(), permission_mode: PermissionMode::Ask,
            isolate_plugins: false, created_at: 1,
        };
        let id = &team.id;
        store.create_team(&team, &[Member::new(id, "lead", true)]).unwrap();
        let old = store.post_display_message(id, "lead", USER, "Old").unwrap();
        let first = store.post_display_message(id, "lead", USER, "First").unwrap();
        store.post_display_message(id, "lead", USER, "Latest").unwrap();
        store.post_display_message(id, USER, "lead", "Outgoing").unwrap();
        store.post_display_message(id, "lead", "team", "Internal").unwrap();
        store.conn().execute(
            "UPDATE messages SET created_at=CASE WHEN id=?1 THEN 100 ELSE 101 END", [&old.id],
        ).unwrap();
        store.set_meta(&format!("seen_user:{id}"), "100").unwrap();
        let preview = || store.read_snapshot(|s| Receipt::unread_summary(s, id)).unwrap();
        let pending = preview().unwrap();
        assert_eq!(pending.count, 2);
        assert_eq!(pending.text, "Latest");
        assert!(!Receipt::record_if(&store, id, None, || {
            assert!(!store.conn().is_autocommit(), "check the preference under the writer lock");
            false
        }).unwrap());
        assert_eq!(preview().unwrap().count, 2);
        Receipt::record(&store, id, Some(&first.id)).unwrap();
        assert_eq!(preview().unwrap().count, 1);
        Receipt::record(&store, id, None).unwrap();
        assert!(preview().is_none());
    }
}
