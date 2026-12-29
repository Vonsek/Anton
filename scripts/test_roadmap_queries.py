"""Exercise roadmap reads, progress updates and scheduler queries on disposable boards."""

import re
import sqlite3
import statistics
import time
import unittest
from pathlib import Path

if __package__:
    from .test_snapshot_queries import fixture
else:
    from test_snapshot_queries import fixture


CORE = Path(__file__).resolve().parents[1] / "crates/jarvis-core/src"
WATCH = (CORE / "roadmap/candidates.sql").read_text(encoding="utf-8")


class WatchedGoalQuery(unittest.TestCase):
    def board(self, teams: int, per_goal: int, total: int) -> sqlite3.Connection:
        db = fixture(1, teams)
        self.addCleanup(db.close)
        db.execute("PRAGMA temp_store=MEMORY")
        for path in ["review_proof/current.sql", "roadmap/links.sql"]:
            db.executescript((CORE / path).read_text(encoding="utf-8"))
        db.execute("""WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i<?-1)
            INSERT INTO tasks(id,team_id,number,title,description,status,assignee,created_by,created_at,updated_at)
            SELECT 'task-'||i, i%?,i/?+1,'title','text','done','dev','lead',0,0 FROM n""",
                   (total, teams, teams))
        for team in range(teams):
            db.execute("INSERT INTO org_goals(id,owner,level,position,title) VALUES(?,?,0,0,'root')",
                       (f"r{team}", str(team)))
            db.execute("""INSERT INTO org_goals(id,owner,parent_id,level,position,title)
                VALUES(?,?,?,1,0,'milestone')""", (f"g{team}", str(team), f"r{team}"))
            db.executemany("INSERT INTO org_goal_tasks(goal_id,task_id,team_id,number,position) VALUES(?,?,?,?,?)",
                           [(f"g{team}", f"task-{n * teams + team}", str(team), n + 1, n)
                            for n in range(per_goal)])
        db.execute("""INSERT INTO org_verified_results(
                id,team_id,task_id,kind,commit_sha,branch,status,summary,verified_by,verified_at,origin)
            SELECT task_id,team_id,task_id,'test',?,'main','pass','test','reviewer',1,'runner'
            FROM org_goal_tasks""", ("a" * 40,))
        db.commit()
        return db

    def measure_tree_lookup(
        self, db: sqlite3.Connection, sql: str, owner: str
    ) -> tuple[list[tuple[object, ...]], int]:
        calls = 0

        def count_steps() -> int:
            nonlocal calls
            calls += 1
            return 0

        db.set_progress_handler(count_steps, 1000)
        try:
            rows = db.execute(sql, (owner,)).fetchall()
        finally:
            db.set_progress_handler(None, 0)
        return rows, calls * 1000

    def test_snapshot_reads_only_the_requested_project(self) -> None:
        db = self.board(20, 200, 8_000)
        db.execute("INSERT INTO teams VALUES('empty','empty','','','ask',1,0)")
        db.execute("DELETE FROM tasks WHERE id='task-0'")
        db.execute("UPDATE org_verified_results SET status='fail' WHERE task_id='task-20'")
        source = (CORE / "roadmap/tree.rs").read_text(encoding="utf-8")
        statement = re.search(r'"(SELECT root\.title,g\.id[^"]+)"', source)
        self.assertIsNotNone(statement)
        for team in ("empty", "0"):
            with self.subTest(team=team):
                rows, steps = self.measure_tree_lookup(db, statement[1], team)
                if team == "empty":
                    self.assertEqual(rows, [])
                else:
                    self.assertEqual([row[4] for row in rows], list(range(1, 201)))
                    self.assertIsNone(rows[0][8], "a deleted task retains its place")
                    self.assertIsNone(rows[1][10], "failed evidence cannot be displayed as tested")
                    self.assertEqual(rows[2][10], "a" * 40)
                print(f"SQLite {sqlite3.sqlite_version}, roadmap with {len(rows)} of 4000 links, "
                      f"one lookup <{steps + 1000} steps")
                self.assertLess(steps, 10_000 + len(rows) * 200)

    def test_removed_task_keeps_its_team_without_inheriting_a_replacement(self) -> None:
        db = self.board(2, 1, 2)
        db.execute("INSERT INTO org_goal_tasks VALUES('g0','task-1','1',1,1)")
        db.execute("DELETE FROM tasks WHERE id='task-1'")
        db.execute("""INSERT INTO tasks(id,team_id,number,title,description,status,assignee,created_by,created_at,updated_at)
                      VALUES('new','1',1,'New','text','done','replacement','lead',0,0)""")
        source = (CORE / "roadmap/tree.rs").read_text(encoding="utf-8")
        statement = re.search(r'"(SELECT root\.title,g\.id[^"]+)"', source)
        self.assertIsNotNone(statement)
        rows = db.execute(statement[1], ("0",)).fetchall()
        self.assertEqual([(row[5], row[4]) for row in rows], [("0", 1), ("1", 1)])
        self.assertEqual(rows[1][6:9], (None, None, None))
        self.assertIsNone(rows[1][10])
        self.assertEqual(rows[1][11], "task-1")

        db.execute("DELETE FROM teams WHERE id='1'")
        rows = db.execute(statement[1], ("0",)).fetchall()
        self.assertEqual(len(rows), 2)
        self.assertIsNone(rows[1][5])
        self.assertEqual(rows[1][11], "task-1")

    def test_saving_a_plan_only_counts_its_own_tasks(self) -> None:
        db = self.board(20, 200, 8_000)
        source = (CORE / "roadmap/tree.rs").read_text(encoding="utf-8")
        statement = re.search(r'"(UPDATE org_goals SET status=[^"]+)"', source)
        self.assertIsNotNone(statement)
        db.execute("DELETE FROM tasks WHERE id='task-0'")
        for owner, expected in (("0", "open"), ("1", "done")):
            with self.subTest(owner=owner):
                _, steps = self.measure_tree_lookup(db, statement[1], owner)
                self.assertEqual(db.execute("SELECT status FROM org_goals WHERE owner=?", (owner,)).fetchall(),
                                 [(expected,), (expected,)])
                self.assertEqual(db.execute("SELECT status FROM org_goals WHERE owner='2'").fetchall(),
                                 [("open",), ("open",)])
                print(f"SQLite {sqlite3.sqlite_version}, finalizing one of 20 plans with {expected} tasks, "
                      f"one update <{steps + 1000} steps")
                self.assertLess(steps, 40_000)

    def test_idle_tick_does_not_repeat_the_whole_goal_for_every_link(self) -> None:
        db = self.board(20, 200, 80_000)
        for watched in (1, 20):
            with self.subTest(watched=watched):
                db.execute("INSERT OR IGNORE INTO org_goal_watch SELECT id FROM org_goals WHERE level=0 LIMIT ?",
                           (watched,))
                self.assertEqual(len(db.execute("SELECT * FROM org_goal_watch").fetchall()), watched)
                self.assertEqual(db.execute(WATCH).fetchall(), [])
                samples = []
                for _ in range(7):
                    start = time.perf_counter_ns()
                    self.assertEqual(db.execute(WATCH).fetchall(), [])
                    samples.append((time.perf_counter_ns() - start) / 1e6)
                calls = 0

                def count_steps() -> int:
                    nonlocal calls
                    calls += 1
                    return 0

                db.set_progress_handler(count_steps, 1000)
                self.assertEqual(db.execute(WATCH).fetchall(), [])
                db.set_progress_handler(None, 0)
                print(f"SQLite {sqlite3.sqlite_version}, 20 projects with 80000 tasks, "
                      f"{watched} watched goals with 200 links each, median of 7 "
                      f"{statistics.median(samples):.3f} ms, one query <{(calls + 1) * 1000} steps")
                # Bound SQLite work, independent of host speed or concurrent builds.
                self.assertLess(calls * 1000, 300_000 + watched * 200 * 500)

    def test_idle_tick_ignores_unrelated_blockers_on_other_projects(self) -> None:
        db = self.board(20, 200, 8_000)
        db.execute("""INSERT INTO org_blockers(id,team_id,task_id,title,severity,status,created_at)
                      SELECT id,team_id,id,'Owner','high','open',1 FROM tasks WHERE team_id<>'0' ORDER BY rowid LIMIT 100""")
        db.execute("INSERT INTO org_goal_watch VALUES('r0')")
        for watched in (1, 20):
            with self.subTest(watched=watched):
                if watched == 20:
                    db.execute("INSERT OR IGNORE INTO org_goal_watch SELECT id FROM org_goals WHERE level=0")
                calls = 0

                def count_steps() -> int:
                    nonlocal calls
                    calls += 1
                    return 0

                db.set_progress_handler(count_steps, 1000)
                self.assertEqual(db.execute(WATCH).fetchall(), [])
                db.set_progress_handler(None, 0)
                print(f"SQLite {sqlite3.sqlite_version}, 100 open blockers and {watched} watched goals, "
                      f"one idle query <{(calls + 1) * 1000} steps")
                self.assertLess(calls * 1000, 100_000 + watched * 200 * 500)

        db.execute("UPDATE org_verified_results SET status='fail' WHERE task_id IN ('task-1','task-20')")
        self.assertEqual(db.execute(WATCH).fetchall(), [('r0', '0', '0', 'task-20', 2)])
        db.execute("UPDATE org_blockers SET team_id=NULL WHERE task_id='task-1'")
        self.assertEqual(db.execute(WATCH).fetchall(), [('r0', '0', '0', 'task-20', 2)])
        db.execute("UPDATE org_blockers SET status='resolved' WHERE task_id='task-1'")
        self.assertEqual(db.execute(WATCH).fetchall(), [
            ('r0', '0', '0', 'task-20', 2), ('r1', '1', '1', 'task-1', 1)
        ])

    def test_goal_transitions_only_visit_the_changed_tasks_goals(self) -> None:
        db = self.board(20, 200, 80_000)
        db.execute("UPDATE org_goals SET status='done'")
        update = "UPDATE tasks SET status=? WHERE id='task-0'"
        for status, expected in (("review", "open"), ("done", "done")):
            with self.subTest(status=status):
                calls = 0

                def count_steps() -> int:
                    nonlocal calls
                    calls += 1
                    return 0

                db.set_progress_handler(count_steps, 1000)
                db.execute(update, (status,))
                db.set_progress_handler(None, 0)
                self.assertEqual(db.execute("SELECT status FROM org_goals WHERE owner='0'").fetchall(),
                                 [(expected,), (expected,)])
                print(f"SQLite {sqlite3.sqlite_version}, 20 goals with 200 links, "
                      f"one transition to {status} <{(calls + 1) * 1000} steps")
                self.assertLess(calls * 1000, 100_000)

    def test_shared_goal_transitions_preserve_sibling_and_missing_link_status(self) -> None:
        db = self.board(3, 3, 12)
        db.execute("INSERT INTO org_goal_tasks VALUES('g1','task-0','0',1,3)")
        db.execute("""INSERT INTO org_goals(id,owner,parent_id,level,position,title)
                       VALUES('sibling','0','r0',1,1,'follow-up')""")
        db.execute("INSERT INTO org_goal_tasks VALUES('sibling','task-9','0',4,0)")
        db.execute("UPDATE org_goals SET status='done'")

        def check_status() -> None:
            self.assertEqual(db.execute("""SELECT g.id, g.status, p.done, p.total
                    FROM org_goals g JOIN org_goal_progress p ON p.goal_id=g.id
                    WHERE g.status<>CASE WHEN p.done=p.total THEN 'done' ELSE 'open' END""").fetchall(), [])

        db.execute("UPDATE tasks SET status='review' WHERE id='task-0'")
        check_status()
        db.execute("UPDATE tasks SET status='in_progress' WHERE id='task-9'")
        db.execute("UPDATE tasks SET status='done' WHERE id='task-0'")
        check_status()
        db.execute("DELETE FROM tasks WHERE id='task-1'")
        db.execute("UPDATE tasks SET status='review' WHERE id='task-0'")
        db.execute("UPDATE tasks SET status='done' WHERE id IN ('task-9','task-0')")
        check_status()

    def test_upgrade_replaces_the_old_transition_once(self) -> None:
        db = self.board(1, 2, 2)
        db.executescript("""DROP TRIGGER IF EXISTS org_goal_transition_v2;
            DROP TRIGGER IF EXISTS org_goal_transition;
            CREATE TRIGGER org_goal_transition AFTER UPDATE OF status ON tasks
            BEGIN SELECT RAISE(FAIL,'legacy trigger'); END;""")
        links = (CORE / "roadmap/links.sql").read_text(encoding="utf-8")
        db.executescript(links)
        self.assertIsNone(db.execute("""SELECT name FROM sqlite_schema WHERE type='trigger'
            AND name='org_goal_transition'""").fetchone())
        version = db.execute("PRAGMA schema_version").fetchone()
        db.executescript(links)
        self.assertEqual(db.execute("PRAGMA schema_version").fetchone(), version)
        db.execute("UPDATE tasks SET status='review' WHERE id='task-0'")
        db.execute("UPDATE tasks SET status='done' WHERE id='task-0'")
        self.assertEqual(db.execute("SELECT status FROM org_goals").fetchall(), [("done",), ("done",)])

    def test_shared_task_waits_for_each_goal_and_keeps_each_review_marker(self) -> None:
        db = self.board(3, 3, 9)
        for owner in ("0", "1"):
            db.execute("INSERT INTO org_goal_watch VALUES(?)", ("r" + owner,))
            db.execute("INSERT INTO org_goal_tasks VALUES(?, 'task-2','2',1,3)", ("g" + owner,))
        db.execute("UPDATE org_verified_results SET status='fail' WHERE task_id='task-2'")
        first = ("r0", "0", "2", "task-2", 1)
        second = ("r1", "1", "2", "task-2", 1)
        self.assertEqual(db.execute(WATCH).fetchall(), [first, second])
        db.execute("UPDATE tasks SET status='in_progress' WHERE id='task-0'")
        self.assertEqual(db.execute(WATCH).fetchall(), [second])
        db.execute("""INSERT INTO org_blockers(id,team_id,task_id,title,severity,status,created_at)
                    VALUES('wait','0','task-0','Owner','high','open',1)""")
        self.assertEqual(db.execute(WATCH).fetchall(), [first, second])
        db.execute("INSERT INTO org_goal_reviews VALUES('r1','task-2')")
        self.assertEqual(db.execute(WATCH).fetchall(), [first])
        db.execute("UPDATE tasks SET checkout_by='reviewer' WHERE id='task-2'")
        self.assertEqual(db.execute(WATCH).fetchall(), [])
        db.execute("UPDATE tasks SET checkout_by=NULL WHERE id='task-2'")
        db.execute("DELETE FROM tasks WHERE id='task-3'")
        self.assertEqual(db.execute(WATCH).fetchall(), [], "a missing link must block goal readiness")


if __name__ == "__main__":
    unittest.main()
