"""Verify project review evidence against disposable SQLite boards."""

import unittest

if __package__:
    from . import test_roadmap_queries as roadmap
else:
    import test_roadmap_queries as roadmap


PROOF_SQL = (roadmap.CORE / "review_proof/current.sql").read_text(encoding="utf-8")


class ProjectRetirement(unittest.TestCase):
    def check_project_change(self, *, upgrade: bool) -> None:
        fixture = roadmap.WatchedGoalQuery()
        self.addCleanup(fixture.doCleanups)
        db = fixture.board(teams=2, per_goal=2, total=4)
        if upgrade:
            # Earlier profiles already have the task trigger and retirement table.
            db.execute("DROP TRIGGER IF EXISTS org_retire_project_checks")
            self.assertTrue(db.execute("PRAGMA table_info(org_retired_tests)").fetchall())
            db.executescript(PROOF_SQL)

        db.execute("INSERT INTO org_goal_watch VALUES ('r0')")
        db.execute("INSERT INTO meta SELECT 'review:cargo:'||id,'old-proof' FROM tasks")
        db.commit()
        db.execute("PRAGMA query_only=ON")
        db.executescript(PROOF_SQL)
        db.execute("PRAGMA query_only=OFF")

        def tested(team: str) -> int:
            return db.execute(
                "SELECT count(*) FROM org_task_test WHERE team_id=? AND tested_revision IS NOT NULL",
                (team,),
            ).fetchone()[0]

        def state() -> tuple[int, int, int, int, int]:
            candidates = db.execute(roadmap.WATCH).fetchall()
            pending = db.execute("SELECT count(*) FROM meta WHERE value='pending'").fetchone()[0]
            history = db.execute("SELECT count(*) FROM org_verified_results").fetchone()[0]
            return tested("0"), len(candidates), pending, tested("1"), history

        db.execute("UPDATE teams SET name='Display',project_path=project_path WHERE id='0'")
        self.assertEqual(state(), (2, 0, 0, 2, 4))
        db.execute("UPDATE teams SET project_path='synthetic-replacement' WHERE id='0'")
        self.assertEqual(state(), (0, 2, 2, 2, 4))
        db.execute("UPDATE teams SET project_path='' WHERE id='0'")
        self.assertEqual(state(), (0, 2, 2, 2, 4))
        self.assertEqual(
            db.execute("SELECT key FROM meta WHERE value='pending' ORDER BY key").fetchall(),
            [("review:cargo:task-0",), ("review:cargo:task-2",)],
        )

    def test_new_profile(self) -> None:
        self.check_project_change(upgrade=False)

    def test_existing_task_retirement_profile(self) -> None:
        self.check_project_change(upgrade=True)


if __name__ == "__main__":
    unittest.main()
