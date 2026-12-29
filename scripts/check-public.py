#!/usr/bin/env python3
"""Check the tracked distribution without reading the user's data directory."""
import re
import subprocess
import sys
from pathlib import Path

root = Path(__file__).resolve().parents[1]
paths = subprocess.check_output(["git", "ls-files", "-z"], cwd=root).decode().split("\0")
blocked = re.compile(
    r"(?i)(?:^|/)(?:\.env(?:\..*)?|credentials.*|secrets\.json|data|accounts|target|node_modules|\.aws|\.ssh|\.idea|\.vscode|\.vs|logs|shots)(?:/|$)"
    r"|\.(?:db(?:-\w+)?|sqlite\d*|key|pem|pfx|p12|p8|cer|mobileprovision|bak|log|exe|dll|ipa|dmp|zip)$"
)
sensitive = re.compile(
    rb"(?i)-----BEGI[N] [^\n]{0,40}PRIVATE KEY|github_pat_[\w]{32,}|gh[pours]_[\w]{28,}"
    rb"|sk-(?:proj-|ant-)?[\w-]{25,}|\bAIza[\w-]{34,}|xox[baprs]-[\w-]{18,}"
    rb"|\bAKIA[A-Z0-9]{16}\b|https://(?:canary\.)?discord(?:app)?\.com/api/webhooks/\d+/"
    rb"|https?://[^\s/:]+:[^\s/@]+@|https?://[^/\s]+/[^\s]*[?&](?:key|token|secret)=[a-z0-9_-]{20,}"
    rb"|\b[a-z]:[\\/]+users[\\/]+[^\s<%$\\/\x22]{2,}[\\/]"
)
issues = []
checked = 0
for name in paths:
    if not name:
        continue
    path = root / name
    if blocked.search(name) or path.is_symlink() or not path.is_file():
        issues.append(f"{name} must not ship")
        continue
    content = path.read_bytes()
    if sensitive.search(content):
        issues.append(f"{name} contains a possible secret or personal path")
    checked += 1
if checked == 0:
    issues.append("no tracked files")
prefs = (root / "crates/jarvis-core/src/prefs.rs").read_text(encoding="utf-8")
for field in [
    "handover_on: false,", "handover_dir: String::new(),", "game_lock_file: String::new(),",
    "mobile_on: false,", "mobile_token: String::new(),", "selfbuild_every_h: 0,",
    "self_install: false,", "self_build_auto: false,", "discord_webhook: String::new(),", "ssh_hosts: String::new(),"
]:
    if field not in prefs:
        issues.append("unsafe or missing default for " + field.split(":")[0])
for f in ["selfbuild.rs", "paths.rs", "storage.rs"]:
    code = (root / "crates/jarvis-core/src" / f).read_text(encoding="utf-8")
    if re.search(r'(?im)^\s*(?:pub const DEFAULT_STORAGE_ROOT|Some\(PathBuf::from|build_root: PathBuf::from|worktrees_root: PathBuf::from)[^\n]*[A-Z]:[\\/]',code):
        issues.append(f"{f}: personal drive in default path")
for failure in issues:
    print(failure, file=sys.stderr)
print(f"Checked {checked} tracked files, {len(issues)} issues.")
sys.exit(1 if issues else 0)
