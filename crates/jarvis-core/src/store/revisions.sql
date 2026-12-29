-- A new number each time a team's tasks, or the models its agents used, change. As for
-- chat_revisions, no column of the rows themselves can say it: a rename keeps updated_at.
CREATE TABLE IF NOT EXISTS work_revisions (team_id TEXT PRIMARY KEY, revision INTEGER NOT NULL);
CREATE TRIGGER IF NOT EXISTS task_added AFTER INSERT ON tasks BEGIN
  DELETE FROM work_revisions WHERE team_id=NEW.team_id;
  INSERT INTO work_revisions VALUES(NEW.team_id,random());
END;
CREATE TRIGGER IF NOT EXISTS task_changed AFTER UPDATE ON tasks BEGIN
  DELETE FROM work_revisions WHERE team_id=NEW.team_id;
  INSERT INTO work_revisions VALUES(NEW.team_id,random());
END;
CREATE TRIGGER IF NOT EXISTS task_removed AFTER DELETE ON tasks
WHEN EXISTS(SELECT 1 FROM teams WHERE id=OLD.team_id) BEGIN
  DELETE FROM work_revisions WHERE team_id=OLD.team_id;
  INSERT INTO work_revisions VALUES(OLD.team_id,random());
END;
-- The use of a removed team is kept, so these rows can lack a team.
CREATE TRIGGER IF NOT EXISTS usage_added AFTER INSERT ON turn_usage
WHEN EXISTS(SELECT 1 FROM teams WHERE id=NEW.team_id) BEGIN
  DELETE FROM work_revisions WHERE team_id=NEW.team_id;
  INSERT INTO work_revisions VALUES(NEW.team_id,random());
END;
CREATE TRIGGER IF NOT EXISTS usage_changed AFTER UPDATE ON turn_usage
WHEN EXISTS(SELECT 1 FROM teams WHERE id=NEW.team_id) BEGIN
  DELETE FROM work_revisions WHERE team_id=NEW.team_id;
  INSERT INTO work_revisions VALUES(NEW.team_id,random());
END;
CREATE TRIGGER IF NOT EXISTS usage_removed AFTER DELETE ON turn_usage
WHEN EXISTS(SELECT 1 FROM teams WHERE id=OLD.team_id) BEGIN
  DELETE FROM work_revisions WHERE team_id=OLD.team_id;
  INSERT INTO work_revisions VALUES(OLD.team_id,random());
END;
CREATE TRIGGER IF NOT EXISTS work_removed AFTER DELETE ON teams BEGIN
  DELETE FROM work_revisions WHERE team_id=OLD.id;
END;
