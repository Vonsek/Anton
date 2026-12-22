#!/usr/bin/env python3
"""A stand-in for Anton on Windows that serves the recorded examples to the Simulator.

    python3 scripts/sample-host.py build/sample-host 8443

Writes a certificate for localhost to the folder. It only listens on this computer.
"""
import http.server
import json
from pathlib import Path
import ssl
import subprocess
import sys
import threading
import time
import urllib.parse

KEY = "samplekey" * 4
FIXTURES = Path(__file__).resolve().parents[1] / "JarvisKit/Tests/JarvisKitTests/Fixtures"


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
    def __init__(self):
        state = example("state")
        by = int(time.time() * 1000) - state["now"]
        self.state = moved(state, by)
        self.teams = {t["id"]: moved(t, by) for t in (example("thread"), example("project"))}
        self.replies = example("replies")
        self.sent = 0
        self.lock = threading.Lock()

    def get(self, path, query):
        if path == "/api/state":
            return 200, dict(self.state, now=int(time.time() * 1000))
        if path == "/api/team":
            team = self.teams.get(query.get("id", [""])[0])
            return (200, team) if team else (404, {"error": "Teamet finns inte"})
        return 404, {"error": "Not in the sample"}

    def post(self, path, body):
        if path == "/api/say":
            self.sent += 1
            team = body.get("team") or self.state["jarvis_team"]
            row = {"id": f"sent-{self.sent}", "from": "user", "to": "Anton", "text": body["text"], "at": int(time.time() * 1000)}
            rows = self.state["jarvis"] if team == self.state["jarvis_team"] else self.teams[team]["messages"]
            rows.append(row)
            return 200, {"ok": True, "message": "Anton har fått det", "message_id": row["id"]}
        if path == "/api/decide":
            self.state["needs"] = [n for n in self.state["needs"] if n.get("perm", {}).get("id") != body["id"]]
            for team in self.teams.values():
                team["perms"] = [p for p in team["perms"] if p["id"] != body["id"]]
        return 200, {"ok": True, "message": ""}


class Handler(http.server.BaseHTTPRequestHandler):
    host = Host()

    def answer(self, body):
        url = urllib.parse.urlsplit(self.path)
        with self.host.lock:
            if self.headers.get("X-Jarvis-Key") != KEY:
                code, value = 401, {}
            elif body is None:
                code, value = self.host.get(url.path, urllib.parse.parse_qs(url.query))
            else:
                code, value = self.host.post(url.path, body)
            data = json.dumps(value).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.answer(None)

    def do_POST(self):
        self.answer(json.loads(self.rfile.read(int(self.headers["Content-Length"])) or b"{}"))


def main():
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
    server.serve_forever()


if __name__ == "__main__":
    main()
