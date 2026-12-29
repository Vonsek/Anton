"""The measures run on the real schema and never write."""
import sqlite3
import tempfile
import unittest
from pathlib import Path

import measure
from test_snapshot_queries import SCHEMA


class Measures(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "jarvis.db"
        db = sqlite3.connect(self.path)
        db.executescript(SCHEMA)
        db.execute("INSERT INTO teams VALUES('t','t','','','ask',1,0)")
        db.execute("INSERT INTO members VALUES('m','t','lead',1,'','codex','m','',NULL,0,0)")
        db.executemany("INSERT INTO messages VALUES(?,'t',?,?,'',?)", [
            ("a", "@anton", "lead", 0), ("result-a", "[result]", "user", 60_000),
            ("b", "@anton", "lead", 0), ("q", "user", "lead", 0), ("late", "user", "lead", 20 * 3_600_000),
        ])
        db.executemany("INSERT INTO inbox VALUES(?,'m',?)", [("a", 1), ("b", None), ("late", None)])
        db.executemany("""INSERT INTO org_runs(id,team_id,member,provider,reason,status,exit_code,started_at)
            VALUES(?,'t','lead','codex','inbox',?,?,0)""",
                       [("1", "failed", 0), ("2", "failed", 1), ("3", "completed", 0)])
        db.commit()
        db.close()

    def test_runs_without_usage_still_count_and_duplicate_reports_do_not_count_twice(self) -> None:
        db = sqlite3.connect(self.path)
        self.addCleanup(db.close)
        db.execute("""INSERT INTO org_runs(id,team_id,member,provider,reason,status,started_at)
            VALUES('4','t','lead','claude','inbox','indeterminate',4)""")
        db.executemany("""INSERT INTO turn_usage(team_id,member,provider,usage_mode,tier,model,effort,
            input_tokens,output_tokens,created_at,run_id) VALUES(?,?,?,'balanced',1,?,'low',1,2,0,?)""", [
            ("t", "lead", "codex", "private-model", "3"),
            ("t", "lead", "codex", "a", "1"), ("t", "lead", "codex", "a", "1"),
            ("t", "lead", "codex", " ", "2"),
            ("t", "lead", "opencode", "b", None),
        ])
        db.commit()
        copy = measure.open_copy(str(self.path))
        self.addCleanup(copy.close)
        self.assertEqual(measure.measure(copy).get("Run and usage coverage"),
            "claude 1 run, 0 completed (0 paired, 0 with named model), 1 indeterminate, "
            "0 paired overall (0 with named model), 0 unpaired usage rows | "
            "codex 3 runs, 1 completed (1 paired, 1 with named model), 0 indeterminate, "
            "2 paired overall (1 with named model), 2 unpaired usage rows | "
            "opencode 0 runs, 0 completed (0 paired, 0 with named model), 0 indeterminate, "
            "0 paired overall (0 with named model), 1 unpaired usage row")
        with self.assertRaises(sqlite3.OperationalError):
            copy.execute("DELETE FROM org_runs")

    def test_coverage_requires_the_same_team_member_and_provider(self) -> None:
        db = sqlite3.connect(self.path)
        self.addCleanup(db.close)
        db.executemany("""INSERT INTO turn_usage(team_id,member,provider,usage_mode,tier,model,effort,
            input_tokens,output_tokens,created_at,run_id) VALUES(?,?,?,'balanced',1,'m','low',1,2,0,?)""", [
            ("different-team", "lead", "codex", "1"),
            ("t", "different-member", "codex", "2"),
            ("t", "lead", "private-name", "3"),
        ])
        self.assertEqual(measure.measure(db).get("Run and usage coverage"),
            "codex 3 runs, 1 completed (0 paired, 0 with named model), 0 indeterminate, "
            "0 paired overall (0 with named model), 2 unpaired usage rows | "
            "other 0 runs, 0 completed (0 paired, 0 with named model), 0 indeterminate, "
            "0 paired overall (0 with named model), 1 unpaired usage row")

    def test_usage_after_a_switch_does_not_hide_the_original_provider(self) -> None:
        db = sqlite3.connect(self.path)
        self.addCleanup(db.close)
        db.execute("""INSERT INTO org_runs(id,team_id,member,provider,reason,status,started_at)
            VALUES('4','t','lead','antigravity','inbox','completed',5)""")
        db.execute("""INSERT INTO turn_usage(team_id,member,provider,usage_mode,tier,model,effort,
            input_tokens,output_tokens,created_at,run_id)
            VALUES('t','lead','antigravity','balanced',1,'m','low',1,2,6,'4')""")
        self.assertEqual(measure.measure(db).get("Run and usage coverage"),
            "antigravity 1 run, 1 completed (1 paired, 1 with named model), 0 indeterminate, "
            "1 paired overall (1 with named model), 0 unpaired usage rows | "
            "codex 3 runs, 1 completed (0 paired, 0 with named model), 0 indeterminate, "
            "0 paired overall (0 with named model), 0 unpaired usage rows")

    def test_completed_coverage_distinguishes_failed_attempts_and_account_defaults(self) -> None:
        db = sqlite3.connect(self.path)
        self.addCleanup(db.close)
        db.execute("""INSERT INTO turn_usage(team_id,member,provider,usage_mode,tier,model,effort,
            input_tokens,output_tokens,created_at,run_id)
            VALUES('t','lead','codex','balanced',1,'rejected-model','low',0,0,0,'1')""")
        self.assertIn("1 completed (0 paired, 0 with named model)", measure.run_coverage(db))
        db.execute("UPDATE turn_usage SET run_id='3'")
        self.assertIn("1 completed (1 paired, 1 with named model)", measure.run_coverage(db))
        for model in ("", " \t\r\n", "\u00a0"):
            with self.subTest(model=model):
                db.execute("UPDATE turn_usage SET model=?", (model,))
                self.assertIn("1 completed (1 paired, 0 with named model)", measure.run_coverage(db))
        db.execute("UPDATE turn_usage SET run_id='deleted-run', model='named-model'")
        self.assertEqual(measure.run_coverage(db),
            "codex 3 runs, 1 completed (0 paired, 0 with named model), 0 indeterminate, "
            "0 paired overall (0 with named model), 1 unpaired usage row")

    def test_run_statuses_follow_the_ledger_parser(self) -> None:
        db = sqlite3.connect(self.path)
        self.addCleanup(db.close)
        db.execute("UPDATE org_runs SET status=? WHERE id='3'", ("\tCompleted \n",))
        db.execute("UPDATE org_runs SET status=' FAILED ' WHERE id='1'")
        db.executemany("""INSERT INTO org_runs(id,team_id,member,provider,reason,status,started_at)
            VALUES(?,'t','lead','codex','turn',?,0)""",
            [("4", "running"), ("5", "cancelled"), ("6", "future"), ("7", "")])
        self.assertEqual(measure.run_coverage(db),
            "codex 7 runs, 1 completed (0 paired, 0 with named model), 2 indeterminate, "
            "0 paired overall (0 with named model), 0 unpaired usage rows")
        self.assertEqual(measure.failed_with_success_code(db), "codex 1 of 2")

    def test_missing_identity_or_unknown_service_cannot_establish_a_pair(self) -> None:
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.executescript(SCHEMA)
        db.executemany("""INSERT INTO org_runs(id,team_id,member,provider,reason,status,started_at)
            VALUES(?,?,?,?,'turn','failed',0)""", [
            (" \t", "t", "lead", "codex"), ("2", "", "lead", "codex"),
            ("3", "t", "\n", "codex"), ("4", "t", "lead", "private-name"),
            ("5", "t", "lead", ""), ("6", "t", "lead", "codex"),
        ])
        db.execute("""INSERT INTO turn_usage(team_id,member,provider,usage_mode,tier,model,effort,
            input_tokens,output_tokens,created_at,run_id)
            SELECT team_id,member,provider,'balanced',1,'private-model','low',1,2,0,id FROM org_runs""")
        # A conflicting duplicate must invalidate even an otherwise matching row.
        db.execute("""INSERT INTO turn_usage(team_id,member,provider,usage_mode,tier,model,effort,
            input_tokens,output_tokens,created_at,run_id)
            VALUES('t','lead','private-name','balanced',1,'m','low',1,2,0,'6')""")
        results = measure.measure(db)
        self.assertEqual(results["Run and usage coverage"],
            "codex 4 runs, 0 completed (0 paired, 0 with named model), 0 indeterminate, "
            "0 paired overall (0 with named model), 4 unpaired usage rows | "
            "other 2 runs, 0 completed (0 paired, 0 with named model), 0 indeterminate, "
            "0 paired overall (0 with named model), 3 unpaired usage rows")
        self.assertEqual(results["Failed although the program succeeded"], "codex 0 of 4, other 0 of 2")
        self.assertEqual(results["Use per service"],
            "codex 57 % of usage rows and 57 % of input, other 43 % of usage rows and 43 % of input")
        self.assertNotIn("private-", " ".join(results.values()))

    def test_empty_and_legacy_copies_do_not_claim_no_service_was_used(self) -> None:
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.executescript(SCHEMA)
        self.assertEqual(measure.measure(db).get("Run and usage coverage"), "no records")
        db.execute("ALTER TABLE turn_usage RENAME COLUMN run_id TO previous_id")
        results = measure.measure(db)
        self.assertTrue(results["Run and usage coverage"].startswith("not measured"))
        self.assertEqual(results["Use per service"], "none")

    def test_every_measure_reads_the_current_schema(self) -> None:
        db = measure.open_copy(str(self.path.parent))
        self.addCleanup(db.close)
        got = measure.measure(db)
        self.assertFalse([v for v in got.values() if v.startswith("not measured")], got)
        self.assertEqual(got["Failed although the program succeeded"], "codex 1 of 2")
        self.assertEqual(got["Requests to projects without a result"], "1 of 2")
        self.assertEqual(got["Time to an answer"], "median 1.0 min, nine of ten within 1.0 min")
        self.assertEqual(got["Messages unread for three hours"], "1")
        with self.assertRaises(sqlite3.OperationalError):
            db.execute("DELETE FROM messages")


if __name__ == "__main__":
    unittest.main()
