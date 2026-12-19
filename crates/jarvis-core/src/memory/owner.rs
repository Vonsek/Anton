//! Shared-memory actions from the owner's editor. A false result means the
//! displayed note changed or disappeared and the editor should refresh.
use super::{memory_from_row, Memory, COLS};
use crate::model::USER;
use crate::store::Store;
use anyhow::Result;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior};

fn if_current(store: &Store, shown: &Memory, apply: impl Fn() -> Result<bool>) -> Result<bool> {
    store.retry_write(|| {
        // Take the writer lock before checking. A change can arrive while a
        // background save waits, even within the same timestamp tick.
        let tx = Transaction::new_unchecked(store.conn(), TransactionBehavior::Immediate)?;
        let current = tx
            .query_row(
                &format!("SELECT {COLS} FROM memories WHERE id=?1 AND active=1"),
                [&shown.id],
                memory_from_row,
            )
            .optional()?;
        if current.as_ref() != Some(shown) {
            return Ok(false);
        }
        // The existing mutations use this same connection and transaction.
        let changed = apply()?;
        tx.commit()?;
        Ok(changed)
    })
}

pub fn correct(store: &Store, shown: &Memory, text: &str) -> Result<bool> {
    if_current(store, shown, || {
        super::correct(store, &shown.id, text, USER)
    })
}

pub fn pin(store: &Store, shown: &Memory, pinned: bool) -> Result<bool> {
    if_current(store, shown, || super::pin(store, &shown.id, pinned))
}

pub fn forget(store: &Store, shown: &Memory) -> Result<bool> {
    if_current(store, shown, || super::forget_id(store, &shown.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory as shared;
    use rusqlite::params;
    use std::time::Duration;

    fn editor() -> (tempfile::TempDir, Store, Store, Memory) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.db");
        let other = Store::open(&path).unwrap();
        shared::remember(&other, "First preference", "lead").unwrap();
        let id = shared::all(&other).unwrap().remove(0).id;
        shared::correct(&other, &id, "Displayed preference", USER).unwrap();
        let reader = Store::open_reader(&path, Duration::from_secs(1)).unwrap();
        let shown = shared::search(&reader, "Displayed").unwrap().remove(0);
        let worker = Store::open_delivery(&path, Default::default()).unwrap();
        (dir, other, worker, shown)
    }

    #[test]
    fn same_millisecond_correction_rejects_an_older_draft() {
        let (_dir, other, worker, shown) = editor();
        shared::correct(&other, &shown.id, "Latest preference", USER).unwrap();
        // Model two edits landing in the same tick without depending on timer granularity.
        other
            .conn()
            .execute(
                "UPDATE memories SET updated_at=?2, corrected_at=?3 WHERE id=?1",
                params![shown.id, shown.updated_at, shown.corrected_at],
            )
            .unwrap();
        let latest = Memory {
            text: "Latest preference".into(),
            ..shown.clone()
        };
        assert_eq!(shared::all(&other).unwrap(), [latest.clone()]);
        assert!(!correct(&worker, &shown, "Stale draft").unwrap());
        assert_eq!(shared::search(&other, "Latest").unwrap(), [latest.clone()]);
        assert!(shared::search(&other, "Stale").unwrap().is_empty());
        assert!(correct(&worker, &latest, "Reviewed draft").unwrap());
        let current = shared::why(&other, &shown.id).unwrap().remove(0);
        assert_eq!(current.text, "Reviewed draft");
        assert_eq!(current.corrected_by.as_deref(), Some(USER));
        assert_eq!(current.source_who, "lead");
    }

    #[test]
    fn pin_rejects_a_note_corrected_after_display() {
        let (_dir, other, worker, shown) = editor();
        shared::correct(&other, &shown.id, "New meaning", USER).unwrap();
        let current = shared::all(&other).unwrap().remove(0);
        assert!(!pin(&worker, &shown, true).unwrap());
        assert_eq!(shared::all(&other).unwrap(), [current.clone()]);
        assert!(pin(&worker, &current, true).unwrap());
        assert!(shared::all(&other).unwrap()[0].pinned);
    }

    #[test]
    fn forget_rejects_a_concurrent_pin_with_the_same_timestamp() {
        let (_dir, other, worker, shown) = editor();
        shared::pin(&other, &shown.id, true).unwrap();
        other
            .conn()
            .execute(
                "UPDATE memories SET updated_at=?2 WHERE id=?1",
                params![shown.id, shown.updated_at],
            )
            .unwrap();
        let pinned = Memory {
            pinned: true,
            ..shown.clone()
        };
        assert_eq!(shared::all(&other).unwrap(), [pinned.clone()]);
        assert!(!forget(&worker, &shown).unwrap());
        assert_eq!(shared::all(&other).unwrap(), [pinned.clone()]);
        assert!(forget(&worker, &pinned).unwrap());
        assert!(shared::search(&other, "Displayed").unwrap().is_empty());
    }

    #[test]
    fn missing_note_is_never_reported_as_a_successful_edit() {
        let (_dir, other, worker, shown) = editor();
        shared::forget_id(&other, &shown.id).unwrap();
        assert!(!correct(&worker, &shown, "Too late").unwrap());
        assert!(!pin(&worker, &shown, true).unwrap());
        assert!(!forget(&worker, &shown).unwrap());
        assert!(shared::all(&other).unwrap().is_empty());
    }
}
