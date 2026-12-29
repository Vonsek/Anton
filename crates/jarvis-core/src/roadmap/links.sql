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

-- Only inspect affected milestones and their parents. The owner index bounds
-- the search to one tree. The left join keeps a missing task open.
CREATE TRIGGER IF NOT EXISTS org_goal_transition_v2 AFTER UPDATE OF status ON tasks
WHEN NEW.status<>OLD.status AND EXISTS(SELECT 1 FROM org_goal_tasks WHERE task_id=NEW.id)
BEGIN
  UPDATE org_goals SET status=CASE
    WHEN NEW.status<>'done' THEN 'open'
    WHEN EXISTS (
      SELECT 1 FROM org_goal_tasks l
      LEFT JOIN tasks t ON t.id=l.task_id AND t.team_id=l.team_id AND t.number=l.number
      WHERE l.goal_id IN (
        SELECT g.id FROM org_goals g
        WHERE g.owner=org_goals.owner AND (g.parent_id=org_goals.id OR g.id=org_goals.id)
      ) AND t.status IS NOT 'done'
    ) THEN 'open' ELSE 'done' END
  WHERE id IN (SELECT goal_id FROM org_goal_members WHERE task_id=NEW.id);
END;
-- Upgrade existing profiles in the same migration transaction as the install.
DROP TRIGGER IF EXISTS org_goal_transition;
-- Without it, each goal that is removed reads every task to clear its link.
CREATE INDEX IF NOT EXISTS tasks_by_goal ON tasks(goal_id) WHERE goal_id IS NOT NULL;
