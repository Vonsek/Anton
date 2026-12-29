"""Numbers to compare between versions, read from a finished backup copy.

    python scripts/measure.py <backup folder or jarvis.db> [an older copy to compare with]

Opens the file read-only and never waits for or changes it. Run it on a copy, not on the
database that the app is using. Prints counts and times only, never any text from the chats.
"""
import argparse
import sqlite3
import sys
from pathlib import Path

UNREAD_MS = 3 * 3_600_000

# Only print canonical Provider::as_str values, even from an unfamiliar backup.
KNOWN_PROVIDERS = "('claude','codex','opencode','antigravity')"
SERVICE = f"CASE WHEN provider IN {KNOWN_PROVIDERS} THEN provider ELSE 'other' END"
# SQLite trims just ASCII spaces by default. Rust's str::trim uses Unicode White_Space.
WHITESPACE = (
    "\t\n\v\f\r \x85\xa0\u1680\u2000\u2001\u2002\u2003\u2004\u2005"
    "\u2006\u2007\u2008\u2009\u200a\u2028\u2029\u202f\u205f\u3000"
)
RUN_STATUS = "LOWER(TRIM(COALESCE(status,''), :spaces))"


def open_copy(place: str) -> sqlite3.Connection:
    path = Path(place)
    found = [p for p in (path, path / "jarvis.db", path / "data" / "jarvis.db") if p.is_file()]
    if not found:
        raise SystemExit(f"No jarvis.db in {place}")
    wal = found[0].with_name(found[0].name + "-wal")
    if wal.is_file() and wal.stat().st_size:
        print(f"Note: what is only in {wal.name} is not counted.", file=sys.stderr)
    return sqlite3.connect(found[0].resolve().as_uri() + "?mode=ro&immutable=1", uri=True)


def part(count: int, total: int) -> str:
    return f"{count} of {total}"


def failed_with_success_code(db: sqlite3.Connection) -> str:
    """Runs that the service finished but we call failed."""
    rows = db.execute(f"""SELECT {SERVICE}, SUM(exit_code=0), COUNT(*) FROM org_runs
        WHERE {RUN_STATUS}='failed' GROUP BY 1 ORDER BY 1""", {"spaces": WHITESPACE}).fetchall()
    return ", ".join(f"{provider} {part(zero or 0, total)}" for provider, zero, total in rows) or "none failed"


def requests_without_result(db: sqlite3.Connection) -> str:
    lost, total = db.execute("""SELECT COALESCE(SUM(NOT EXISTS(
            SELECT 1 FROM messages r WHERE r.id='result-'||m.id)),0), COUNT(*)
        FROM messages m WHERE m.sender='@anton'""").fetchone()
    return part(lost, total)


def input_per_service(db: sqlite3.Connection) -> str:
    rows = db.execute(f"SELECT {SERVICE}, COUNT(*), SUM(input_tokens) FROM turn_usage GROUP BY 1 ORDER BY 1").fetchall()
    reports, tokens = (max(1, sum(r[i] or 0 for r in rows)) for i in (1, 2))
    return ", ".join(f"{p} {100 * n / reports:.0f} % of usage rows and {100 * (t or 0) / tokens:.0f} % of input"
                     for p, n, t in rows) or "none"


def run_coverage(db: sqlite3.Connection) -> str:
    """Reconcile the two ledgers in this snapshot, including interrupted attempts.

    Usage expires independently and quick replies can have no run. A blank routed
    model can mean the account default. Neither a name nor a completed status
    proves the actual model used or that a task passed review.
    """
    rows = db.execute(f"""
        WITH paired AS (
            SELECT r.id, MAX(typeof(u.model)='text' AND TRIM(u.model,:spaces)<>'') AS named
            FROM org_runs r JOIN turn_usage u ON u.run_id=r.id
            WHERE r.provider IN {KNOWN_PROVIDERS}
                AND typeof(r.id)='text' AND TRIM(r.id,:spaces)<>''
                AND typeof(r.team_id)='text' AND TRIM(r.team_id,:spaces)<>''
                AND typeof(r.member)='text' AND TRIM(r.member,:spaces)<>''
            GROUP BY r.id
            -- Count conflicting duplicates before testing whether the identities match.
            HAVING COUNT(*)=1 AND MAX(u.team_id=r.team_id AND u.member=r.member
                AND u.provider=r.provider)=1
        ), evidence(provider, runs, state, linked, named, unpaired) AS (
            SELECT r.provider, 1, {RUN_STATUS}, p.id IS NOT NULL, COALESCE(p.named,0), 0
            FROM org_runs r LEFT JOIN paired p ON p.id=r.id
            UNION ALL
            SELECT u.provider, 0, '', 0, 0, 1 FROM turn_usage u
            LEFT JOIN paired p ON p.id=u.run_id WHERE p.id IS NULL
        )
        SELECT {SERVICE}, SUM(runs), SUM(state='completed'),
            SUM(state='completed' AND linked), SUM(state='completed' AND named),
            SUM(runs AND state NOT IN ('running','completed','failed','cancelled')),
            SUM(linked), SUM(named), SUM(unpaired)
        FROM evidence GROUP BY 1 ORDER BY 1
    """, {"spaces": WHITESPACE}).fetchall()
    return " | ".join(
        f"{service} {runs} {'run' if runs == 1 else 'runs'}, "
        f"{completed} completed ({completed_pairs} paired, {completed_named} with named model), "
        f"{unknown} indeterminate, {paired} paired overall ({named} with named model), "
        f"{extra} unpaired usage {'row' if extra == 1 else 'rows'}"
        for service, runs, completed, completed_pairs, completed_named, unknown, paired, named, extra in rows
    ) or "no records"


def stopped_checkouts(db: sqlite3.Connection) -> str:
    """Older versions locked a checkout. Now it keeps its status and says why it can not be used."""
    rows = db.execute("""SELECT status, COUNT(*) FROM org_workspaces
        WHERE deleted=0 AND (status='indeterminate' OR COALESCE(reason,'')<>'') GROUP BY 1 ORDER BY 1""").fetchall()
    return ", ".join(f"{status} {count}" for status, count in rows) or "none"


def first_answer(db: sqlite3.Connection) -> str:
    """From the owner's message to the next answer in the same chat."""
    waits = sorted(ms / 60_000 for (ms,) in db.execute("""SELECT (SELECT MIN(a.created_at) FROM messages a
            WHERE a.team_id=m.team_id AND a.recipient='user' AND a.created_at>=m.created_at) - m.created_at
        FROM messages m WHERE m.sender='user'""") if ms is not None)
    if not waits:
        return "no messages"
    at = lambda share: waits[min(len(waits) - 1, int(len(waits) * share))]
    return f"median {at(.5):.1f} min, nine of ten within {at(.9):.1f} min"


def waiting(db: sqlite3.Connection) -> str:
    """Messages that an agent has not read for three hours, counted from the last message."""
    return str(db.execute("""SELECT COUNT(*) FROM inbox i JOIN messages m ON m.id=i.message_id
        WHERE i.delivered_at IS NULL AND m.created_at < (SELECT MAX(created_at) FROM messages) - ?""",
                          (UNREAD_MS,)).fetchone()[0])


MEASURES = {
    "Failed although the program succeeded": failed_with_success_code,
    "Requests to projects without a result": requests_without_result,
    "Use per service": input_per_service,
    "Run and usage coverage": run_coverage,
    "Checkouts that can not be used": stopped_checkouts,
    "Time to an answer": first_answer,
    "Messages unread for three hours": waiting,
}


def measure(db: sqlite3.Connection) -> dict[str, str]:
    out = {}
    for name, read in MEASURES.items():
        try:
            out[name] = read(db)
        except sqlite3.OperationalError as error:
            # An older copy can lack a table or a column.
            out[name] = f"not measured ({error})"
    return out


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("copy")
    parser.add_argument("older", nargs="?")
    args = parser.parse_args()
    now = measure(open_copy(args.copy))
    before = measure(open_copy(args.older)) if args.older else {}
    for name, value in now.items():
        print(f"{name}: {value}")
        if name in before:
            print(f"    before: {before[name]}")


if __name__ == "__main__":
    main()
