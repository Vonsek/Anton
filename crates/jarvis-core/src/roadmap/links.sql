CREATE TRIGGER IF NOT EXISTS org_goal_attach AFTER INSERT ON org_goal_tasks
BEGIN
  UPDATE tasks SET goal_id=(
    SELECT l.goal_id FROM org_goal_tasks l JOIN org_goals g ON g.id=l.goal_id
    WHERE l.task_id=NEW.task_id AND l.team_id=NEW.team_id
    ORDER BY (g.owner=l.team_id) DESC,g.owner LIMIT 1)
  WHERE id=NEW.task_id AND team_id=NEW.team_id AND number=NEW.number;
END;
CREATE TRIGGER IF NOT EXISTS org_goal_detach AFTER DELETE ON org_goal_tasks
BEGIN
  UPDATE tasks SET goal_id=(
    SELECT l.goal_id FROM org_goal_tasks l JOIN org_goals g ON g.id=l.goal_id
    WHERE l.task_id=OLD.task_id AND l.team_id=OLD.team_id
    ORDER BY (g.owner=l.team_id) DESC,g.owner LIMIT 1)
  WHERE id=OLD.task_id AND team_id=OLD.team_id AND number=OLD.number;
END;
