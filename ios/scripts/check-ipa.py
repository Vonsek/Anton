#!/usr/bin/env python3
"""Checks that an unsigned device package is complete and holds no signing files or keys.

    python3 scripts/check-ipa.py Anton.ipa --version 0.1.0 --build 12
"""
import argparse
import importlib.util
from pathlib import Path
import plistlib
import re
import struct
import sys
import zipfile

BUNDLE_ID = "org.antonlocal.app"
APP_DIR = "Payload/Jarvis.app/"
REQUIRED_USAGE = ("NSMicrophoneUsageDescription", "NSLocalNetworkUsageDescription", "NSCameraUsageDescription")
MIN_IOS = "17.0"
MACHO_64 = b"\xcf\xfa\xed\xfe"
MACHO_FAT = (b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf")
ARM64, LC_CODE_SIGNATURE, LC_BUILD_VERSION, PLATFORM_IOS = 0x0100000C, 0x1D, 0x32, 2
SIGNING = re.compile(r"(^|/)(_CodeSignature/|SC_Info/|embedded\.mobileprovision$|[^/]*\.(xcent|entitlements|cer|p8|pfx)$)", re.I)

# A free Apple account cannot sign push, app groups, iCloud, associated domains and the like.
RESTRICTED = re.compile(rb"aps-environment|com\.apple\.(?:security\.application-groups|developer\.[a-z-]+)")


def load_scanner():
    spec = importlib.util.spec_from_file_location("scan_secrets", Path(__file__).with_name("scan-secrets.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


SCANNER = load_scanner()


def macho_problems(name: str, data: bytes, main: bool) -> list[str]:
    """Only a thin, unsigned arm64 file is expected. The app and its extensions must target MIN_IOS."""
    if data[:4] != MACHO_64:
        return [f"{name} is not a single-architecture 64-bit Mach-O file"]
    problems = []
    try:
        cpu, _, _, count = struct.unpack_from("<4I", data, 4)
        if cpu != ARM64:
            problems.append(f"{name} is not built for arm64")
        offset, target = 32, None
        for _ in range(count):
            command, size = struct.unpack_from("<2I", data, offset)
            if size < 8:
                raise struct.error("invalid load command")
            if command == LC_CODE_SIGNATURE:
                problems.append(f"{name} has a code signature")
            if command == LC_BUILD_VERSION:
                platform, minimum = struct.unpack_from("<2I", data, offset + 8)
                target = (platform, f"{minimum >> 16}.{minimum >> 8 & 255}")
            offset += size
        if main and target != (PLATFORM_IOS, MIN_IOS):
            problems.append(f"{name} targets {target}, expected iOS {MIN_IOS} on a device")
    except struct.error as error:
        problems.append(f"{name} is a damaged Mach-O file ({error})")
    return problems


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
            if info.get("CFBundleExecutable") != name:
                problems.append(f"{name} has the wrong executable name")
            problems.extend(macho_problems(name, archive.read(root + name), main=True))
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
        elif any("/PlugIns/" in n or "/Extensions/" in n for n in names):
            problems.append("the variant without extensions contains one")
        apps = {n.split("/")[1] for n in names if n.count("/") > 1}
        if apps != {"Jarvis.app"}:
            problems.append(f"Payload/ must hold one app, found {sorted(apps)}")
        if info.get("CFBundleIdentifier") != BUNDLE_ID:
            problems.append(f"bundle id is {info.get('CFBundleIdentifier')!r}, expected {BUNDLE_ID!r}")
        exe = info.get("CFBundleExecutable")
        if not exe or APP_DIR + exe not in names:
            problems.append(f"executable {exe!r} is missing")
        else:
            binary = z.read(APP_DIR + exe)
            problems.extend(macho_problems(exe, binary, main=True))
            asked = RESTRICTED.search(binary)
            if asked and not info.get("NSSupportsLiveActivities"):
                problems.append(f"{exe} asks for {asked.group().decode()}, which a free account cannot sign")
        for key in ("CFBundleShortVersionString", "CFBundleVersion", "MinimumOSVersion"):
            value = str(info.get(key, ""))
            if not value or "$(" in value:
                problems.append(f"{key} is not set: {value!r}")
        if str(info.get("MinimumOSVersion")) != MIN_IOS:
            problems.append(f"MinimumOSVersion is {info.get('MinimumOSVersion')!r}, expected {MIN_IOS!r}")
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
        mains = {APP_DIR + str(exe), *(f"{APP_DIR}PlugIns/{n}.appex/{n}" for n in ("AntonStatus", "AntonShare"))}
        for name in names:
            if SIGNING.search(name):
                problems.append(f"{name} is signing material; the package must stay unsigned")
            elif SCANNER.BAD_NAMES.search(name):
                problems.append(f"{name} is a file type that must never be shipped")
            data = z.read(name)
            if name not in mains and (data[:4] == MACHO_64 or data[:4] in MACHO_FAT):
                problems.extend(macho_problems(name, data, main=False))
            problems.extend(f"{name} looks like it holds a {kind}" for kind, rx in SCANNER.COMPILED.items() if rx.search(data))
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
          f"arm64, min iOS {info['MinimumOSVersion']}, unsigned, "
          f"{'with' if info.get('NSSupportsLiveActivities') else 'without'} extensions")


if __name__ == "__main__":
    main()
