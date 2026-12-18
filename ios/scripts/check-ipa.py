#!/usr/bin/env python3
"""Checks that an unsigned IPA is shaped the way SideStore expects before it is uploaded.

    python3 scripts/check-ipa.py Jarvis.ipa --version 0.1.0 --build 12
"""
import argparse
import plistlib
import sys
import zipfile

BUNDLE_ID = "org.antonlocal.app"
APP_DIR = "Payload/Jarvis.app/"
REQUIRED_USAGE = ("NSMicrophoneUsageDescription", "NSLocalNetworkUsageDescription", "NSCameraUsageDescription")
MACHO_MAGICS = {b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xfe\xed\xfa\xcf", b"\xbe\xba\xfe\xca"}


def extension_problems(archive: zipfile.ZipFile, parent: dict) -> list[str]:
    problems = []
    for name, suffix, point in [("AntonStatus", "status", "com.apple.widgetkit-extension"),
                                ("AntonShare", "share", "com.apple.share-services")]:
        root = f"{APP_DIR}PlugIns/{name}.appex/"
        try:
            info = plistlib.loads(archive.read(root + "Info.plist"))
            if info.get("CFBundleIdentifier") != f"{BUNDLE_ID}.{suffix}":
                problems.append(f"{name} has the wrong bundle identifier")
            if info.get("NSExtension", {}).get("NSExtensionPointIdentifier") != point:
                problems.append(f"{name} has the wrong extension point")
            for key in ["CFBundleShortVersionString", "CFBundleVersion"]:
                if info.get(key) != parent.get(key):
                    problems.append(f"{name} {key} differs from the app")
            if info.get("CFBundleExecutable") != name or archive.read(root + name)[:4] not in MACHO_MAGICS:
                problems.append(f"{name} is missing a Mach-O executable")
        except (KeyError, plistlib.InvalidFileException) as error:
            problems.append(f"{name} missing or invalid extension ({error})")
    return problems


def check(path, version=None, build=None):
    problems = []
    with zipfile.ZipFile(path) as z:
        names = z.namelist()
        outside = [n for n in names if not n.startswith("Payload/")]
        if outside:
            problems.append(f"files outside Payload/: {outside[:5]}")
        if APP_DIR + "Info.plist" not in names:
            return [f"{APP_DIR}Info.plist is missing"], {}
        info = plistlib.loads(z.read(APP_DIR + "Info.plist"))

        if info.get("NSSupportsLiveActivities"):
            problems.extend(extension_problems(z, info))
        if info.get("CFBundleIdentifier") != BUNDLE_ID:
            problems.append(f"bundle id is {info.get('CFBundleIdentifier')!r}, expected {BUNDLE_ID!r}")
        exe = info.get("CFBundleExecutable")
        if not exe or APP_DIR + exe not in names:
            problems.append(f"executable {exe!r} is missing")
        else:
            head = z.read(APP_DIR + exe)[:4]
            if head not in MACHO_MAGICS:
                problems.append(f"executable is not Mach-O (starts with {head!r})")
        for key in ("CFBundleShortVersionString", "CFBundleVersion", "MinimumOSVersion"):
            value = str(info.get(key, ""))
            if not value or "$(" in value:
                problems.append(f"{key} is not set: {value!r}")
        if version and info.get("CFBundleShortVersionString") != version:
            problems.append(f"version is {info.get('CFBundleShortVersionString')!r}, expected {version!r}")
        if build and str(info.get("CFBundleVersion")) != str(build):
            problems.append(f"build is {info.get('CFBundleVersion')!r}, expected {build!r}")
        for key in REQUIRED_USAGE:
            if not info.get(key):
                problems.append(f"{key} is missing")
        ats = info.get("NSAppTransportSecurity", {})
        if ats.get("NSAllowsArbitraryLoads"):
            problems.append("NSAllowsArbitraryLoads must stay off")
        if not ats.get("NSAllowsLocalNetworking"):
            problems.append("NSAllowsLocalNetworking is missing")
        if not any(n.startswith(APP_DIR) and n.endswith("Assets.car") for n in names):
            problems.append("Assets.car (app icon) is missing")
        if not info.get("CFBundleIcons") and not info.get("CFBundleIconName"):
            problems.append("no app icon in Info.plist")
        if any(n.endswith("embedded.mobileprovision") for n in names):
            problems.append("a provisioning profile is embedded; the IPA must stay unsigned")
    return problems, info


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("ipa")
    ap.add_argument("--version")
    ap.add_argument("--build")
    a = ap.parse_args()
    problems, info = check(a.ipa, a.version, a.build)
    if problems:
        for p in problems:
            print(f"::error::{p}")
        sys.exit(1)
    print(f"IPA ok: {info['CFBundleIdentifier']} {info['CFBundleShortVersionString']} ({info['CFBundleVersion']}), "
          f"min iOS {info['MinimumOSVersion']}, executable {info['CFBundleExecutable']}")


if __name__ == "__main__":
    main()
