#!/usr/bin/env python3
"""Tests for the pipeline scripts, run with `python3 -m unittest discover -s scripts`."""
import importlib.util
import io
import json
import os
import plistlib
import shutil
import struct
import unittest
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
WORK = os.path.join(HERE, "..", "build", "script-tests")


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


make_source = load("make-source")
check_ipa = load("check-ipa")

INFO = {
    "CFBundleIdentifier": "org.antonlocal.app",
    "CFBundleExecutable": "Jarvis",
    "CFBundleShortVersionString": "0.1.0",
    "CFBundleVersion": "7",
    "MinimumOSVersion": "17.0",
    "CFBundleIcons": {"CFBundlePrimaryIcon": {"CFBundleIconName": "AppIcon"}},
    "NSAppTransportSecurity": {"NSAllowsLocalNetworking": True},
    "NSMicrophoneUsageDescription": "mik",
    "NSLocalNetworkUsageDescription": "nät",
    "NSCameraUsageDescription": "kamera",
}


def macho(cpu=0x0100000C, platform=2, minimum=17 << 16, signed=False):
    commands = [struct.pack("<6I", 0x32, 24, platform, minimum, minimum, 0)]
    if signed:
        commands.append(struct.pack("<4I", 0x1D, 16, 0, 0))
    body = b"".join(commands)
    return struct.pack("<8I", 0xFEEDFACF, cpu, 0, 2, len(commands), len(body), 0, 0) + body


def fake_ipa(name, info=None, exe=macho(), extra=()):
    os.makedirs(WORK, exist_ok=True)
    path = os.path.join(WORK, name)
    with zipfile.ZipFile(path, "w") as z:
        z.writestr("Payload/Jarvis.app/Info.plist", plistlib.dumps(info or INFO))
        z.writestr("Payload/Jarvis.app/Jarvis", exe)
        z.writestr("Payload/Jarvis.app/Assets.car", b"car")
        for file, data in extra:
            z.writestr(file, data)
    return path


class GlodResourcesTests(unittest.TestCase):
    def test_share_inbox_is_isolated_from_widget_and_pairing(self):
        with open(os.path.join(HERE, "..", "project.yml"), encoding="utf-8") as source:
            project = source.read()
        self.assertIn("- target: AntonShare", project)
        self.assertEqual(project.count("group.org.antonlocal.inbox"), 2)
        share = project.split("\n  AntonShare:", 1)[1].split("\n  AntonStatus:", 1)[0]
        self.assertIn("com.apple.share-services", share)
        self.assertIn("NSExtensionActivationSupportsFileWithMaxCount", share)
        self.assertIn("NSExtensionActivationSupportsImageWithMaxCount", share)
        self.assertIn("NSExtensionActivationSupportsWebURLWithMaxCount", share)
        self.assertNotIn("App/Sources", share)
        self.assertNotIn("group.org.antonlocal.app", share)
        self.assertNotIn("group.org.antonlocal.inbox", project.split("\n  AntonStatus:", 1)[1])


    def test_widget_is_embedded_with_the_same_group_and_no_private_client(self):
        with open(os.path.join(HERE, "..", "project.yml"), encoding="utf-8") as source:
            project = source.read()
        self.assertIn("- target: AntonStatus", project)
        self.assertIn("NSSupportsLiveActivities: true", project)
        self.assertEqual(project.count("group.org.antonlocal.app"), 2)
        widget = project.split("  AntonStatus:", 1)[1].split("schemes:", 1)[0]
        self.assertIn("com.apple.widgetkit-extension", widget)
        self.assertNotIn("App/Sources", widget)
        self.assertNotIn("App/Resources", widget)

    def test_system_prompts_match_the_shared_catalog(self):
        strings = load("make-strings")
        with open(os.path.join(HERE, "..", "project.yml"), encoding="utf-8") as source:
            project = source.read()
        for key, text in strings.USAGE.items():
            self.assertIn(f'{key}: "{text}"', project)
        expected = dict(strings.files())
        self.assertEqual(len(expected), 42)
        for path, content in expected.items():
            with open(path, encoding="utf-8") as source:
                self.assertEqual(source.read(), content, path)

    def test_every_target_declares_its_stored_settings(self):
        with open(os.path.join(HERE, "..", "PrivacyInfo.xcprivacy"), "rb") as source:
            manifest = plistlib.load(source)
        self.assertFalse(manifest["NSPrivacyTracking"])
        self.assertEqual(manifest["NSPrivacyAccessedAPITypes"][0]["NSPrivacyAccessedAPITypeReasons"], ["CA92.1"])
        with open(os.path.join(HERE, "..", "project.yml"), encoding="utf-8") as source:
            self.assertEqual(source.read().count("- path: PrivacyInfo.xcprivacy"), 3)

    def test_anton_icon_has_the_two_brand_colours(self):
        icon = load("make-icon")
        self.assertEqual(icon.pixel(475, 420), (247, 246, 245))
        self.assertEqual(icon.pixel(652, 606), (255, 173, 132))
        self.assertEqual(icon.pixel(0, 0), (9, 10, 15))

    def test_mobile_art_and_fonts_are_bundled(self):
        root = os.path.join(HERE, "..")
        with open(os.path.join(root, "project.yml"), encoding="utf-8") as source:
            project = source.read()
        for asset, signature in [("glod.mp4", b"ftyp"), ("glod-poster.png", b"PNG"),
                                 ("instrumentserif.ttf", b"head"), ("manrope.ttf", b"head")]:
            with open(os.path.join(root, "App", "Resources", asset), "rb") as source:
                self.assertIn(signature, source.read(1024))
            if asset.endswith(".ttf"):
                self.assertIn(asset, project)


class SampleHostTests(unittest.TestCase):
    def test_sample_host_serves_todays_examples_and_remembers_answers(self):
        sample = load("sample-host")
        host = sample.Host()
        code, state = host.get("/api/state", {})
        self.assertEqual(code, 200)
        self.assertLess(abs(state["now"] - state["jarvis"][-1]["at"]), 60_000)
        for team in host.teams:
            self.assertIn(team, [t["id"] for t in state["teams"]])
        host.post("/api/decide", {"id": "6f70819203a4", "allow": True})
        self.assertEqual([p["id"] for p in host.teams["4d5e6f708192"]["perms"]], ["708192a3b4c5"])
        _, reply = host.post("/api/say", {"text": "Hi"})
        self.assertEqual(host.get("/api/state", {})[1]["jarvis"][-1]["id"], reply["message_id"])


class MakeSourceTests(unittest.TestCase):
    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(WORK, ignore_errors=True)

    def source(self, previous=None):
        info, size, sha = make_source.read_ipa(fake_ipa("a.ipa"))
        return make_source.build_source(info, size, sha, "https://x.invalid/Jarvis.ipa", "https://x.invalid/icon.png",
                                        "https://x.invalid/source.json", "Nytt", "2026-12-16T12:00:00Z", previous)

    def test_installer_names_match_the_iphone_app(self):
        manifest = self.source()
        app = manifest["apps"][0]
        self.assertEqual((manifest["name"], app["name"]), ("Anton", "Anton"))
        self.assertNotIn("Jarvis", app["localizedDescription"])

    def test_has_every_field_altstore_and_sidestore_read(self):
        s = self.source()
        self.assertEqual(make_source.validate(s), [])
        self.assertEqual(s["identifier"], "org.antonlocal.app.source")
        app = s["apps"][0]
        v = app["versions"][0]
        self.assertEqual((v["version"], v["buildVersion"], v["minOSVersion"]), ("0.1.0", "7", "17.0"))
        self.assertEqual(len(v["sha256"]), 64)
        self.assertEqual(app["downloadURL"], v["downloadURL"], "flat fields for older SideStore")
        self.assertEqual(set(app["appPermissions"]["privacy"]),
                         {"NSMicrophoneUsageDescription", "NSLocalNetworkUsageDescription", "NSCameraUsageDescription"})

    def test_keeps_older_versions_newest_first(self):
        first = self.source()
        first["apps"][0]["versions"][0]["buildVersion"] = "6"
        s = self.source(previous=first)
        self.assertEqual([v["buildVersion"] for v in s["apps"][0]["versions"]], ["7", "6"])
        again = self.source(previous=s)
        self.assertEqual([v["buildVersion"] for v in again["apps"][0]["versions"]], ["7", "6"], "no duplicates")

    def test_refuses_another_bundle_id(self):
        info = dict(INFO, CFBundleIdentifier="com.other")
        with self.assertRaises(SystemExit):
            make_source.build_source(info, 1, "0" * 64, "u", "i", "s", "", "d")


class CheckIpaTests(unittest.TestCase):
    def test_anton_archive_requires_both_matching_extensions(self):
        for version in ["7", "8"]:
            path = fake_ipa("extensions.ipa", dict(INFO, NSSupportsLiveActivities=True))
            problems, _ = check_ipa.check(path)
            self.assertTrue(any("AntonStatus" in p for p in problems))
            self.assertTrue(any("AntonShare" in p for p in problems))
            with zipfile.ZipFile(path, "a") as z:
                for name, suffix, point in [("AntonStatus", "status", "com.apple.widgetkit-extension"),
                                            ("AntonShare", "share", "com.apple.share-services")]:
                    root = f"Payload/Jarvis.app/PlugIns/{name}.appex/"
                    info = dict(INFO, CFBundleExecutable=name, CFBundleVersion=version,
                                CFBundleIdentifier="org.antonlocal.app." + suffix,
                                NSExtension={"NSExtensionPointIdentifier": point})
                    z.writestr(root + "Info.plist", plistlib.dumps(info))
                    z.writestr(root + name, macho())
            problems, _ = check_ipa.check(path)
            if version == "7":
                self.assertEqual(problems, [])
            else:
                self.assertEqual(len([p for p in problems if "CFBundleVersion" in p]), 2)

    def test_good_ipa_passes(self):
        problems, _ = check_ipa.check(fake_ipa("ok.ipa"), "0.1.0", "7")
        self.assertEqual(problems, [])

    def test_only_an_unsigned_arm64_device_build_passes(self):
        for exe, expected in [(macho(cpu=0x01000007), "arm64"), (macho(platform=7), "on a device"),
                              (macho(minimum=18 << 16), "expected iOS 17.0"), (macho(signed=True), "code signature"),
                              (macho() + b"<key>aps-environment</key>", "free account"), (macho()[:40], "damaged"), (b"\xca\xfe\xba\xbe" + b"\0" * 60, "single-architecture")]:
            with self.subTest(expected):
                problems, _ = check_ipa.check(fake_ipa("exe.ipa", exe=exe))
                self.assertTrue(any(expected in p for p in problems), problems)
        problems, _ = check_ipa.check(fake_ipa("os.ipa", dict(INFO, MinimumOSVersion="18.0")))
        self.assertTrue(any("MinimumOSVersion" in p for p in problems))

    def test_signing_files_keys_and_stray_parts_fail(self):
        app = "Payload/Jarvis.app/"
        for file, data in [(app + "embedded.mobileprovision", b"x"), (app + "_CodeSignature/CodeResources", b"x"),
                           (app + "PlugIns/AntonShare.appex/embedded.mobileprovision", b"x"),
                           (app + "dev.p12", b"x"), (app + "link.txt", b"?k=" + b"0f" * 32),
                           (app + "Frameworks/a.dylib", macho(signed=True)),
                           (app + "PlugIns/AntonShare.appex/Info.plist", b"x"), ("Payload/Other.app/Info.plist", b"x"),
                           ("README", b"x")]:
            with self.subTest(file):
                problems, _ = check_ipa.check(fake_ipa("extra.ipa", extra=[(file, data)]))
                self.assertTrue(problems)

    def test_sideload_variant_drops_both_extensions_and_the_groups(self):
        with open(os.path.join(HERE, "..", "sideload.yml"), encoding="utf-8") as source:
            spec = source.read()
        with open(os.path.join(HERE, "..", "project.yml"), encoding="utf-8") as source:
            project = source.read()
        self.assertIn("include:\n  - project.yml", spec)
        self.assertIn("dependencies:REPLACE:\n      - package: JarvisKit\n    entitlements:\n      properties:REPLACE: {}", spec)
        self.assertIn("NSSupportsLiveActivities: false", spec)
        self.assertNotIn("target:", spec)
        self.assertIn(f'IPHONEOS_DEPLOYMENT_TARGET: "{check_ipa.MIN_IOS}"', project)

    def test_the_app_never_assumes_its_signed_identity(self):
        """A sideloading tool changes the team and bundle ID, so the code may only use the default Keychain group."""
        root = os.path.join(HERE, "..")
        for folder in ("App", "Inbox", "Shared", "Share", "Widget"):
            for path, _, names in os.walk(os.path.join(root, folder)):
                for name in (n for n in names if n.endswith(".swift")):
                    with open(os.path.join(path, name), encoding="utf-8") as source:
                        self.assertNotRegex(source.read(), r"kSecAttrAccessGroup\b|bundleIdentifier", name)

    def test_wrong_build_and_missing_usage_text_fail(self):
        info = dict(INFO)
        del info["NSMicrophoneUsageDescription"]
        problems, _ = check_ipa.check(fake_ipa("bad.ipa", info), "0.1.0", "8")
        self.assertTrue(any("build" in p for p in problems))
        self.assertTrue(any("NSMicrophoneUsageDescription" in p for p in problems))

    def test_not_macho_fails(self):
        problems, _ = check_ipa.check(fake_ipa("text.ipa", exe=b"#!/bin/sh"))
        self.assertTrue(any("Mach-O" in p for p in problems))


if __name__ == "__main__":
    unittest.main()
