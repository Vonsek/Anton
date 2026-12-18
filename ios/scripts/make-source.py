#!/usr/bin/env python3
"""Builds an AltStore/SideStore source (source.json) for a built Jarvis.ipa.

Format checked against https://faq.altstore.io/developers/make-a-source and the SideStore
official source (github.com/SideStore/apps.json). Newer clients read `versions` (newest
first) and `appPermissions`; the flat `version`/`downloadURL`/`size` fields on the app are
kept for older SideStore builds. Version, build, minimum iOS and privacy texts are read from
the IPA itself, so the source always matches what is installed (AltStore refuses to
install when the permissions differ).

Nothing is published by this script; it only writes a file.

    python3 scripts/make-source.py --ipa Jarvis.ipa \
        --download-url https://example.invalid/Jarvis.ipa \
        --icon-url https://example.invalid/icon.png \
        --source-url https://example.invalid/source.json \
        [--previous old-source.json] [--notes "Vad som är nytt"] [--out source.json]
"""
import argparse
import datetime as dt
import hashlib
import json
import os
import plistlib
import sys
import zipfile

SOURCE_ID = "org.antonlocal.app.source"
BUNDLE_ID = "org.antonlocal.app"
DEVELOPER = "Anton"
DESCRIPTION = ("Jarvis i telefonen: chatta med Jarvis och teamens leads, svara Ja eller Nej "
               "på det som behöver dig och prata in meddelanden. Ansluter bara till din egen dator.")
TINT = "2E3B45"
KEEP_VERSIONS = 10


def read_ipa(path):
    with zipfile.ZipFile(path) as z:
        plist_name = next((n for n in z.namelist()
                           if n.startswith("Payload/") and n.count("/") == 2 and n.endswith(".app/Info.plist")), None)
        if not plist_name:
            raise SystemExit("no Payload/*.app/Info.plist in the IPA")
        info = plistlib.loads(z.read(plist_name))
    with open(path, "rb") as f:
        digest = hashlib.sha256(f.read()).hexdigest()
    return info, os.path.getsize(path), digest


def build_source(info, size, sha256, download_url, icon_url, source_url, notes, date, previous=None):
    if info.get("CFBundleIdentifier") != BUNDLE_ID:
        raise SystemExit(f"IPA bundle id {info.get('CFBundleIdentifier')!r} is not {BUNDLE_ID!r}")
    version = {
        "version": str(info["CFBundleShortVersionString"]),
        "buildVersion": str(info["CFBundleVersion"]),
        "date": date,
        "localizedDescription": notes,
        "downloadURL": download_url,
        "size": size,
        "sha256": sha256,
        "minOSVersion": str(info.get("MinimumOSVersion", "17.0")),
    }
    older = []
    if previous:
        for app in previous.get("apps", []):
            if app.get("bundleIdentifier") == BUNDLE_ID:
                older = [v for v in app.get("versions", [])
                         if (v.get("version"), v.get("buildVersion")) != (version["version"], version["buildVersion"])]
    versions = [version] + older[:KEEP_VERSIONS - 1]
    privacy = {k: v for k, v in sorted(info.items()) if k.endswith("UsageDescription")}
    app = {
        "name": "Jarvis",
        "bundleIdentifier": BUNDLE_ID,
        "developerName": DEVELOPER,
        "subtitle": "Dina AI-team i fickan",
        "localizedDescription": DESCRIPTION,
        "iconURL": icon_url,
        "tintColor": TINT,
        "category": "utilities",
        "screenshots": [],
        "versions": versions,
        "appPermissions": {"entitlements": [], "privacy": privacy},
        # Flat fields for older SideStore releases.
        "version": version["version"],
        "versionDate": date,
        "versionDescription": notes,
        "downloadURL": download_url,
        "size": size,
    }
    return {
        "name": "Jarvis",
        "identifier": SOURCE_ID,
        "sourceURL": source_url,
        "iconURL": icon_url,
        "tintColor": TINT,
        "apps": [app],
        "news": [],
    }


REQUIRED_APP = ("name", "bundleIdentifier", "developerName", "localizedDescription", "iconURL", "versions", "appPermissions")
REQUIRED_VERSION = ("version", "buildVersion", "date", "downloadURL", "size", "sha256", "minOSVersion")


def validate(source):
    problems = [k for k in ("name", "identifier", "sourceURL", "apps") if not source.get(k)]
    for app in source.get("apps", []):
        problems += [f"app.{k}" for k in REQUIRED_APP if k not in app]
        for i, v in enumerate(app.get("versions", [])):
            problems += [f"versions[{i}].{k}" for k in REQUIRED_VERSION if v.get(k) in (None, "")]
    return problems


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--ipa", required=True)
    ap.add_argument("--download-url", required=True)
    ap.add_argument("--icon-url", required=True)
    ap.add_argument("--source-url", required=True)
    ap.add_argument("--notes", default="")
    ap.add_argument("--date", help="ISO 8601; defaults to now (UTC)")
    ap.add_argument("--previous", help="an earlier source.json whose versions are kept")
    ap.add_argument("--out", default="source.json")
    a = ap.parse_args()

    info, size, sha = read_ipa(a.ipa)
    date = a.date or dt.datetime.now(dt.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")
    previous = None
    if a.previous and os.path.exists(a.previous):
        with open(a.previous, encoding="utf-8") as f:
            previous = json.load(f)
    source = build_source(info, size, sha, a.download_url, a.icon_url, a.source_url, a.notes, date, previous)
    problems = validate(source)
    if problems:
        raise SystemExit("source.json is missing: " + ", ".join(problems))
    with open(a.out, "w", encoding="utf-8") as f:
        json.dump(source, f, ensure_ascii=False, indent=2)
        f.write("\n")
    v = source["apps"][0]["versions"][0]
    print(f"wrote {a.out}: {v['version']} ({v['buildVersion']}), {v['size']} bytes, sha256 {v['sha256']}")


if __name__ == "__main__":
    sys.exit(main())
