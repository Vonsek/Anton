-- A missing task is not terminal. A blocked task may let the rest of the
-- goal progress, but remains untouched until its own blocker is resolved.
-- Start with watched goals and resolve readiness once per goal. Flattening
-- this CTE repeats the whole readiness check for every linked task.
WITH ready AS MATERIALIZED (
    SELECT w.goal_id,g.owner
    FROM org_goal_watch w CROSS JOIN org_goals g ON g.id=w.goal_id
    WHERE g.level=0 AND NOT EXISTS (
        SELECT 1 FROM org_goal_members link
        LEFT JOIN tasks t ON t.id=link.task_id AND t.team_id=link.team_id AND t.number=link.number
        WHERE link.goal_id=g.id AND (
            t.id IS NULL OR (t.status<>'done' AND NOT EXISTS (
                SELECT 1 FROM org_blockers b WHERE b.task_id=t.id AND b.status='open'
                  AND (b.team_id IS NULL OR b.team_id=t.team_id)
            ))
        )
    )
)
SELECT ready.goal_id,ready.owner,t.team_id,t.id,t.number
FROM ready JOIN org_goal_members link ON link.goal_id=ready.goal_id
JOIN tasks t ON t.id=link.task_id AND t.team_id=link.team_id AND t.number=link.number
JOIN org_task_test v ON v.task_id=t.id AND v.team_id=t.team_id
WHERE t.status='done' AND t.checkout_by IS NULL AND v.tested_revision IS NULL
  AND NOT EXISTS (SELECT 1 FROM org_blockers b WHERE b.task_id=t.id AND b.status='open'
                     AND (b.team_id IS NULL OR b.team_id=t.team_id))
  AND NOT EXISTS (SELECT 1 FROM org_goal_reviews x WHERE x.goal_id=ready.goal_id AND x.task_id=t.id)
ORDER BY t.team_id,t.number,ready.goal_id
