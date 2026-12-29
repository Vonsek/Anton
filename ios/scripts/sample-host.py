#!/usr/bin/env python3
"""A stand-in for Anton on Windows that serves the recorded examples to the Simulator.

    python3 scripts/sample-host.py build/sample-host 8443

Writes a certificate for localhost to the folder. It only listens on this computer.
Add --interactive to switch simulated responses from the terminal during a manual run.
"""
from __future__ import annotations

import http.server
from collections.abc import Iterable
import json
from pathlib import Path
import re
import ssl
import subprocess
import sys
import threading
import time
import urllib.parse
from typing import TypedDict
from uuid import UUID

KEY = "samplekey" * 4
FIXTURES = Path(__file__).resolve().parents[1] / "JarvisKit/Tests/JarvisKitTests/Fixtures"
MessageFields = TypedDict("MessageFields", {"id": str, "from": str, "to": str, "text": str, "at": int})
Hit = TypedDict("Hit", {"id": str, "team": str, "team_name": str, "from": str, "text": str, "at": int})


class Message(MessageFields, total=False):
    linked: str


def search_preview(text: str) -> str:
    # threads::links::plain leaves ordinary headings and external URLs alone.
    def title(match: re.Match[str]) -> str:
        address = match[2]
        chat = address.partition("/")[0]
        known = chat == "anton-direct" or chat.startswith("anton-direct-") or re.fullmatch(r"[a-fA-F0-9]{12}", chat)
        return match[1] if known and len(address) < 159 else match[0]

    plain = re.sub(r"\[([^\[\]]*)\]\(#([a-zA-Z0-9-]+(?:/[a-zA-Z0-9-]+)?)\)", title, text)
    line = " ".join(plain.split())
    return line[:120] + ("…" if len(line) > 120 else "")


def example(name):
    return json.loads((FIXTURES / f"contract-{name}.json").read_text(encoding="utf-8"))


def moved(value, by):
    """The examples were recorded at one moment. Move every time in them to today."""
    if isinstance(value, dict):
        return {k: moved(v, by) for k, v in value.items()}
    if isinstance(value, list):
        return [moved(v, by) for v in value]
    return value + by if type(value) is int and value > 1_700_000_000_000 else value


class Host:
    def __init__(self) -> None:
        state = example("state")
        by = int(time.time() * 1000) - state["now"]
        self.state = moved(state, by)
        project = moved(example("project"), by)
        thread = moved(example("thread"), by)
        self.teams = {t["id"]: t for t in (thread, project)}
        # Show a stopped lead alongside the tester's failure without changing the recorded fixtures.
        lead = next(m for m in project["members"] if m["lead"])
        lead.update(status="paused", activity="Stoppad av dig")
        self.state["needs"].append({
            "kind": "paused", "team": project["id"], "team_name": project["name"],
            "member": lead["id"], "member_name": lead["name"], "at": lead["at"], "detail": lead["activity"],
        })
        self.add_interrupted_trip()
        self.receipts: dict[UUID, tuple[str, str]] = {}
        self.replies = example("replies")
        self.sent = 0
        self.lock = threading.Lock()
        self.scenario = "200"

    def add_interrupted_trip(self) -> None:
        # A partial answer in the existing ferry thread must be reviewable before retrying.
        trip = next(t for t in self.state["teams"] if t["id"] == "anton-direct-3c4d5e6f7081")
        warning = "Arbetet avbröts. Delar kan redan vara utförda. Vid nytt försök kontrollerar Anton läget först."
        trip.update(launched=True, status="error", headline=warning)
        member = {"id": "e30000000001", "name": "Anton", "status": "error",
                  "at": trip["last"]["at"] + 1, "error": warning}
        self.teams[trip["id"]] = {
            "id": trip["id"], "name": trip["name"], "launched": True, "status": "error",
            "headline": warning, "members": [member], "perms": [],
            "messages": [
                {"id": "b30000000001", "from": "user", "to": "Anton", "text": "Check the ferry departure.",
                 "at": trip["last_turn"]["started_at"]},
                {"id": "b30000000002", "to": "user", **trip["last"]},
            ],
        }
        self.state["needs"].append({
            "kind": "fix", "team": trip["id"], "team_name": trip["name"], "interrupted": True,
            "member": member["id"], "member_name": member["name"], "at": member["at"], "detail": warning,
        })

    def direct(self, team: str) -> bool:
        return team == self.state["jarvis_team"] or team.startswith("anton-direct-")

    def owner_messages(self, team: str) -> list[Message]:
        chat = self.teams.get(team, {})
        main = team == self.state["jarvis_team"]
        rows: list[Message] = self.state["jarvis"] if main else chat.get("messages", [])
        direct = self.direct(team)
        lead = next((m["name"] for m in chat.get("members", []) if m.get("lead")), None)

        def visible(row: Message) -> bool:
            sender, recipient = row["from"], row["to"]
            return (recipient == "user" or (direct and sender in ("discord", "@anton"))
                    or (sender == "user" and (direct or recipient in ("lead", lead))))

        # Equivalent to Store.owner_messages ordering by creation time, then rowid.
        return sorted(filter(visible, rows), key=lambda row: row["at"])

    def search(self, raw: str) -> list[Hit]:
        term = raw.strip().lower()
        if not term:
            return []
        hits: list[Hit] = []
        for chat in self.state["teams"]:
            team = chat["id"]
            if team in self.state.get("archived", []):
                continue
            target = "jarvis" if team == self.state["jarvis_team"] else team
            names = {"user": "Du", "lead": "Anton" if self.direct(team) else "Lead", "discord": "Discord"}
            for row in self.owner_messages(team)[-400:]:
                # Windows searches the original text but displays its plain, single-line preview.
                original = row.get("linked", row["text"])
                if term not in original.lower():
                    continue
                hits.append({"id": row["id"], "team": target, "team_name": chat["name"], "at": row["at"],
                             "from": names.get(row["from"], row["from"]), "text": search_preview(original)})
        hits.sort(key=lambda hit: hit["at"], reverse=True)
        return hits[:20]

    def get(self, path: str, query: dict[str, list[str]]) -> tuple[int, dict[str, object]]:
        if path == "/api/state":
            return 200, dict(self.state, now=int(time.time() * 1000))
        if path == "/api/team":
            team = self.teams.get(query.get("id", [""])[0])
            return (200, team) if team else (404, {"error": "Teamet finns inte"})
        if path == "/api/search":
            return 200, {"hits": self.search(query.get("q", [""])[0])}
        if path == "/api/history":
            team_id = query.get("team", [""])[0]
            until = query.get("until", [""])[0]
            rows = self.owner_messages(team_id)
            for end, row in enumerate(rows, start=1):
                if row["id"] == until:
                    return 200, {"team": team_id, "messages": rows[max(0, end - 60):end]}
            return 404, {"error": "Message not found"}
        return 404, {"error": "Not in the sample"}

    def retry(self, body: dict[str, object]) -> tuple[int, dict[str, object]]:
        at = body.get("at")
        if type(at) is not int:
            return 400, {"error": "Missing error timestamp."}
        kind, status = ("paused", "paused") if body.get("paused") is True else ("fix", "error")
        for need in self.state["needs"]:
            if need["kind"] != kind or need["member"] != body.get("member") or need["at"] != at:
                continue
            for member in self.teams[need["team"]]["members"]:
                if member["id"] == need["member"] and member["status"] == status and member["at"] == at:
                    member.update(status="idle", activity="Redo", error=None, at=int(time.time() * 1000))
                    if need.get("interrupted"):
                        summary = next(t for t in self.state["teams"] if t["id"] == need["team"])
                        summary.update(status="idle", headline="Redo")
                        self.teams[need["team"]].update(status="idle", headline="Redo")
                    self.state["needs"].remove(need)
                    return 200, {"ok": True, "message": "Försöker igen"}
        return 400, {"error": "This error is no longer current. Refresh to see the latest status."}

    def say(self, body: dict[str, object], delivery_id: str | None) -> tuple[int, dict[str, object]]:
        def field(name: str) -> str:
            value = body.get(name)
            return value.strip() if isinstance(value, str) else ""

        team = field("team")
        if team in ("", "jarvis"):
            team = self.state["jarvis_team"]
        main = team == self.state["jarvis_team"]
        if not main and team not in self.teams:
            return 400, {"error": "Teamet finns inte"}
        text = field("text")
        ask_id = field("ask")
        if not text and not body.get("files"):
            return 400, {"error": "Skriv något först"}

        # A delivery can be replayed after its question has disappeared from the dashboard.
        if delivery_id is not None:
            try:
                key = UUID(delivery_id)
            except ValueError:
                return 400, {"error": "Invalid delivery ID"}
            payload = json.dumps([team, field("to") or "lead", text, body.get("files") or []])
            if key in self.receipts:
                original, message_id = self.receipts[key]
                if original != payload:
                    return 400, {"error": "This delivery ID belongs to another request."}
                return 200, {"ok": True, "message": "Already delivered", "message_id": message_id}

        summary = next(t for t in self.state["teams"] if t["id"] == team)
        if ask_id:
            ask = next((q for q in summary["asks"] if q["id"] == ask_id), None)
            if ask is None or not any(
                text == f'> {ask["question"]}\n\n{option["label"]}' for option in ask["options"]
            ):
                return 400, {"error": "Frågan är redan besvarad"}
        self.sent += 1
        message_id = f"sent-{self.sent}"
        rows = self.state["jarvis"] if main else self.teams[team]["messages"]
        recipient = "Anton" if self.direct(team) else field("to") or "lead"
        rows.append({"id": message_id, "from": "user", "to": recipient, "text": text, "at": int(time.time() * 1000)})
        summary["asks"] = [
            question for question in summary["asks"] if not text.startswith(f'> {question["question"]}\n\n')
        ]
        if delivery_id is not None:
            self.receipts[key] = (payload, message_id)
        return 200, {"ok": True, "message": "Anton har fått det", "message_id": message_id}

    def post(
        self, path: str, body: dict[str, object], delivery_id: str | None = None,
    ) -> tuple[int, dict[str, object]]:
        if path == "/api/retry":
            return self.retry(body)
        if path == "/api/say":
            return self.say(body, delivery_id)
        if path == "/api/decide":
            self.state["needs"] = [n for n in self.state["needs"] if n.get("perm", {}).get("id") != body["id"]]
            for team in self.teams.values():
                team["perms"] = [p for p in team["perms"] if p["id"] != body["id"]]
        return 200, {"ok": True, "message": ""}


def scenarios(host: Host, commands: Iterable[str]) -> None:
    """Only the simulator operator can change a response. There is no HTTP control route."""
    for line in commands:
        mode = line.strip()
        if mode not in ("200", "401", "403", "503", "history-503"):
            print("Choose 200, 401, 403, 503 or history-503.", file=sys.stderr)
            continue
        with host.lock:
            host.scenario = mode


class Handler(http.server.BaseHTTPRequestHandler):
    host = Host()

    def answer(self, body: dict[str, object] | None) -> None:
        url = urllib.parse.urlsplit(self.path)
        with self.host.lock:
            mode = self.host.scenario
            value: str | dict[str, object]
            if mode == "503":
                code, value = 503, {"error": "Databasen är upptagen. Försök igen."}
            elif mode == "403":
                code, value = 403, "Mobilappen är avstängd i Anton (Inställningar › Kopplingar)."
            elif mode == "401" or self.headers.get("X-Jarvis-Key") != KEY:
                code, value = 401, "<!doctype html><h2>Anton</h2><p>Den här länken saknar nyckeln.</p>"
            elif mode == "history-503" and url.path == "/api/history" and body is None:
                code, value = 503, {"error": "Message history is unavailable"}
            elif body is None:
                code, value = self.host.get(url.path, urllib.parse.parse_qs(url.query, keep_blank_values=True))
            else:
                code, value = self.host.post(url.path, body, self.headers.get("Idempotency-Key"))
            if isinstance(value, str):
                kind = "text/html" if code == 401 else "text/plain"
                data = value.encode()
            else:
                kind = "application/json"
                data = json.dumps(value).encode()
        self.send_response(code)
        self.send_header("Content-Type", f"{kind}; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.answer(None)

    def do_POST(self):
        self.answer(json.loads(self.rfile.read(int(self.headers["Content-Length"])) or b"{}"))


def main() -> None:
    folder, port = Path(sys.argv[1]), int(sys.argv[2])
    folder.mkdir(parents=True, exist_ok=True)
    cert, private = folder / "localhost.crt", folder / "localhost.key"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-sha256", "-nodes", "-days", "30",
                    "-keyout", private, "-out", cert, "-subj", "/CN=localhost",
                    "-addext", "subjectAltName=DNS:localhost", "-addext", "extendedKeyUsage=serverAuth"], check=True)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, private)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    (folder / "link").write_text(f"https://localhost:{port}/?k={KEY}")
    if sys.argv[3:] == ["--interactive"]:
        print("Type 200, 401, 403, 503 or history-503 to change the sample host response.", flush=True)
        threading.Thread(target=scenarios, args=(Handler.host, sys.stdin), daemon=True).start()
    server.serve_forever()


if __name__ == "__main__":
    main()
