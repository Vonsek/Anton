//! Read positions are shared by the desktop and its paired devices.
//! Keep the old timestamp key for older clients. A message id preserves the
//! order of replies that arrived in the same millisecond without storing rowids.
use crate::model::{Message, USER};
use crate::store::Store;
use anyhow::{ensure, Result};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Receipt {
    at: i64,
    id: Option<String>,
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
        messages[start..].iter().filter(|m| m.to == USER && m.from != USER).collect()
    }

    /// The caller holds an IMMEDIATE transaction, so a delayed device cannot
    /// overwrite a more recent read between the comparison and the write.
    fn advance(store: &Store, team: &str, through: &str) -> Result<Change> {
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
        let tx = Transaction::new_unchecked(store.conn(), TransactionBehavior::Immediate)?;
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
        tx.commit()?;
        Ok(())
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
