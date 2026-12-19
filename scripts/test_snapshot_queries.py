"""Exercise the actual desktop SQL with a long, fully delivered history."""
import re
import sqlite3
import statistics
import time
import unittest
from pathlib import Path


SOURCE = (Path(__file__).resolve().parents[1] / "crates/jarvis-core/src/store.rs").read_text(
    encoding="utf-8"
)
SCHEMA = SOURCE.split('const SCHEMA: &str = r#"', 1)[1].split('"#;', 1)[0]


def statement(function: str) -> str:
    body = SOURCE.split(f"pub fn {function}(", 1)[1].split("\n    }", 1)[0]
    sql = re.search(r'"(SELECT [^"]+)"', body)
    if sql is None:
        raise AssertionError(f"Could not locate the SQL for {function}")
    return sql[1]


def fixture(count: int, teams: int = 20) -> sqlite3.Connection:
    db = sqlite3.connect(":memory:")
    db.execute("PRAGMA foreign_keys=ON")
    db.executescript(SCHEMA)
    for n in range(teams):
        k = str(n)
        db.execute("INSERT INTO teams VALUES(?,?,'','','ask',1,0)", (k, k))
        db.execute("INSERT INTO members VALUES(?,?,'lead',1,'','codex','m','',NULL,0,0)", (k, k))
        db.execute("INSERT INTO messages VALUES(?,?,'user','lead','new',0)", (k, k))
        db.execute("INSERT INTO inbox VALUES(?,?,NULL)", (k, k))
        db.execute("INSERT INTO permissions VALUES(?,?,'lead','file','','pending',NULL,0)", (k, k))
    db.execute("""WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?)
        INSERT INTO messages SELECT 'old'||i, i%?, 'user', 'lead', 'old', i FROM n""",
               (count, teams))
    db.execute("INSERT INTO inbox SELECT id, team_id, 1 FROM messages WHERE created_at > 0")
    db.execute("""INSERT INTO permissions SELECT id,team_id,'lead','file','','denied',NULL,created_at
        FROM messages WHERE created_at>0""")
    db.commit()
    return db


class DesktopQueryCost(unittest.TestCase):
    def test_processed_history_does_not_drive_dashboard_query_cost(self) -> None:
        db = fixture(80_000)
        self.addCleanup(db.close)
        for name in ("inbox_counts", "pending_permissions"):
            with self.subTest(query=name):
                sql = statement(name)
                samples = []
                for _ in range(7):
                    start = time.perf_counter_ns()
                    batch = [db.execute(sql, (str(i),)).fetchall() for i in range(20)]
                    samples.append((time.perf_counter_ns() - start) / 1e6)
                for n, rows in enumerate(batch):
                    self.assertEqual(len(rows), 1)
                    self.assertEqual(rows[0][0], str(n))
                calls = 0

                def count_steps() -> int:
                    nonlocal calls
                    calls += 1
                    return 0

                db.set_progress_handler(count_steps, 100)
                db.execute(sql, ("7",)).fetchall()
                db.set_progress_handler(None, 0)
                print(f"{name}, 20 teams, 80000 historical rows, median of 7 "
                      f"{statistics.median(samples):.3f} ms, one query <{(calls + 1) * 100} steps")
                self.assertLess(calls, 30, "reading one team should not visit already closed work")


if __name__ == "__main__":
    unittest.main()
