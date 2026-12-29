//! Learning event collection for Jarvis (step 8b).
//!
//! Collects numeric outcomes into a separate SQLite database on H: (or a fallback folder
//! when H: is missing). This crate only records events; it does not learn or act on them.

use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Default history retention: 12 months.
pub const RETENTION_MS: i64 = 365 * 24 * 60 * 60 * 1000;
/// Default database size cap.
pub const MAX_DB_BYTES: u64 = 200 * 1024 * 1024;
/// Syswatch samples are stored at most this often (one per minute).
pub const SYS_SAMPLE_INTERVAL_MS: i64 = 60_000;

pub const KIND_TURN: &str = "turn";
pub const KIND_TASK: &str = "task";
pub const KIND_SYS: &str = "sys";

/// A single learning event. Every field is a number, an opaque id or a short enum value;
/// there are deliberately no prompt, message, file or path fields.
#[derive(Debug, Clone, PartialEq)]
pub struct LearnEvent {
    pub ts: i64,
    pub kind: String,
    pub team_id: Option<String>,
    pub member_id: Option<String>,
    pub role: Option<String>,
    pub task_id: Option<String>,
    pub task_number: Option<i64>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub tier: Option<i64>,
    pub mode: Option<String>,
    pub task_kind: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cost_usd: Option<f64>,
    pub latency_ms: Option<i64>,
    pub outcome: Option<String>,
    pub error_kind: Option<String>,
    pub retries: Option<i64>,
    pub reviewer_verdict: Option<String>,
    pub quota_pct: Option<i64>,
    pub guard_wait_ms: Option<i64>,
    pub start_cpu_pct: Option<f64>,
    pub end_cpu_pct: Option<f64>,
    pub start_ram_free_mb: Option<i64>,
    pub end_ram_free_mb: Option<i64>,
    pub start_disk_busy_pct: Option<f64>,
    pub end_disk_busy_pct: Option<f64>,
    pub start_k_free_gb: Option<f64>,
    pub end_k_free_gb: Option<f64>,
    pub from_status: Option<String>,
    pub to_status: Option<String>,
    pub cpu_pct: Option<f64>,
    pub ram_used_mb: Option<i64>,
    pub ram_total_mb: Option<i64>,
    pub disk_free_gb: Option<f64>,
    pub disk_busy_pct: Option<f64>,
    pub gpu_util_pct: Option<f64>,
    pub gpu_mem_used_mb: Option<i64>,
    pub gpu_mem_total_mb: Option<i64>,
    pub gpu_temp_c: Option<f64>,
}

impl Default for LearnEvent {
    fn default() -> Self {
        Self {
            ts: now_ms(),
            kind: String::new(),
            team_id: None,
            member_id: None,
            role: None,
            task_id: None,
            task_number: None,
            provider: None,
            model: None,
            effort: None,
            tier: None,
            mode: None,
            task_kind: None,
            input_tokens: None,
            output_tokens: None,
            cost_usd: None,
            latency_ms: None,
            outcome: None,
            error_kind: None,
            retries: None,
            reviewer_verdict: None,
            quota_pct: None,
            guard_wait_ms: None,
            start_cpu_pct: None,
            end_cpu_pct: None,
            start_ram_free_mb: None,
            end_ram_free_mb: None,
            start_disk_busy_pct: None,
            end_disk_busy_pct: None,
            start_k_free_gb: None,
            end_k_free_gb: None,
            from_status: None,
            to_status: None,
            cpu_pct: None,
            ram_used_mb: None,
            ram_total_mb: None,
            disk_free_gb: None,
            disk_busy_pct: None,
            gpu_util_pct: None,
            gpu_mem_used_mb: None,
            gpu_mem_total_mb: None,
            gpu_temp_c: None,
        }
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Resolves the learning database path. `shared_root` is the configured Jarvis storage root
/// (for example `R:\Storage` from the storage-root setting), and is only passed for the
/// installed production data dir; every other data dir stays inside itself.
/// Returns `(path, used_fallback)` where `used_fallback` is true only when the shared
/// storage root was configured but missing/unusable.
pub fn resolve_db_path_in(data_dir: &Path, shared_root: Option<&Path>) -> (PathBuf, bool) {
    match shared_root {
        Some(root) if root.is_dir() => (root.join("Learning").join("learn.db"), false),
        Some(_) => (data_dir.join("learning").join("learn.db"), true),
        None => (data_dir.join("learning").join("learn.db"), false),
    }
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS learn_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts INTEGER NOT NULL,
  kind TEXT NOT NULL,
  team_id TEXT,
  member_id TEXT,
  role TEXT,
  task_id TEXT,
  task_number INTEGER,
  provider TEXT,
  model TEXT,
  effort TEXT,
  tier INTEGER,
  mode TEXT,
  task_kind TEXT,
  input_tokens INTEGER,
  output_tokens INTEGER,
  cost_usd REAL,
  latency_ms INTEGER,
  outcome TEXT,
  error_kind TEXT,
  retries INTEGER,
  reviewer_verdict TEXT,
  quota_pct INTEGER,
  guard_wait_ms INTEGER,
  start_cpu_pct REAL,
  end_cpu_pct REAL,
  start_ram_free_mb INTEGER,
  end_ram_free_mb INTEGER,
  start_disk_busy_pct REAL,
  end_disk_busy_pct REAL,
  start_k_free_gb REAL,
  end_k_free_gb REAL,
  from_status TEXT,
  to_status TEXT,
  cpu_pct REAL,
  ram_used_mb INTEGER,
  ram_total_mb INTEGER,
  disk_free_gb REAL,
  disk_busy_pct REAL,
  gpu_util_pct REAL,
  gpu_mem_used_mb INTEGER,
  gpu_mem_total_mb INTEGER,
  gpu_temp_c REAL
);
CREATE INDEX IF NOT EXISTS learn_events_ts ON learn_events(ts);
CREATE INDEX IF NOT EXISTS learn_events_kind_ts ON learn_events(kind, ts);
CREATE INDEX IF NOT EXISTS learn_events_task ON learn_events(task_id);
CREATE TABLE IF NOT EXISTS learn_task_receipts (
    event_id INTEGER PRIMARY KEY,
    source_id BLOB NOT NULL UNIQUE
);
CREATE TRIGGER IF NOT EXISTS purge_task_receipt AFTER DELETE ON learn_events
WHEN OLD.kind='task' BEGIN
    DELETE FROM learn_task_receipts WHERE event_id=OLD.id;
END;
"#;

/// Columns that must exist; used by tests to prove the privacy shape (numbers/ids/enums only).
pub const COLUMNS: &[&str] = &[
    "id", "ts", "kind", "team_id", "member_id", "role", "task_id", "task_number",
    "provider", "model", "effort", "tier", "mode", "task_kind", "input_tokens",
    "output_tokens", "cost_usd", "latency_ms", "outcome", "error_kind", "retries",
    "reviewer_verdict", "quota_pct", "guard_wait_ms", "start_cpu_pct", "end_cpu_pct",
    "start_ram_free_mb", "end_ram_free_mb", "start_disk_busy_pct", "end_disk_busy_pct",
    "start_k_free_gb", "end_k_free_gb", "from_status", "to_status", "cpu_pct",
    "ram_used_mb", "ram_total_mb", "disk_free_gb", "disk_busy_pct", "gpu_util_pct",
    "gpu_mem_used_mb", "gpu_mem_total_mb", "gpu_temp_c",
];

pub struct LearnStore {
    conn: Connection,
    path: PathBuf,
    retention_ms: i64,
    max_bytes: u64,
}

/// Converts SQLite page counts to live bytes without any signed-to-unsigned wrap. Returns
/// `None` when the values are inconsistent (for example freelist > page_count) or invalid;
/// callers treat `None` as "unknown size" and skip the cap-prune pass instead of deleting.
fn logical_size_from_counts(page_count: i64, freelist: i64, page_size: i64) -> Option<u64> {
    let pages = u64::try_from(page_count).ok()?;
    let free = u64::try_from(freelist).ok()?;
    let page_size = u64::try_from(page_size).ok().filter(|s| *s > 0)?;
    let live = pages.checked_sub(free)?;
    live.checked_mul(page_size)
}

impl LearnStore {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_limits(path, RETENTION_MS, MAX_DB_BYTES)
    }

    pub fn open_with_limits(path: &Path, retention_ms: i64, max_bytes: u64) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("skapa inlärningsmapp {}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("öppna inlärningsdatabas {}", path.display()))?;
        conn.busy_timeout(Duration::from_millis(250))?;
        conn.execute_batch(
            "PRAGMA auto_vacuum=INCREMENTAL;
             PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;",
        )?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn, path: path.to_path_buf(), retention_ms, max_bytes })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn record(&mut self, event: &LearnEvent) -> Result<i64> {
        self.record_with_clock(event, now_ms)
    }

    fn record_with_clock(&mut self, event: &LearnEvent, clock: impl FnOnce() -> i64) -> Result<i64> {
        let id = self.insert_event(event)?;
        self.prune_after_insert(clock());
        Ok(id)
    }

    /// The caller can die after this commit but before acknowledging its
    /// board row. A replay must not add another verdict or increment retries.
    pub fn record_task_once(&mut self, source_id: &[u8], mut event: LearnEvent) -> Result<()> {
        anyhow::ensure!(source_id.len() == 16 && event.kind == KIND_TASK, "Invalid task receipt");
        let task = event.task_id.as_deref().context("Missing task ID")?;
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn, rusqlite::TransactionBehavior::Immediate,
        )?;
        let seen: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM learn_task_receipts WHERE source_id=?1)",
            [source_id], |r| r.get(0),
        )?;
        if seen {
            return Ok(());
        }
        let rejected = event.reviewer_verdict.as_deref() == Some("changes_requested");
        event.retries = Some(self.task_rejections(task)? + i64::from(rejected));
        let id = self.insert_event(&event)?;
        tx.execute(
            "INSERT INTO learn_task_receipts(event_id,source_id) VALUES(?1,?2)",
            params![id, source_id],
        )?;
        tx.commit()?;
        self.prune_after_insert(now_ms());
        Ok(())
    }

    fn insert_event(&self, event: &LearnEvent) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO learn_events (
                ts, kind, team_id, member_id, role, task_id, task_number, provider, model,
                effort, tier, mode, task_kind, input_tokens, output_tokens, cost_usd,
                latency_ms, outcome, error_kind, retries, reviewer_verdict, quota_pct,
                guard_wait_ms, start_cpu_pct, end_cpu_pct, start_ram_free_mb, end_ram_free_mb,
                start_disk_busy_pct, end_disk_busy_pct, start_k_free_gb, end_k_free_gb,
                from_status, to_status, cpu_pct, ram_used_mb, ram_total_mb, disk_free_gb,
                disk_busy_pct, gpu_util_pct, gpu_mem_used_mb, gpu_mem_total_mb, gpu_temp_c
             ) VALUES (
                ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,
                ?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36,?37,?38,?39,?40,?41,?42
             )",
            params![
                event.ts,
                event.kind,
                event.team_id,
                event.member_id,
                event.role,
                event.task_id,
                event.task_number,
                event.provider,
                event.model,
                event.effort,
                event.tier,
                event.mode,
                event.task_kind,
                event.input_tokens,
                event.output_tokens,
                event.cost_usd,
                event.latency_ms,
                event.outcome,
                event.error_kind,
                event.retries,
                event.reviewer_verdict,
                event.quota_pct,
                event.guard_wait_ms,
                event.start_cpu_pct,
                event.end_cpu_pct,
                event.start_ram_free_mb,
                event.end_ram_free_mb,
                event.start_disk_busy_pct,
                event.end_disk_busy_pct,
                event.start_k_free_gb,
                event.end_k_free_gb,
                event.from_status,
                event.to_status,
                event.cpu_pct,
                event.ram_used_mb,
                event.ram_total_mb,
                event.disk_free_gb,
                event.disk_busy_pct,
                event.gpu_util_pct,
                event.gpu_mem_used_mb,
                event.gpu_mem_total_mb,
                event.gpu_temp_c,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    fn prune_after_insert(&mut self, now: i64) {
        if let Err(error) = self.prune_at(now) {
            eprintln!("Learning event recorded, retention failed: {error}");
        }
    }

    /// Counts previous rejected-review events for a task (used for its retry counter).
    pub fn task_rejections(&self, task_id: &str) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM learn_events WHERE task_id=?1 AND reviewer_verdict='changes_requested'",
            [task_id],
            |r| r.get(0),
        )?)
    }

    pub fn count(&self) -> Result<i64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM learn_events", [], |r| r.get(0))?)
    }

    pub fn has_task(&self, task_id: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM learn_events WHERE task_id=?1)",
            [task_id],
            |r| r.get::<_, i64>(0),
        )? != 0)
    }

    /// Logical bytes currently used by live pages: `(page_count - freelist_count) * page_size`.
    /// This drops immediately after DELETE even before incremental vacuum/checkpoint, so the
    /// size cap loop cannot keep deleting until the table is empty in WAL mode.
    fn logical_size_bytes(&self) -> Option<u64> {
        // One SELECT snapshot for all three values, so they cannot come from different moments.
        let (page_count, freelist, page_size): (i64, i64, i64) = self
            .conn
            .query_row(
                "SELECT (SELECT page_count FROM pragma_page_count()),
                        (SELECT freelist_count FROM pragma_freelist_count()),
                        (SELECT page_size FROM pragma_page_size())",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok()?;
        logical_size_from_counts(page_count, freelist, page_size)
    }

    /// Deletes events older than the retention window and, if live pages exceed the cap,
    /// the oldest ~10 % of rows at a time until it fits. Returns how many rows were removed.
    pub fn prune_at(&mut self, now: i64) -> Result<usize> {
        self.prune_at_with_size(now, |s| s.logical_size_bytes())
    }

    fn prune_at_with_size<F>(&mut self, now: i64, mut size_fn: F) -> Result<usize>
    where
        F: FnMut(&LearnStore) -> Option<u64>,
    {
        let cutoff = now.saturating_sub(self.retention_ms);
        let mut deleted = self.conn.execute("DELETE FROM learn_events WHERE ts < ?1", [cutoff])?;
        loop {
            // Unknown/inconsistent size: skip the cap prune pass instead of deleting anything.
            let Some(size) = size_fn(self) else {
                break;
            };
            if size <= self.max_bytes {
                break;
            }
            let total: i64 = self.conn.query_row("SELECT COUNT(*) FROM learn_events", [], |r| r.get(0))?;
            if total <= 0 {
                break;
            }
            let n = ((total as u64 * 10 + 99) / 100).max(1).min(total as u64) as i64;
            let rows = self.conn.execute(
                "DELETE FROM learn_events WHERE id IN (SELECT id FROM learn_events ORDER BY id ASC LIMIT ?1)",
                [n],
            )?;
            deleted += rows;
            if rows == 0 {
                break;
            }
        }
        if deleted > 0 {
            let _ = self.conn.execute_batch("PRAGMA incremental_vacuum; PRAGMA wal_checkpoint(TRUNCATE);");
        }
        Ok(deleted)
    }
}

/// Records an event into the learning database under `data_dir` (or the configured shared
/// storage root when `shared_root` is given for the production data dir).
/// Errors are returned to the caller; callers in turn paths log and swallow them.
pub fn record_at_data_dir(data_dir: &Path, shared_root: Option<&Path>, event: &LearnEvent) -> Result<(PathBuf, bool)> {
    record_at_data_dir_in(data_dir, shared_root, event)
}

/// Same as [`record_at_data_dir`] with a testable shared-root argument.
pub fn record_at_data_dir_in(data_dir: &Path, shared_root: Option<&Path>, event: &LearnEvent) -> Result<(PathBuf, bool)> {
    let (path, fallback) = resolve_db_path_in(data_dir, shared_root);
    let mut store = LearnStore::open(&path)?;
    store.record(event)?;
    Ok((path, fallback))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_event(ts: i64, outcome: &str) -> LearnEvent {
        LearnEvent {
            ts,
            kind: KIND_TURN.into(),
            team_id: Some("team-1".into()),
            member_id: Some("member-1".into()),
            role: Some("member".into()),
            provider: Some("claude".into()),
            model: Some("haiku".into()),
            effort: Some("low".into()),
            tier: Some(1),
            mode: Some("balanced".into()),
            outcome: Some(outcome.into()),
            input_tokens: Some(100),
            output_tokens: Some(50),
            cost_usd: Some(0.002),
            latency_ms: Some(1234),
            ..Default::default()
        }
    }

    #[test]
    fn schema_is_numbers_ids_and_enums_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = LearnStore::open(&dir.path().join("learn.db")).unwrap();
        let ev = base_event(now_ms(), "ok");
        let id = store.record(&ev).unwrap();
        assert!(id > 0);
        let cols: Vec<String> = store
            .conn
            .prepare("PRAGMA table_info(learn_events)")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(cols, COLUMNS, "schema shape is part of the privacy contract");
        for forbidden in ["prompt", "output", "text", "message", "path", "title", "description", "comment", "content", "error", "raw"] {
            assert!(!cols.iter().any(|c| c == forbidden), "forbidden free-text column: {forbidden}");
        }
    }

    #[test]
    fn task_receipt_is_atomic_idempotent_and_expires_with_the_event() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = LearnStore::open(&dir.path().join("learn.db")).unwrap();
        let event = LearnEvent {
            ts: now_ms(),
            kind: KIND_TASK.into(),
            task_id: Some("card".into()),
            reviewer_verdict: Some("changes_requested".into()),
            ..Default::default()
        };
        store.conn.execute_batch(
            "CREATE TRIGGER deny_receipt BEFORE INSERT ON learn_task_receipts
             BEGIN SELECT RAISE(ABORT,'receipt unavailable'); END;"
        ).unwrap();
        assert!(store.record_task_once(&[1; 16], event.clone()).is_err());
        assert_eq!(store.count().unwrap(), 0, "orphan event after failed receipt");
        store.conn.execute_batch("DROP TRIGGER deny_receipt").unwrap();
        for key in [1, 1, 2, 1] {
            store.record_task_once(&[key; 16], event.clone()).unwrap();
        }
        assert_eq!(store.count().unwrap(), 2);
        assert_eq!(store.task_rejections("card").unwrap(), 2);
        let retries: i64 = store.conn.query_row(
            "SELECT retries FROM learn_events ORDER BY id DESC LIMIT 1", [], |r| r.get(0),
        ).unwrap();
        assert_eq!(retries, 2);
        assert_eq!(store.prune_at(event.ts + RETENTION_MS + 1).unwrap(), 2);
        let receipts: i64 = store.conn.query_row(
            "SELECT COUNT(*) FROM learn_task_receipts", [], |r| r.get(0),
        ).unwrap();
        assert_eq!(receipts, 0);
    }

    #[test]
    fn retention_removes_events_older_than_window() {
        let dir = tempfile::tempdir().unwrap();
        let now = now_ms();
        let mut store = LearnStore::open_with_limits(&dir.path().join("learn.db"), 10_000, u64::MAX).unwrap();
        store.record_with_clock(&base_event(now - 8_000, "ok"), || now).unwrap();
        store.record_with_clock(&base_event(now, "failed"), || now).unwrap();
        assert_eq!(store.count().unwrap(), 2);
        let deleted = store.prune_at(now + 3_000).unwrap();
        assert_eq!(deleted, 1);
        assert_eq!(store.count().unwrap(), 1);
        let outcome: String = store.conn.query_row("SELECT outcome FROM learn_events", [], |r| r.get(0)).unwrap();
        assert_eq!(outcome, "failed");
    }

    #[test]
    fn size_cap_drops_oldest_events_and_keeps_newest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("learn.db");
        let cap = 256 * 1024;
        let mut store = LearnStore::open_with_limits(&path, RETENTION_MS, cap).unwrap();
        let now = now_ms();
        for i in 0..3000 {
            let mut ev = base_event(now + i, "ok");
            ev.task_number = Some(i);
            store.record(&ev).unwrap();
        }
        store.prune_at(now + 10_000).unwrap();
        let count = store.count().unwrap();
        assert!(count < 3000, "cap must drop oldest rows, got {count}");
        assert!(count > 1000, "cap must keep a large share of rows, got {count}");
        let newest: i64 = store.conn.query_row("SELECT MAX(task_number) FROM learn_events", [], |r| r.get(0)).unwrap();
        let oldest: i64 = store.conn.query_row("SELECT MIN(task_number) FROM learn_events", [], |r| r.get(0)).unwrap();
        assert_eq!(newest, 2999);
        assert!(oldest > 0, "oldest rows should have been dropped, oldest={oldest}");
        assert!(store.logical_size_bytes().unwrap() <= cap, "logical size {} should fit cap {cap}", store.logical_size_bytes().unwrap());
    }

    #[test]
    fn missing_storage_root_falls_back_to_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        let missing_root = dir.path().join("missing-storage-root");
        let (path, fallback) = resolve_db_path_in(dir.path().join("data").as_path(), Some(&missing_root));
        assert!(fallback);
        assert_eq!(path, dir.path().join("data").join("learning").join("learn.db"));
        let ev = base_event(now_ms(), "ok");
        let (written, fallback) = record_at_data_dir_in(&dir.path().join("data"), Some(&missing_root), &ev).unwrap();
        assert!(fallback);
        assert!(written.exists());
        let loaded = LearnStore::open(&written).unwrap();
        assert_eq!(loaded.count().unwrap(), 1);
    }

    #[test]
    fn inconsistent_page_counts_are_unknown_and_never_delete_rows() {
        // Regression: freelist > page_count must never wrap to u64::MAX or trigger deletions.
        assert_eq!(logical_size_from_counts(5, 6, 4096), None);
        assert_eq!(logical_size_from_counts(5, 5, 4096), Some(0));
        assert_eq!(logical_size_from_counts(-1, 0, 4096), None);
        assert_eq!(logical_size_from_counts(5, 0, 0), None);
        assert_eq!(logical_size_from_counts(5, 1, 4096), Some(4 * 4096));
        // With an unknown size the cap-prune pass is skipped and keeps every row.
        let dir = tempfile::tempdir().unwrap();
        let mut store = LearnStore::open_with_limits(&dir.path().join("learn.db"), RETENTION_MS, u64::MAX).unwrap();
        let ev = base_event(now_ms(), "ok");
        store.record(&ev).unwrap();
        store.max_bytes = 0; // force cap pressure if the size were known
        let deleted = store.prune_at_with_size(now_ms(), |_| logical_size_from_counts(5, 6, 4096)).unwrap();
        assert_eq!(deleted, 0);
        assert_eq!(store.count().unwrap(), 1, "unknown/inconsistent page counts must not delete valid rows");
    }

    #[test]
    fn configured_shared_root_is_used_only_when_given() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("storage");
        std::fs::create_dir_all(&root).unwrap();
        let (path, fallback) = resolve_db_path_in(&dir.path().join("other-data"), Some(&root));
        assert!(!fallback);
        assert_eq!(path, root.join("Learning").join("learn.db"));
        let (local, fallback) = resolve_db_path_in(&dir.path().join("other-data"), None);
        assert!(!fallback);
        assert_eq!(local, dir.path().join("other-data").join("learning").join("learn.db"));
    }
}
