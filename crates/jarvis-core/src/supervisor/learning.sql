-- The learning worker may be offline. Capture the old status while the card
-- still has it, without copying titles, descriptions, messages or paths.
CREATE TABLE IF NOT EXISTS task_learning_outbox (
    seq INTEGER PRIMARY KEY,
    source_id BLOB NOT NULL UNIQUE,
    changed_at INTEGER NOT NULL,
    team_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    task_number INTEGER NOT NULL,
    from_status TEXT NOT NULL,
    to_status TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS queue_task_learning AFTER UPDATE OF status ON tasks
WHEN NEW.status <> OLD.status BEGIN
    INSERT INTO task_learning_outbox
        (source_id, changed_at, team_id, task_id, task_number, from_status, to_status)
    VALUES (randomblob(16), NEW.updated_at, NEW.team_id, NEW.id, NEW.number, OLD.status, NEW.status);
END;
