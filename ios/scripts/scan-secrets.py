#!/usr/bin/env python3
"""Fails if anything that looks like a key, token or signing file is about to be shipped.

    python3 scripts/scan-secrets.py --git          # every tracked file
    python3 scripts/scan-secrets.py Payload/       # a built app
"""
import os
import re
import subprocess
import sys

PATTERNS = {
    "GitHub token": rb"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,})",
    "AWS access key": rb"\bAKIA[0-9A-Z]{16}\b",
    "OpenAI-style key": rb"\bsk-(?:proj-|ant-)?[A-Za-z0-9_-]{24,}",
    "Groq key": rb"\bgsk_[A-Za-z0-9]{30,}",
    "Google API key": rb"\bAIza[0-9A-Za-z_-]{35}\b",
    "Slack token": rb"\bxox[abposr]-[A-Za-z0-9-]{10,}",
    "Private key": rb"-----BEGI[N] [A-Z ]*PRIVATE KEY-----",
    "Jarvis phone key (64 hex)": rb"(?<![0-9A-Fa-f])[0-9a-f]{64}(?![0-9A-Fa-f])",
    "Bearer token": rb"Bearer [A-Za-z0-9._-]{30,}",
}
BAD_NAMES = re.compile(r"(^|/)(\.env(\..*)?|.*\.p12|.*\.mobileprovision|.*\.pem|.*\.key|credentials\.json)$", re.I)
COMPILED = {name: re.compile(p) for name, p in PATTERNS.items()}


def files_from(args):
    if args == ["--git"]:
        out = subprocess.run(["git", "ls-files", "-z"], capture_output=True, check=True).stdout
        return [f for f in out.decode().split("\0") if f]
    found = []
    for root in args:
        if os.path.isfile(root):
            found.append(root)
            continue
        for d, _, names in os.walk(root):
            found.extend(os.path.join(d, n) for n in names)
    return found


def main():
    args = sys.argv[1:] or ["--git"]
    hits = []
    files = files_from(args)
    for path in files:
        norm = path.replace(os.sep, "/")
        if BAD_NAMES.search(norm):
            hits.append(f"{norm}: file type that must never be shipped")
            continue
        try:
            with open(path, "rb") as f:
                data = f.read()
        except OSError:
            continue
        for name, rx in COMPILED.items():
            if rx.search(data):
                hits.append(f"{norm}: looks like a {name}")
    if hits:
        for h in hits:
            print(f"::error::{h}")
        sys.exit(1)
    print(f"No secrets found in {len(files)} files.")


if __name__ == "__main__":
    main()
