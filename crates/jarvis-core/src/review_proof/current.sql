-- Preserve the audit log. Reopening or changing a task retires earlier checks
-- even when the new review and the old test share a wall-clock timestamp.
CREATE TABLE IF NOT EXISTS org_retired_tests (
    result_id TEXT PRIMARY KEY REFERENCES org_verified_results(id) ON DELETE CASCADE
);

CREATE TRIGGER IF NOT EXISTS org_retire_task_checks
AFTER UPDATE OF status,title,description,team_id ON tasks
WHEN NEW.title<>OLD.title OR NEW.description<>OLD.description OR NEW.team_id<>OLD.team_id
  OR (NEW.status<>OLD.status AND NEW.status<>'done')
BEGIN
    INSERT OR IGNORE INTO org_retired_tests(result_id)
      SELECT id FROM org_verified_results
      WHERE team_id=OLD.team_id AND task_id=OLD.id AND kind='test' AND origin='runner';
    UPDATE meta SET value='pending' WHERE key='review:cargo:'||OLD.id;
END;

-- A different folder needs its own test even at the same commit. Preserve
-- historical results and invalidate only the project whose location changed.
CREATE TRIGGER IF NOT EXISTS org_retire_project_checks
AFTER UPDATE OF project_path ON teams
WHEN NEW.project_path<>OLD.project_path
BEGIN
    INSERT OR IGNORE INTO org_retired_tests(result_id)
      SELECT id FROM org_verified_results
      WHERE team_id=OLD.id AND kind='test' AND origin='runner';
    UPDATE meta SET value='pending'
      WHERE key IN (SELECT 'review:cargo:'||id FROM tasks WHERE team_id=OLD.id);
END;

-- The latest attempt wins. Inspect its verdict only after selecting the row.
CREATE VIEW IF NOT EXISTS org_task_test AS
SELECT t.id AS task_id, t.team_id, v.id AS result_id,
       CASE WHEN v.status='pass' AND length(v.commit_sha) IN (40,64)
                 AND v.commit_sha NOT GLOB '*[^a-fA-F0-9]*'
            THEN v.commit_sha END AS tested_revision
FROM tasks t
LEFT JOIN org_verified_results v ON v.rowid=(
    SELECT r.rowid FROM org_verified_results r
    WHERE r.team_id=t.team_id AND r.task_id=t.id AND r.kind='test' AND r.origin='runner'
      AND NOT EXISTS (SELECT 1 FROM org_retired_tests x WHERE x.result_id=r.id)
    ORDER BY r.verified_at DESC, r.rowid DESC LIMIT 1
);
