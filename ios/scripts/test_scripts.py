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


class AppleContractTests(unittest.TestCase):
    def test_windows_fields_and_recorded_replies_cover_the_owner_controls(self) -> None:
        sample = load("sample-host")
        fields = sample.example("fields")
        state = sample.example("state")
        thread = sample.example("thread")
        history = sample.example("history")
        saved = {"id", "text", "replaced", "removed", "map_source"}
        questions = {"id", "question", "options[].label", "options[].detail", "recommended", "at"}
        with self.subTest("state fields"):
            required = {"needs[].interrupted"}
            required.update(f"teams[].asks[].{key}" for key in questions)
            required.update(f"jarvis[].saved[].{key}" for key in saved)
            self.assertEqual(required.difference(fields["state"]), set())
        with self.subTest("private detail and history fields"):
            required = {f"messages[].saved[].{key}" for key in saved}
            self.assertEqual(required.difference(fields.get("private_messages", [])), set())
        with self.subTest("ordinary project failures carry a real boolean"):
            failure = next(n for n in state["needs"] if n["kind"] == "fix")
            self.assertIs(failure.get("interrupted"), False)
        for team in state["teams"]:
            with self.subTest(team=team["id"]):
                self.assertIsInstance(team.get("asks"), list)
                if team["id"] in (state["jarvis_team"], thread["id"]):
                    ask, = team["asks"]
                    self.assertEqual(ask["at"], 0)
                    self.assertEqual(len(ask["options"]), 2)
                    self.assertTrue(any(option["detail"] for option in ask["options"]))
                else:
                    self.assertEqual(team["asks"], [])
        self.assertEqual(history["team"], thread["id"])
        self.assertEqual(history["messages"], thread["messages"])
        for row in (state["jarvis"][0], thread["messages"][-1]):
            with self.subTest(source=row["id"]):
                self.assertEqual((row["from"], row["to"]), ("user", "Anton"))
                self.assertIn("saved", row)
                note, = row["saved"]
                self.assertTrue(saved.issubset(note))
                self.assertIs(note["map_source"], True)
                self.assertIs(note["removed"], False)
                self.assertIn(note["text"], row["text"])


class SampleHostTests(unittest.TestCase):
    def test_phone_flow_opens_a_real_map_note_then_searches_to_an_older_thread_boundary(self) -> None:
        host = load("sample-host").Host()
        with open(os.path.join(HERE, "..", "UITests", "PhoneFlowTests.swift"), encoding="utf-8") as file:
            flow = file.read().partition("func testPairingThreadsMessagesAndDecisions() throws {")[2].partition("\n    }")[0]
        main = host.get("/api/state", {})[1]["jarvis"]
        source = main[0]
        note = source["saved"][0]["text"]
        self.assertNotEqual(source["id"], main[-1]["id"])
        self.assertIn(note, source["text"])
        steps = flow.partition('shot("11-back")')[2].partition('let review =')[0]
        with self.subTest("select an older main-chat memory"):
            self.assertIn('app.buttons["Memory map"]', steps)
            self.assertIn(f'app.staticTexts["Message {len(main)}"]', steps)
            self.assertIn('app.buttons["Message 1, Memories 1"]', steps)
            selected = steps.partition("sourceNode.tap()")[2]
            self.assertIn("XCTAssertTrue(sourceNode.isSelected", selected)
            self.assertIn(f'app.staticTexts["{note}"]', selected)
        with self.subTest("dismiss the map and reveal the actual message"):
            self.assertIn('app.buttons["Open message"]', steps)
            opened = steps.partition("openMessage.tap()")[2]
            self.assertIn("openMessage.waitForNonExistence", opened)
            self.assertIn(f'any("{source["text"]}")', opened)
            self.assertIn("source.isHittable", opened)

        query, later, team = "spring tide", "See you at nine", "anton-direct-1a2b3c4d5e6f"
        self.assertIn(f'box.typeText("{later}")', flow)
        self.assertEqual(host.post("/api/say", {"team": team, "text": later})[0], 200)
        hit, = host.get("/api/search", {"q": [query]})[1]["hits"]
        self.assertEqual(hit["team"], team)
        boundary = {"team": [team], "until": [hit["id"]]}
        page = host.get("/api/history", boundary)[1]["messages"]
        self.assertEqual(page[-1]["text"], hit["text"])
        self.assertNotIn(later, [row["text"] for row in page])
        self.assertEqual(host.get("/api/team", {"id": [team]})[1]["messages"][-1]["text"], later)
        search = flow.partition("retry.waitForNonExistence")[2]
        with self.subTest("search with the original thread title and unique preview"):
            self.assertIn("app.searchFields", search)
            typed = search.partition(f'search.typeText("{query}")')[2].partition("hit.tap()")[0]
            self.assertIn("label CONTAINS %@ AND label CONTAINS %@", typed)
            self.assertIn(f'"{hit["team_name"]}"', typed)
            self.assertIn(f'"{hit["text"]}"', typed)
        with self.subTest("history excludes the newer send until the owner returns to live chat"):
            history, tap, live = search.partition("hit.tap()")[2].partition("latest.tap()")
            self.assertTrue(tap)
            self.assertIn("hit.waitForNonExistence", history)
            self.assertIn(f'any("{hit["text"]}")', history)
            self.assertIn('app.buttons["Latest message"]', history)
            self.assertIn("XCTAssertFalse(memoryMap.isEnabled", history)
            self.assertIn(f'XCTAssertFalse(any("{later}").exists', history)
            self.assertIn(f'any("{later}").waitForExistence', live)

    def test_map_note_on_the_first_main_message_survives_history_and_a_fresh_poll(self) -> None:
        host = load("sample-host").Host()
        state = host.get("/api/state", {})[1]
        source = state["jarvis"][0]
        self.assertEqual((source["id"], source["from"], source["to"]), ("a10000000001", "user", "Anton"))
        self.assertNotEqual(source["id"], state["jarvis"][-1]["id"])
        self.assertEqual(source.get("saved"), [{"id": "c10000000001", "text": "the tide tables",
                                                "replaced": None, "removed": False, "map_source": True}])
        self.assertIn(source["saved"][0]["text"], source["text"])
        query = {"team": [state["jarvis_team"]], "until": [source["id"]]}
        self.assertEqual(host.get("/api/history", query)[1]["messages"][-1], source)
        self.assertEqual(host.get("/api/state", {})[1]["jarvis"][0]["saved"], source["saved"])
        self.assertFalse(any("saved" in hit for hit in host.get("/api/search", {"q": ["tide"]})[1]["hits"]))

    def test_scenario_rejects_access_and_recovers_on_the_same_simulator_connection(self) -> None:
        sample = load("sample-host")
        host = sample.Host()

        class Request(sample.Handler):
            """Use the real GET/POST routing and HTTP encoding with byte streams in place of sockets."""
            def __init__(self, path: str, key: str, body: bytes | None) -> None:
                self.host = host
                self.path = path
                self.request_version = "HTTP/1.1"
                self.headers = {"X-Jarvis-Key": key, "Content-Length": str(len(body or b""))}
                self.rfile = io.BytesIO(body or b"")
                self.wfile = io.BytesIO()
                if body is None:
                    self.do_GET()
                else:
                    self.do_POST()

            def log_request(self, code: int, size: int | str = "-") -> None:
                self.code = code

        def request(path: str, key: str = sample.KEY, body: bytes | None = None) -> tuple[int, str, str]:
            response = Request(path, key, body)
            headers, data = response.wfile.getvalue().split(b"\r\n\r\n", 1)
            self.assertIn(f"Content-Length: {len(data)}".encode(), headers)
            kind = headers.decode().split("Content-Type: ", 1)[1].split(";")[0]
            return response.code, kind, data.decode()

        search = "/api/search?q=%20SPRING%20tide%20"
        history = "/api/history?team=anton-direct-1a2b3c4d5e6f&until=b10000000003"
        results, page = request(search), request(history)
        self.assertEqual(json.loads(results[2])["hits"][0]["id"], json.loads(page[2])["messages"][-1]["id"])
        with self.subTest("missing simulator key"):
            self.assertEqual(request(search, key="")[:2], (401, "text/html"))
        for mode, status, content in (("503", 503, "application/json"), ("401", 401, "text/html"),
                                      ("403", 403, "text/plain")):
            sample.scenarios(host, io.StringIO(mode + "\n"))
            for path in ("/api/state", search, history):
                with self.subTest(mode=mode, path=path):
                    code, kind, data = request(path)
                    self.assertEqual((code, kind), (status, content))
                    if status == 403:
                        self.assertEqual(data, "Mobilappen är avstängd i Anton (Inställningar › Kopplingar).")
                    if status == 503:
                        self.assertEqual(json.loads(data), {"error": "Databasen är upptagen. Försök igen."})
            self.assertEqual(request("/api/say", body=b'{"text":"Must stay unsent"}')[0], status)
            sample.scenarios(host, io.StringIO("200\n"))
            self.assertEqual((request(search), request(history)), (results, page))
            self.assertEqual(host.sent, 0)
        sample.scenarios(host, io.StringIO("history-503\n"))
        self.assertEqual(request(search), results)
        self.assertEqual(request("/api/state")[0], 200)
        code, kind, data = request(history)
        self.assertEqual((code, kind, json.loads(data)), (503, "application/json", {"error": "Message history is unavailable"}))
        sample.scenarios(host, io.StringIO("200\n"))
        self.assertEqual(request(history), page)

    def test_search_flattens_chat_links_only_in_the_preview(self) -> None:
        host = load("sample-host").Host()
        original = "Read [Lamp](#4d5e6f708192) and [Tide](#anton-direct-123/abc-2), then [Intro](#intro)."
        status, receipt = host.post("/api/say", {"text": original})
        self.assertEqual(status, 200)
        code, result = host.get("/api/search", {"q": ["#4d5e6f708192"]})
        self.assertEqual(code, 200)
        self.assertEqual([hit["text"] for hit in result["hits"]], ["Read Lamp and Tide, then [Intro](#intro)."])
        boundary = {"team": [host.state["jarvis_team"]], "until": [receipt["message_id"]]}
        self.assertEqual(host.get("/api/history", boundary)[1]["messages"][-1]["text"], original)
        linked = host.state["jarvis"][1]
        hits = host.get("/api/search", {"q": ["#anton-direct-1a2b3c4d5e6f"]})[1]["hits"]
        self.assertEqual([hit["id"] for hit in hits], [linked["id"]])

    def test_history_after_say_keeps_the_default_lead_and_explicit_recipients(self) -> None:
        host = load("sample-host").Host()
        project = "4d5e6f708192"
        for team, target, recorded in ((project, "", "lead"), (project, "tester", "tester"),
                                       ("anton-direct-1a2b3c4d5e6f", "lead", "Anton")):
            with self.subTest(team=team, target=target):
                body = {"team": team, "text": "Chart update"}
                if target:
                    body["to"] = target
                status, receipt = host.post("/api/say", body)
                self.assertEqual(status, 200)
                row = host.teams[team]["messages"][-1]
                self.assertEqual(row["to"], recorded)
                page = host.get("/api/history", {"team": [team], "until": [receipt["message_id"]]})
                if target == "tester":
                    self.assertEqual(page, (404, {"error": "Message not found"}))
                else:
                    self.assertEqual(page[0], 200)
                    self.assertEqual(page[1]["messages"][-1], row)

    def test_search_opens_owner_hits_across_chats_without_changing_the_dashboard(self) -> None:
        sample = load("sample-host")
        host = sample.Host()
        original = json.dumps([host.state, host.teams], sort_keys=True)
        code, result = host.get("/api/search", {"q": ["  TiDe  "]})
        self.assertEqual(code, 200)
        hits = result["hits"]
        self.assertEqual([hit["id"] for hit in hits],
                         ["b10000000003", "a10000000002", "b10000000001", "a10000000001"])
        expected = sample.example("search")["hits"]
        by = host.state["jarvis"][0]["at"] - expected[0]["at"]
        self.assertEqual([hits[-1], hits[0]], sample.moved(expected, by))
        self.assertEqual(hits[1]["from"], "Anton")
        self.assertEqual(hits[1]["text"], " ".join(host.state["jarvis"][1]["text"].split()))
        self.assertEqual(hits[2]["from"], "@anton")
        for hit in hits:
            team = host.state["jarvis_team"] if hit["team"] == "jarvis" else hit["team"]
            status, page = host.get("/api/history", {"team": [team], "until": [hit["id"]]})
            self.assertEqual(status, 200)
            self.assertEqual((page["team"], page["messages"][-1]["id"]), (team, hit["id"]))
        for empty in ({}, {"q": [""]}, {"q": ["  "]}, {"q": ["Start with the motor"]}):
            self.assertEqual(host.get("/api/search", empty), (200, {"hits": []}))
        self.assertEqual(json.dumps([host.state, host.teams], sort_keys=True), original)
        host.state["archived"].append(hits[0]["team"])
        self.assertEqual(host.get("/api/search", {"q": ["tide"]}), (200, {"hits": [hits[1], hits[3]]}))

    def test_search_limits_owner_rows_before_matching_and_previews_after_sorting(self) -> None:
        host = load("sample-host").Host()
        project = host.teams["4d5e6f708192"]
        first, private, answer = project["messages"]
        project["messages"] = [dict(first, text="Before window")]
        project["messages"].extend(dict(answer, id=f"match-{i}", text="Åska\n\t" + "ö" * 120)
                                   for i in range(400))
        project["messages"].extend(dict(private, id=f"internal-{i}", at=answer["at"] + 1, text="Åska")
                                   for i in range(405))
        self.assertEqual(host.get("/api/search", {"q": ["Before window"]}), (200, {"hits": []}))
        # A newer match in a different chat displaces the 20th equal-time project match.
        host.state["jarvis"].append(dict(first, id="new", at=answer["at"] + 2, text="Åska", **{"from": "discord"}))
        code, value = host.get("/api/search", {"q": ["åSKA"]})
        self.assertEqual(code, 200)
        self.assertEqual([h["id"] for h in value["hits"]], ["new"] + [f"match-{i}" for i in range(19)])
        self.assertEqual(value["hits"][0]["from"], "Discord")
        self.assertEqual(value["hits"][1], {"id": "match-0", "team": project["id"], "team_name": project["name"],
                                              "from": "Lead", "text": "Åska " + "ö" * 115 + "…", "at": answer["at"]})

    def test_search_finds_fresh_project_messages_only_in_their_actual_destination(self) -> None:
        host = load("sample-host").Host()
        team = "4d5e6f708192"
        for recipient in ("lead", "tester"):
            status, receipt = host.post("/api/say", {"team": team, "text": "Morning tide", "to": recipient})
            self.assertEqual(status, 200)
            if recipient == "lead":
                owner_id = receipt["message_id"]
        status, result = host.get("/api/search", {"q": ["Morning tide"]})
        self.assertEqual(status, 200)
        self.assertEqual([(h["team"], h["id"]) for h in result["hits"]], [(team, owner_id)])
        self.assertEqual([row["to"] for row in host.teams[team]["messages"][-2:]], ["lead", "tester"])

    def test_history_includes_the_exact_owner_boundary_in_its_original_chat(self) -> None:
        sample = load("sample-host")
        host = sample.Host()
        history = sample.example("history")
        thread = history["team"]
        rows = host.teams[thread]["messages"]
        by = rows[-1]["at"] - history["messages"][-1]["at"]
        query = {"team": [thread], "until": [rows[-1]["id"]]}
        self.assertEqual(host.get("/api/history", query), (200, sample.moved(history, by)))
        trip = "anton-direct-3c4d5e6f7081"
        ferry = host.teams[trip]["messages"]
        self.assertEqual(host.get("/api/history", {"team": [trip], "until": [ferry[-1]["id"]]}),
                         (200, {"team": trip, "messages": ferry}))
        main = host.state["jarvis_team"]
        first = host.state["jarvis"][0]
        self.assertEqual(host.get("/api/history", {"team": [main], "until": [first["id"]]}),
                         (200, {"team": main, "messages": [first]}))
        for invalid in ({}, {"team": [thread]}, {"until": [first["id"]]},
                        {"team": ["jarvis"], "until": [first["id"]]},
                        {"team": [thread], "until": [first["id"]]},
                        {"team": [main], "until": ["missing"]}):
            with self.subTest(query=invalid):
                self.assertEqual(host.get("/api/history", invalid), (404, {"error": "Message not found"}))

    def test_history_filters_internal_rows_before_limiting_and_breaks_ties_by_insertion(self) -> None:
        host = load("sample-host").Host()
        team = "4d5e6f708192"
        project = host.teams[team]
        first, private, answer = project["messages"]
        def page(message_id: str) -> tuple[int, dict[str, object]]:
            return host.get("/api/history", {"team": [team], "until": [message_id]})

        self.assertEqual(page(private["id"]), (404, {"error": "Message not found"}))
        self.assertEqual(page(answer["id"]), (200, {"team": team, "messages": [first, answer]}))
        next(m for m in project["members"] if m["lead"])["name"] = "Pilot"
        named = [dict(first, id=f"row-{i}", to="Pilot", at=answer["at"] + 1) for i in range(65)]
        project["messages"].extend(named)
        project["messages"].extend(dict(private, id=f"internal-{i}", at=named[-1]["at"]) for i in range(80))
        boundary = dict(answer, id="boundary", at=named[-1]["at"])
        project["messages"].extend([boundary, dict(boundary, id="later"), dict(first, id="earlier")])
        self.assertEqual(page("boundary"), (200, {"team": team, "messages": named[-59:] + [boundary]}))

    def test_replaced_retry_rejects_an_old_tap_and_accepts_the_new_version(self) -> None:
        """Mirror phone-live's two same-position replacements at the host boundary."""
        for paused in (False, True):
            with self.subTest(paused=paused):
                host = load("sample-host").Host()
                needs = host.state["needs"]
                first = next(n for n in needs if n["kind"] == "fix" and bool(n.get("interrupted")) != paused)
                position = needs.index(first)
                previous = {"member": first["member"], "at": first["at"]}
                self.assertEqual(host.post("/api/retry", previous)[0], 200)

                # The next poll puts another action at the same spot for that same member.
                replacement = dict(first, kind="paused") if paused else dict(first, at=first["at"] + 15)
                needs.insert(position, replacement)
                members = host.teams[first["team"]]["members"]
                member = next(m for m in members if m["id"] == first["member"])
                member.update(status="paused" if paused else "error", at=replacement["at"])
                self.assertEqual(host.post("/api/retry", previous)[0], 400)
                self.assertEqual(host.get("/api/state", {})[1]["needs"][position], replacement)
                current = dict(previous, paused=True) if paused else dict(previous, at=first["at"] + 15)
                self.assertEqual(host.post("/api/retry", current)[0], 200)
                self.assertNotIn(replacement, host.get("/api/state", {})[1]["needs"])

    def test_interrupted_thread_stays_pending_until_a_separate_retry(self) -> None:
        host = load("sample-host").Host()
        state = host.get("/api/state", {})[1]
        failures = [n for n in state["needs"] if n["kind"] == "fix"]
        private = [n for n in failures if n.get("interrupted") is True]
        self.assertEqual(len(private), 1)
        notice = private[0]
        self.assertTrue(any(not n.get("interrupted") for n in failures))
        team = notice["team"]
        query = {"id": [team]}
        code, chat = host.get("/api/team", query)
        self.assertEqual((code, team), (200, "anton-direct-3c4d5e6f7081"))
        member = next(m for m in chat["members"] if m["id"] == notice["member"])
        self.assertEqual((member["status"], member["at"]), ("error", notice["at"]))
        self.assertTrue(any(m["from"] == "user" and m["text"] == "Check the ferry departure."
                            for m in chat["messages"]))
        before = list(chat["messages"])
        self.assertIn(notice, host.get("/api/state", {})[1]["needs"])
        retry = {"member": notice["member"], "at": notice["at"]}
        self.assertEqual(host.post("/api/retry", retry)[0], 200)
        self.assertEqual(host.post("/api/retry", retry)[0], 400)
        after = host.get("/api/state", {})[1]
        self.assertNotIn(notice, after["needs"])
        self.assertEqual(next(t["status"] for t in after["teams"] if t["id"] == team), "idle")
        updated = host.get("/api/team", query)[1]
        self.assertEqual((updated["status"], updated["messages"]), ("idle", before))

    def test_owner_buttons_are_open_in_the_main_chat_and_thread_only(self) -> None:
        host = load("sample-host").Host()
        teams = host.get("/api/state", {})[1]["teams"]
        open_chats = {t["id"] for t in teams if t.get("asks")}
        self.assertEqual(open_chats, {"anton-direct", "anton-direct-1a2b3c4d5e6f"})
        for team in teams:
            for ask in team["asks"]:
                self.assertTrue(ask["id"] and ask["question"])
                self.assertIs(type(ask["at"]), int)
                self.assertIs(type(ask["recommended"]), bool)
                self.assertGreaterEqual(len(ask["options"]), 2)
                for option in ask["options"]:
                    self.assertTrue(option["label"])
                    self.assertIsInstance(option["detail"], str)

    def test_bad_button_or_wrong_chat_cannot_send_or_dismiss_a_question(self) -> None:
        host = load("sample-host").Host()
        main = next(t for t in host.state["teams"] if t["jarvis"])
        main["asks"] = [{"id": "q", "question": "Vilket format?", "options": [
            {"label": "PDF", "detail": "För utskrift"}, {"label": "CSV", "detail": ""},
        ]}]
        before = json.dumps([host.state, host.teams])
        correct = {"ask": "q", "text": "> Vilket format?\n\nPDF"}
        for change in [
            {"ask": "missing"}, {"team": "anton-direct-1a2b3c4d5e6f"}, {"team": "4d5e6f708192"},
            {"text": "PDF"}, {"text": "> Wrong?\n\nPDF"}, {"text": "> Vilket format?\n\nJSON"},
            {"text": "> Vilket format?\n\nPDF: För utskrift"},
        ]:
            with self.subTest(change=change):
                code, reply = host.post("/api/say", {**correct, **change})
                self.assertEqual(code, 400)
                self.assertIn("error", reply)
                self.assertEqual(json.dumps([host.state, host.teams]), before)

    def test_owner_choice_replay_returns_the_same_message_in_the_right_chat(self) -> None:
        host = load("sample-host").Host()
        teams = host.get("/api/state", {})[1]["teams"]
        for index, chat in enumerate(["anton-direct", "anton-direct-1a2b3c4d5e6f"]):
            summary = next(t for t in teams if t["id"] == chat)
            self.assertTrue(summary.get("asks"))
            ask = summary["asks"][0]
            body = {"ask": ask["id"], "text": f'> {ask["question"]}\n\n{ask["options"][index]["label"]}'}
            if index:
                body.update(team=chat, to="lead")
            rows = host.teams[chat]["messages"] if index else host.state["jarvis"]
            count = len(rows)
            key = f"abcdef01-2345-6789-0000-{index:012d}"
            code, reply = host.post("/api/say", body, key)
            self.assertEqual(code, 200)
            replay, receipt = host.post("/api/say", body, key.replace("-", ""))
            self.assertEqual((replay, receipt["message_id"]), (200, reply["message_id"]))
            self.assertEqual(host.post("/api/say", {**body, "text": "other"}, key)[0], 400)
            self.assertEqual(host.post("/api/say", body)[0], 400)
            self.assertEqual(len(rows), count + 1)
            self.assertEqual((rows[-1]["text"], rows[-1]["id"]), (body["text"], reply["message_id"]))
            fresh = host.get("/api/state", {})[1]["teams"]
            self.assertEqual(next(t["asks"] for t in fresh if t["id"] == chat), [])

    def test_only_a_quoted_reply_hides_an_open_question_without_a_button(self) -> None:
        host = load("sample-host").Host()
        main = next(t for t in host.state["teams"] if t["jarvis"])
        main["asks"] = [{"id": "q", "question": "Which format?"}, {"id": "p", "question": "When?"}]
        self.assertEqual(host.post("/api/say", {"text": "Tomorrow"})[0], 200)
        self.assertEqual(len(main["asks"]), 2)
        self.assertEqual(host.post("/api/say", {"text": "> When?\n\nTomorrow"})[0], 200)
        self.assertEqual([a["id"] for a in main["asks"]], ["q"])

    def test_retry_rejects_stale_or_mismatched_actions_without_changing_the_project(self) -> None:
        host = load("sample-host").Host()
        state = host.get("/api/state", {})[1]
        issue = next(n for n in state["needs"] if n["kind"] == "fix")
        project = host.get("/api/team", {"id": [issue["team"]]})[1]
        current = {"member": issue["member"], "at": issue["at"]}
        before = json.dumps([state["needs"], project])
        for request in [
            {"member": issue["member"]}, {"at": issue["at"]},
            {**current, "member": "missing"}, {**current, "at": issue["at"] - 1},
            {**current, "at": float(issue["at"])}, {**current, "paused": True},
        ]:
            with self.subTest(request=request):
                code, reply = host.post("/api/retry", request)
                self.assertEqual(code, 400)
                self.assertIn("error", reply)
                self.assertEqual(json.dumps([host.state["needs"], host.teams[issue["team"]]]), before)

    def test_stale_card_cannot_restart_a_newer_error_for_the_same_member(self) -> None:
        host = load("sample-host").Host()
        issue = next(n for n in host.state["needs"] if n["kind"] == "fix")
        member = next(m for m in host.teams[issue["team"]]["members"] if m["id"] == issue["member"])
        member["at"] += 1
        code, _ = host.post("/api/retry", {"member": issue["member"], "at": issue["at"]})
        self.assertEqual(code, 400)
        self.assertEqual(member["status"], "error")

    def test_continue_and_retry_each_consume_only_the_displayed_occurrence(self) -> None:
        host = load("sample-host").Host()
        state = host.get("/api/state", {})[1]
        fix = next(n for n in state["needs"] if n["kind"] == "fix")
        pause = next((n for n in state["needs"] if n["kind"] == "paused"), None)
        self.assertIsNotNone(pause, "The simulator needs stopped work alongside an ordinary error")
        for need, status in [(pause, "paused"), (fix, "error")]:
            query = {"id": [need["team"]]}
            member = next(m for m in host.get("/api/team", query)[1]["members"] if m["id"] == need["member"])
            self.assertEqual((member["status"], member["at"]), (status, need["at"]))
            request = {"member": member["id"], "at": need["at"]}
            if status == "paused":
                for bad in [request, {**request, "paused": 1}, {**request, "paused": False}]:
                    self.assertEqual(host.post("/api/retry", bad)[0], 400)
                request["paused"] = True
            others = [n for n in host.state["needs"] if n != need]
            self.assertEqual(host.post("/api/retry", request)[0], 200)
            self.assertEqual(host.get("/api/state", {})[1]["needs"], others)
            updated = next(m for m in host.get("/api/team", query)[1]["members"] if m["id"] == need["member"])
            self.assertEqual((updated["status"], updated["activity"], updated["error"]), ("idle", "Redo", None))
            self.assertGreater(updated["at"], need["at"])
            self.assertEqual(host.post("/api/retry", request)[0], 400)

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
