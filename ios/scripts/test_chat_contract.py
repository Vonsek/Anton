import json
import re
import unittest
from pathlib import Path


class ChatContract(unittest.TestCase):
    def test_search_reset_reaches_both_conversation_fields_without_losing_drafts(self) -> None:
        root = Path(__file__).resolve().parents[2]
        mac = root / "macOS/Sources/AntonMac"
        model = (mac / "Workspace.swift").read_text(encoding="utf8")
        phone = (root / "ios/App/Sources/ChatListView.swift").read_text(encoding="utf8")
        desktop = (mac / "AntonMac.swift").read_text(encoding="utf8")
        sheet = (mac / "ConversationSearchView.swift").read_text(encoding="utf8")
        with self.subTest("the phone reads the current field even if the task was queued earlier"):
            self.assertIn(".searchable(text: $desk.searchQuery,", phone)
            self.assertIn(".task(id: desk.searchQuery) { await desk.searchConversations(desk.searchQuery) }", phone)
            self.assertIn("desk.searchQuery.trimmingCharacters", phone)
            self.assertIn('desk.searchQuery = ""', phone.partition("private func openHit(")[2])
        with self.subTest("the existing Mac window binds the same field and clears it on dismissal"):
            self.assertIn("presented: $showSearch, query: $model.searchQuery", desktop)
            self.assertIn('model.searchQuery = ""', desktop.partition("onDismiss: {")[2])
            self.assertIn("@Binding var query: String", sheet)
            self.assertIn(".task(id: query) { await model.searchConversations(query) }", sheet)
        change = model.partition("private func reduce(")[2].partition("\n    }")[0]
        denied = change.partition("if case .stateFailed = action, case .refused = next.connection {")[2].partition("}")[0]
        with self.subTest("a refusal clears both the query and pending replies, a busy poll keeps them"):
            self.assertIn('@Published var searchQuery = ""', model)
            self.assertIn('searchQuery = ""', denied)
            self.assertIn("closeSearch()", denied)
            self.assertNotIn("searchQuery =", change.replace(denied, ""))
            self.assertNotIn("draft", denied)
        with self.subTest("a renewed or forgotten connection cannot inherit text entered during a refusal"):
            self.assertIn('didSet { searchQuery = "" }', model.partition("private var generation = UUID()")[2].splitlines()[0])
            pair = model.partition("func pair(_ text: String) async")[2].partition("func disconnect()")[0]
            self.assertIn('searchQuery = ""', pair.partition("try await candidate.snapshot()")[0])
            self.assertIn("generation = UUID()", pair.partition("if service?.api.pairing.baseURL == link.baseURL")[2])
            self.assertIn("generation = UUID()", model.partition("private func forget()")[2].partition("\n    }")[0])
            self.assertNotIn("searchQuery =", model.partition("func closeSearch()")[2].partition("\n    }")[0])

    def test_map_refusal_retires_selection_search_and_jump_but_busy_keeps_the_visit(self) -> None:
        root = Path(__file__).resolve().parents[2]
        mac = root / "macOS/Sources/AntonMac"
        model = (mac / "Workspace.swift").read_text(encoding="utf8")
        view = (mac / "ChatMemoryView.swift").read_text(encoding="utf8")
        reducer = (root / "ios/JarvisKit/Sources/JarvisKit/Reducer.swift").read_text(encoding="utf8")
        failed = reducer.partition("case .stateFailed(let err):")[2].partition("case .detailLoaded")[0]
        self.assertIn("case .unauthorized, .switchedOff:", failed)
        self.assertIn("s.connection = .refused(err.message)", failed)
        change = model.partition("private func reduce(")[2].partition("\n    }")[0]
        refusal = change.partition("if case .stateFailed = action, case .refused = next.connection {")[2].partition("}")[0]
        with self.subTest("invalidate the visit even when the key itself is unchanged"):
            self.assertIn("mapAccess = UUID()", refusal)
            self.assertIn("access: mapAccess", model.partition("var mapVisit:")[2].partition("\n    }")[0])
            self.assertNotIn("generation =", refusal)
        with self.subTest("retire the jump and old search results"):
            self.assertIn("mapJump = nil", refusal)
            self.assertIn("closeSearch()", refusal)
        with self.subTest("a new visit discards the sheet's private query and selection"):
            self.assertIn(".onChange(of: visit) { _, _ in showing = nil }", view)
            self.assertIn(".sheet(item: $showing)", view)
            self.assertIn("@State private var selected:", view)
            self.assertIn('@State private var query = ""', view)

    def test_map_scroll_only_honors_the_latest_jump(self) -> None:
        path = Path(__file__).resolve().parents[2] / "macOS/Sources/AntonMac/Workspace.swift"
        scroll = path.read_text(encoding="utf8").partition("func mapLine(for jump:")[2].partition("\n    }")[0]
        self.assertIn("mapJump == jump", scroll)

    def test_map_card_and_notes_use_the_same_last_duplicate(self) -> None:
        mac = Path(__file__).resolve().parents[2] / "macOS/Sources/AntonMac"
        view = (mac / "ChatMemoryView.swift").read_text(encoding="utf8")
        model = (mac / "Workspace.swift").read_text(encoding="utf8")
        card = model.partition("func mapCardLine(")[2].partition("\n    }")[0]
        self.assertTrue("model.mapCardLine(for: node, in: visit)" in view)
        self.assertIn("lines.last", card)
        self.assertIn("matches.count == 1", model.partition("private func uniqueMapLine(")[2].partition("\n    }")[0])

    def test_map_opens_the_current_source_from_both_chat_headers(self) -> None:
        root = Path(__file__).resolve().parents[2]
        mac = root / "macOS/Sources/AntonMac"
        phone = (root / "ios/App/Sources/ChatView.swift").read_text(encoding="utf8")
        view = mac / "ChatMemoryView.swift"
        shared = view.read_text(encoding="utf8") if view.is_file() else ""
        model = (mac / "Workspace.swift").read_text(encoding="utf8")
        graph = model.partition("func memoryMap(for visit:")[2].partition("\n    }")[0]
        action = model.partition("func openMapSource(")[2].partition("\n    }")[0]
        for stage, source, check in (
            ("iPhone target", (root / "ios/project.yml").read_text(encoding="utf8"), "AntonMac/ChatMemoryView.swift"),
            ("iPhone header", phone, "MemoryMapButton(model: desk)"),
            ("Mac header", (mac / "AntonMac.swift").read_text(encoding="utf8"), "MemoryMapButton(model: model)"),
            ("iPhone scroll", phone, "desk.mapLine(for: jump)"),
            ("Mac scroll", (mac / "Conversation.swift").read_text(encoding="utf8"), "model.mapLine(for: jump)"),
            ("same visit", graph, "visit == mapVisit"),
            ("live window", graph, "!readingHistory, !loadingHistory"),
            ("renewed thread", graph, "detailHost == generation"),
            ("same source", action, "current.id == node.id"),
            ("current notes", action, "current.notes.contains"),
            ("active filter", shared, "query: query, onlyMemories: onlyMemories"),
            ("node selection", shared, "selected = node.id"),
            ("plain note", shared, "Text(verbatim: note.text)"),
            ("local jump", shared, "model.openMapSource(node, from: visit)"),
        ):
            with self.subTest(stage=stage):
                self.assertTrue(check in source, f"Missing memory map wiring for {stage}")

    def test_map_limits_notes_to_the_visible_chat_and_current_host_evidence(self) -> None:
        root = Path(__file__).resolve().parents[2]
        kit = root / "ios/JarvisKit/Sources/JarvisKit"
        line = (kit / "Models.swift").read_text(encoding="utf8").partition("struct ChatLine:")[2].partition("\n}")[0]
        path = kit / "ChatMemoryMap.swift"
        graph = path.read_text(encoding="utf8") if path.is_file() else ""
        wire = (root / "crates/jarvis-app/src/mobile.rs").read_text(encoding="utf8")
        for field in ("id", "text", "replaced", "removed", "map_source"):
            self.assertIn(f'"{field}"', wire.partition('out["saved"] =')[2].partition("})).collect()")[0])
        for stage, source, check in (
            ("saved notes", line, "saved: [SavedNote]"),
            ("isolate malformed notes", line, "compactMap(\\.note)"),
            ("live status", graph, "state.failures == 0"),
            ("current chat", graph, "let chat = state.openChat"),
            ("same visible slice", graph, "Present.visibleMessages("),
            ("one source per ID", graph, "seen.insert(id).inserted"),
            ("private chats", graph, "chat == .jarvis || team.isThread"),
            ("owner to Anton", graph, 'message.isFromOwner && message.to == "Anton"'),
            ("positive host evidence", graph, "note.mapSource == true && !note.removed"),
            ("six nodes", graph, "pageSize = 6"),
        ):
            with self.subTest(stage=stage):
                self.assertTrue(check in source, f"Missing memory map rule for {stage}")

    def test_stop_button_rechecks_the_visit_and_active_work(self) -> None:
        root = Path(__file__).resolve().parents[2]
        mac = root / "macOS/Sources/AntonMac"
        for path, model in ((mac / "Conversation.swift", "model"), (root / "ios/App/Sources/ChatView.swift", "desk")):
            with self.subTest(view=path.name):
                view = path.read_text(encoding="utf8")
                self.assertTrue(f"StopWorkButton(model: {model}" in view)
                self.assertFalse(f"await {model}.stopWork(" in view)
        shared = (mac / "Threads.swift").read_text(encoding="utf8")
        button = shared.partition("struct StopWorkButton: View")[2].partition("\n}")[0]
        model = (mac / "Workspace.swift").read_text(encoding="utf8")
        target = model.partition("var stopTarget:")[2].partition("\n    }")[0]
        handler = model.partition("func stopWork(_ shown:")[2].partition("\n    }")[0]
        poll = model.partition("private func loadLatest()")[2].partition("} catch {")[0]
        for stage, source, check in (
            ("visible work", target, "team.hasLiveWork"),
            ("chat visit", target, "navigation: navigation"),
            ("Windows team", target, "team: team.id"),
            ("turn", target, "started: team.live?.startedAt"),
            ("stale status", target, "requiresConfirmation: state.failures > 0"),
            ("observed idle", poll, "stopTarget == nil { stopPeriod = UUID() }"),
            ("current button", handler, "let shown, shown == stopTarget"),
            ("explicit stop", handler, "!shown.requiresConfirmation || confirmed"),
            ("normal tap", button, "await model.stopWork(shown)"),
            ("missed poll", button, "if shown.requiresConfirmation"),
            ("confirmation", button, ".confirmationDialog("),
            ("whole team", button, 'words("All agents")'),
            ("same target", button, "await model.stopWork(target, confirmed: true)"),
        ):
            with self.subTest(stage=stage):
                self.assertIn(check, source)

    def test_project_start_stays_with_the_displayed_stopped_project(self) -> None:
        root = Path(__file__).resolve().parents[2]
        mac = root / "macOS/Sources/AntonMac"
        for file, model in ((mac / "Conversation.swift", "model"), (root / "ios/App/Sources/ChatView.swift", "desk")):
            with self.subTest(view=file.name):
                view = file.read_text(encoding="utf8")
                self.assertFalse("$0.start(team:" in view)
                self.assertTrue(f"let shown = {model}.startTarget" in view)
                self.assertTrue(f"await {model}.startProject(shown)" in view)
        workspace = (mac / "Workspace.swift").read_text(encoding="utf8")
        target = workspace.partition("var startTarget:")[2].partition("\n    }")[0]
        submit = workspace.partition("func startProject(")[2].partition("\n    }")[0]
        for stage, source, expected in (
            ("project", target, "Present.isStopped(chat, state: state.snapshot)"),
            ("pairing", target, "connection: generation"),
            ("selection", target, "navigation: navigation"),
            ("active detail", target, "detailHost == generation"),
            ("still stopped", target, "!project.launched"),
            ("current target", submit, "shown == startTarget"),
            ("fresh status", submit, "state.failures == 0"),
            ("wire", submit, "$0.start(team: shown.team)"),
        ):
            with self.subTest(stage=stage):
                self.assertIn(expected, source)

    def test_native_retry_handlers_wait_for_fresh_status(self) -> None:
        root = Path(__file__).resolve().parents[2] / "macOS/Sources/AntonMac"
        workspace = (root / "Workspace.swift").read_text(encoding="utf8")
        for action in ("resume", "retryProjectFailure"):
            with self.subTest(action=action):
                handler = workspace.partition(f"func {action}(")[2].partition("\n    }")[0]
                self.assertIn("guard canRetry else { return }", handler.partition("await runControl")[0])
        for file, action in (("Conversation", "retry(issue)"), ("ProjectPanel", "resumeProjectPause(issue)"),
                             ("ProjectPanel", "retryProjectFailure(failure)")):
            with self.subTest(button=action):
                view = (root / f"{file}.swift").read_text(encoding="utf8")
                button = view.partition(f"await model.{action}")[2].partition(".waitForRetryReview")[0]
                self.assertIn(".disabled(!model.canRetry)", button)
        with self.subTest(stage="renewed project pause"):
            pause = workspace.partition("func projectPause(")[2].partition("\n    }")[0]
            self.assertIn("detailHost == generation", pause)
        self.assertTrue("var canRetry: Bool { online && !working && state.failures == 0 }" in workspace)

    def test_project_failure_is_rechecked_before_retry(self) -> None:
        root = Path(__file__).resolve().parents[2] / "macOS/Sources/AntonMac"
        panel = (root / "ProjectPanel.swift").read_text(encoding="utf8")
        workspace = (root / "Workspace.swift").read_text(encoding="utf8")
        target = workspace.partition("func projectFailure(")[2].partition("\n    }")[0]
        action = workspace.partition("func retryProjectFailure(")[2].partition("\n    }")[0]
        with self.subTest(stage="unguarded panel action"):
            self.assertFalse("$0.retry(member: member)" in panel)
        checks = (
            ("capture", panel, "let failure = model.projectFailure(for: member.id)"),
            ("send captured value", panel, "await model.retryProjectFailure(failure)"),
            ("detail pairing", target, "detailHost == generation"),
            ("active project", target, "chat == .team(project.id)"),
            ("status", target, 'member.status == "error"'),
            ("origin", target, "host: generation, team: project.id"),
            ("version", target, "member: member.id, at: member.at"),
            ("current failure", action, "guard projectFailure(for: failure.member) == failure else { return }"),
            ("retry payload", action, "$0.retry(member: failure.member, at: failure.at)"),
        )
        for stage, source, expected in checks:
            with self.subTest(stage=stage):
                self.assertTrue(expected in source, f"Missing project retry check in {stage}")

    def test_native_retry_controls_reset_the_delay_when_the_action_changes(self) -> None:
        root = Path(__file__).resolve().parents[2] / "macOS/Sources/AntonMac"
        conversation = (root / "Conversation.swift").read_text(encoding="utf8")
        panel = (root / "ProjectPanel.swift").read_text(encoding="utf8")
        delay = panel.partition("struct RetryReview: ViewModifier")[2].partition("\n}")[0]
        checks = (
            ("conversation retry", conversation, ".waitForRetryReview(issue)"),
            ("paused worker", panel, ".waitForRetryReview(issue)"),
            ("failed worker", panel, ".waitForRetryReview(failure)"),
            ("fresh button state", panel, "modifier(RetryReview()).id(identity)"),
            ("blocked on appearance", delay, ".disabled(!seen)"),
            ("review interval", delay, "Task.sleep(for: .milliseconds(500))"),
            ("cancelled replacement", delay, "if !Task.isCancelled { seen = true }"),
        )
        for stage, source, expected in checks:
            with self.subTest(stage=stage):
                self.assertTrue(expected in source, f"Missing retry review in {stage}")

    def test_interrupted_work_requires_review_in_the_live_chat(self) -> None:
        """Check Swift wiring here. The native tests drive the competing snapshots."""
        root = Path(__file__).resolve().parents[1]
        mac = root.parent / "macOS/Sources/AntonMac"
        models = (root / "JarvisKit/Sources/JarvisKit/Models.swift").read_text(encoding="utf8")
        workspace = (mac / "Workspace.swift").read_text(encoding="utf8")
        conversation = (mac / "Conversation.swift").read_text(encoding="utf8")
        listed = workspace.partition("func retryListed(")[2].partition("\n    }")[0]
        direct = workspace.partition("var directInterruption:")[2].partition("\n    }")[0]
        checks = (
            ("host flag", models, ".interrupted"),
            ("button identity", workspace, "need.interrupted"),
            ("list cannot retry", listed, "!issue.requiresOpenChat"),
            ("live review", direct, "issue.requiresOpenChat"),
            ("current messages", direct, "!readingHistory"),
            ("successful refresh", direct, "state.failures == 0"),
            ("listed chat", direct, "snapshot?.team(home)"),
            ("host message ID", direct, "messageID?.isEmpty == false"),
            ("current thread pairing", direct, "detailHost == generation"),
            ("warning", conversation, "issue.reviewMessage"),
        )
        for stage, source, expected in checks:
            with self.subTest(stage=stage):
                self.assertTrue(expected in source, f"Missing private interruption guard in {stage}")

    def test_one_malformed_question_cannot_discard_the_entire_array(self) -> None:
        """Guard against the original whole-array fallback. XCTest decodes mixed entries."""
        kit = Path(__file__).resolve().parents[1] / "JarvisKit/Sources/JarvisKit"
        models = (kit / "Models.swift").read_text(encoding="utf8")
        self.assertIsNone(re.search(r"c\.value\(\.asks,\s*\[\]\s+as\s+\[OwnerQuestion\]\)", models))

    def test_owner_choices_wait_for_a_fresh_dashboard_even_while_online(self) -> None:
        """One missed poll preserves the old question. Do not send a queued choice from it."""
        root = Path(__file__).resolve().parents[2]
        mac = root / "macOS/Sources/AntonMac"
        model = (mac / "Workspace.swift").read_text(encoding="utf8")
        panel = (mac / "ProjectPanel.swift").read_text(encoding="utf8")
        choice = model.partition("func choose(_ option: OwnerQuestion.Option")[2].partition("await runControl")[0]
        card = panel.partition("struct OwnerQuestionsView: View")[2].partition("\n}")[0]
        shared = model.partition("var canChoose: Bool")[2].partition("}")[0]
        fresh = "state.failures == 0" in shared
        with self.subTest("queued taps are checked again by the shared model"):
            self.assertIn("currentQuestions.contains(shown)", choice)
            self.assertTrue("state.failures == 0" in choice or (fresh and "canChoose" in choice),
                            "A failed poll can leave an old choice actionable before /api/say")
        with self.subTest("both Apple clients keep the visible choice disabled"):
            disabled = card.partition(".disabled(")[2].partition(")")[0]
            self.assertIn("seen != questions", disabled)
            self.assertTrue("model.state.failures > 0" in disabled or (fresh and "!model.canChoose" in disabled),
                            "The old question must remain visible but disabled until a fresh poll")

    def test_owner_buttons_are_shared_by_both_chats(self) -> None:
        root = Path(__file__).resolve().parents[1]
        mac = root.parent / "macOS/Sources/AntonMac"
        phone = root / "App/Sources"
        panel = (mac / "ProjectPanel.swift").read_text(encoding="utf8")
        model = (mac / "Workspace.swift").read_text(encoding="utf8")
        checks = (
            ("Mac", (mac / "Conversation.swift").read_text(encoding="utf8"), "OwnerQuestionsView("),
            ("iPhone", (phone / "ChatView.swift").read_text(encoding="utf8"), "OwnerQuestionsView("),
            ("inbox", (phone / "ChatListView.swift").read_text(encoding="utf8"), "desk.ownerQuestions"),
            ("full context", panel, "Text(verbatim: option.detail)"),
            ("first option", panel, "recommended"),
            ("choice", panel, "model.choose("),
            ("question ID", model, "ask: shown.ask.id"),
            ("delivery", model, "API.deliveryID("),
        )
        for stage, source, expected in checks:
            with self.subTest(stage=stage):
                self.assertTrue(expected in source, f"Missing owner question wiring in {stage}")

    def test_questions_arrive_on_teams_and_answers_use_the_say_endpoint(self) -> None:
        kit = Path(__file__).resolve().parents[1] / "JarvisKit/Sources/JarvisKit"
        models = (kit / "Models.swift").read_text(encoding="utf8")
        api = (kit / "API.swift").read_text(encoding="utf8")
        summary = models.partition("struct TeamSummary")[2].partition("\n}")[0]
        checks = (
            ("team questions", summary, "asks: [OwnerQuestion]"),
            ("legacy fallback", summary, "c.value(.asks, []"),
            ("exact button text", models, r'"> \(question)\n\n\(option.label)"'),
            ("optional question ID", api, "let ask: String?"),
            ("answer payload", api.partition("public func say(")[2].partition("return request")[0], "ask: ask"),
        )
        for field, source, expected in checks:
            with self.subTest(field=field):
                self.assertTrue(expected in source, f"Missing {field}")

    def test_owner_pause_is_wired_through_the_shared_retry_path(self) -> None:
        """Check source wiring on Windows. The native tests exercise actual requests."""
        root = Path(__file__).resolve().parents[1]
        kit = root / "JarvisKit/Sources/JarvisKit"
        mac = root.parent / "macOS/Sources/AntonMac"
        models = (kit / "Models.swift").read_text(encoding="utf8")
        presentation = (kit / "Presentation.swift").read_text(encoding="utf8")
        api = (kit / "API.swift").read_text(encoding="utf8")
        workspace = (mac / "Workspace.swift").read_text(encoding="utf8")
        checks = (
            ("need kind", models, r"struct Need\b[^}]*enum Kind\b[^}]*\bpaused\b"),
            ("attention list", presentation, r"func urgentNeeds\b[^}]*\.paused\b"),
            ("interruption identity", workspace, r"init\?\(_ need: Need\b[^}]*\.paused\b"),
            ("retry payload", api, r"struct RetryBody\b[^}]*\bpaused:\s*Bool"),
            ("retry from a card", workspace, r"\.retry\([^)]*\bpaused:\s*issue\."),
        )
        for stage, source, pattern in checks:
            with self.subTest(stage=stage):
                self.assertIsNotNone(re.search(pattern, source), f"Missing paused work in {stage}")

    def test_native_cards_use_the_shared_action_label(self) -> None:
        root = Path(__file__).resolve().parents[1]
        mac = root.parent / "macOS/Sources/AntonMac"
        phone = root / "App/Sources"
        for view in (mac / "Conversation.swift", mac / "ProjectPanel.swift",
                     phone / "ChatView.swift", phone / "NeedCard.swift"):
            with self.subTest(view=view.name):
                source = view.read_text(encoding="utf8")
                self.assertTrue("issue.actionTitle" in source, "Use Continue for pauses and Try again for errors")

    def test_edit_and_reply_are_wired_to_the_native_conversation(self):
        root = Path(__file__).resolve().parents[1]
        api = (root / "JarvisKit/Sources/JarvisKit/API.swift").read_text(encoding="utf8")
        view = (root / "App/Sources/ChatView.swift").read_text(encoding="utf8")
        model = (root.parent / "macOS/Sources/AntonMac/Workspace.swift").read_text(encoding="utf8")
        self.assertIn('post("api/edit"', api)
        self.assertIn("service.api.edit(", model)
        self.assertIn("desk.edit(line)", view)
        self.assertIn("desk.draft.reply = line", view)
        self.assertIn("!line.isPending", view)

    def test_the_phone_builds_the_tested_mac_conversation_model(self):
        """The files listed in project.yml must exist and stay free of AppKit."""
        root = Path(__file__).resolve().parents[1]
        project = (root / "project.yml").read_text(encoding="utf8")
        shared = sorted(set(re.findall(r"path: (\.\./\S+)", project)))
        self.assertIn("../macOS/Sources/AntonMac/Workspace.swift", shared)
        for name in shared:
            file = (root / name).resolve()
            self.assertTrue(file.is_file(), name)
            if file.suffix == ".swift":
                source = file.read_text(encoding="utf8")
                self.assertNotRegex(source, r"\b(?:import AppKit|NS(?:App|Window|Pasteboard|Font|View)\w*|controlActiveState)\b", name)

    def test_background_check_identifier_matches_the_bundle_permission(self):
        root = Path(__file__).resolve().parents[1]
        source = (root / "App/Sources/AttentionNotifier.swift").read_text(encoding="utf8")
        task = re.search(r'static let task = "([^"]+)"', source).group(1)
        self.assertIn(f"BGTaskSchedulerPermittedIdentifiers: [{task}]", (root / "project.yml").read_text(encoding="utf8"))

    def test_poster_and_player_keep_the_core_but_mask_the_dark_surround(self):
        src = Path(__file__).resolve().parents[1] / "App/Sources"
        chat = (src / "ChatView.swift").read_text(encoding="utf8")
        player = (src / "Horizon.swift").read_text(encoding="utf8")
        self.assertIn("luminanceToAlpha()", player)
        self.assertIn("Circle()", player)
        self.assertIn("GlodPoster().frame(width: 44).mask { DiskMask() }", chat)
        self.assertIn(".mask { DiskMask() }", player)

    def test_phone_flow_targets_the_project_row_even_when_an_open_question_shares_its_title(self) -> None:
        root = Path(__file__).resolve().parents[1]
        fixtures = root / "JarvisKit/Tests/JarvisKitTests/Fixtures"
        thread = json.loads((fixtures / "contract-thread.json").read_text(encoding="utf8"))
        state = json.loads((fixtures / "contract-state.json").read_text(encoding="utf8"))
        team = next(t for t in state["teams"] if t["id"] == thread["id"])
        identifier = f'thread.{team["project"]}.{team["id"]}'
        view = (root / "App/Sources/ChatListView.swift").read_text(encoding="utf8")
        flow = (root / "UITests/PhoneFlowTests.swift").read_text(encoding="utf8")
        rows = view.split("private func threads(", 1)[1].split("private var newThreadButton", 1)[0]
        with self.subTest("row identity"):
            self.assertIn(r'.accessibilityIdentifier("thread.\(group.id).\(id)")', rows)
        with self.subTest("target and visible labels"):
            self.assertIn(f'let tide = app.buttons["{identifier}"]', flow)
            self.assertIn(f'tide.label.contains("{team["name"]}")', flow)
            self.assertIn(f'app.staticTexts["{team["project"]}"].exists', flow)

    def test_private_interruption_opens_the_chat_before_the_phone_offers_retry(self) -> None:
        root = Path(__file__).resolve().parents[1]
        sources = root / "App/Sources"
        card = (sources / "NeedCard.swift").read_text(encoding="utf8")
        chat = (sources / "ChatView.swift").read_text(encoding="utf8")
        with self.subTest("private card only navigates"):
            self.assertIn("if issue.requiresOpenChat", card)
            review, ordinary = card.split("if issue.requiresOpenChat", 1)[1].split("} else {", 1)
            self.assertIn("open(chat)", review)
            self.assertIn('words("Open chat")', review)
            self.assertNotIn("retry", review)
            self.assertIn("desk.retryListed(issue)", ordinary)
        with self.subTest("both surfaces explain the prior work"):
            self.assertIn("issue.reviewMessage", card)
            self.assertIn("issue.reviewMessage", chat)
            self.assertIn("desk.directInterruption", chat)
            self.assertIn("desk.retry(issue)", chat)

    def test_in_place_replacements_wait_on_the_displayed_issue_in_list_and_chat(self) -> None:
        """A new timestamp can replace an action without changing its row ID or position."""
        sources = Path(__file__).resolve().parents[1] / "App/Sources"
        listing = (sources / "ChatListView.swift").read_text(encoding="utf8")
        self.assertIn(".disabled(settling)", listing, "Keep protecting the list when rows move")
        for file, action in [("NeedCard.swift", "retryListed"), ("ChatView.swift", "retry")]:
            with self.subTest(file=file):
                view = (sources / file).read_text(encoding="utf8")
                button = view.partition(f"desk.{action}(issue)")[2].partition("\n            }")[0]
                self.assertIn(".waitForRetryReview(issue)", button)

    def test_phone_retry_and_continue_wait_for_fresh_status_after_a_missed_poll(self) -> None:
        """One failed poll can leave the phone online while its retry status is stale."""
        root = Path(__file__).resolve().parents[1]
        sources = root / "App/Sources"
        card = (sources / "NeedCard.swift").read_text(encoding="utf8")
        review, listed = card.partition("if issue.requiresOpenChat")[2].split("} else {", 1)
        self.assertIn("open(chat)", review)
        self.assertNotIn("state.failures", review)
        chat = (sources / "ChatView.swift").read_text(encoding="utf8")
        for name, view, action in [("list", listed, "retryListed"), ("chat", chat, "retry")]:
            with self.subTest(surface=name):
                button = view.partition(f"desk.{action}(issue)")[2].split("\n            }", 1)[0]
                self.assertIn(".disabled(desk.state.failures > 0)", button)
        with self.subTest(surface="ordinary project error in the phone flow"):
            fixture = root / "JarvisKit/Tests/JarvisKitTests/Fixtures/contract-state.json"
            failure = next(n for n in json.loads(fixture.read_text(encoding="utf8"))["needs"]
                           if n["kind"] == "fix" and not n.get("interrupted"))
            flow = (root / "UITests/PhoneFlowTests.swift").read_text(encoding="utf8")
            self.assertIn(r'.accessibilityIdentifier("retry.\(need.team).\(need.member)")', listed)
            self.assertIn(f'app.buttons["retry.{failure["team"]}.{failure["member"]}"]', flow)

    def test_queued_send_uses_the_draft_seen_before_launching_the_task(self) -> None:
        root = Path(__file__).resolve().parents[1]
        shared = root.parent / "macOS/Sources/AntonMac"
        for path, model in [(root / "App/Sources/Composer.swift", "desk"), (shared / "Conversation.swift", "model")]:
            with self.subTest(view=path.name):
                source = path.read_text(encoding="utf8")
                submit = source.partition("private func submit()")[2].partition("\n    }")[0]
                before, _, queued = submit.partition("Task {")
                self.assertIn(f"let target = {model}.draftDestination", before.partition("onSend()")[0])
                self.assertIn(f"await {model}.send(target)", queued)
                self.assertNotIn(f"{model}.send()", queued)
        workspace = (shared / "Workspace.swift").read_text(encoding="utf8")
        with self.subTest("same chat, visit, pairing and draft revision"):
            self.assertIn("DraftDestination(host: generation, navigation: navigation, chat: chat, revision: drafts[chat]?.id)", workspace)
        with self.subTest("reject before reading or editing the draft"):
            send = workspace.partition("func send(_ presented: DraftDestination) async")[2].partition("let pending =")[0]
            self.assertIn("guard presented == draftDestination, canSend", send)

    def test_microphone_permission_is_rechecked_before_starting_any_recording(self) -> None:
        root = Path(__file__).resolve().parents[1]
        sources = root / "App/Sources"
        for file in ("Composer.swift", "ChatListView.swift"):
            with self.subTest(button=file):
                view = (sources / file).read_text(encoding="utf8")
                self.assertRegex(view, r"(?m)^\s+model\.toggleRecording\(for: (chat|\.jarvis)\)$")
        model = (sources / "AppModel.swift").read_text(encoding="utf8")
        toggle = model.partition("func toggleRecording(")[2].partition("func cancelRecording(")[0]
        with self.subTest("capture once at tap and ignore concurrent requests"):
            self.assertIn("func toggleRecording(for chat: ChatID) {", model)
            capture = toggle.partition("await recorder.requestPermission()")[0]
            self.assertIn("!requestingPermission", capture)
            self.assertIn("let target = desk.recordingDestination(for: chat)", capture)
            self.assertIn("requestingPermission = true", capture)
            self.assertIn("defer { requestingPermission = false }", capture)
            self.assertIn("target == desk.recordingDestination(for: chat)", capture)
        with self.subTest("recheck after permission and before touching audio"):
            after = toggle.partition("await recorder.requestPermission()")[2]
            checks, start, recording = after.partition("try recorder.start()")
            self.assertTrue(start)
            self.assertIn("target == desk.recordingDestination(for: chat)", checks)
            self.assertIn("!Task.isCancelled", checks)
            self.assertIn("!isTranscribing", checks)
            self.assertIn("guard allowed else", checks)
            self.assertNotIn("await ", checks)
            self.assertIn("recordingChat = chat", recording)
        with self.subTest("audio activation has no intervening suspension"):
            recorder = (sources / "Recorder.swift").read_text(encoding="utf8")
            prompt, start, audio = recorder.partition("func start() throws")
            self.assertTrue(start)
            self.assertIn("await AVAudioApplication.requestRecordPermission()", prompt)
            self.assertNotIn("setActive(true)", prompt)
            self.assertIn("setActive(true)", audio)
            self.assertIn("r.record(forDuration:", audio)
        with self.subTest("the chat must still be open on the same connection"):
            workspace = (root.parent / "macOS/Sources/AntonMac/Workspace.swift").read_text(encoding="utf8")
            target = workspace.partition("func recordingDestination(")[2].partition("\n    }")[0]
            self.assertIn("guard paired, chat == requested else { return nil }", target)
            self.assertIn("return draftDestination", target)

    def test_late_transcription_keeps_audio_without_announcing_or_inserting_it_elsewhere(self) -> None:
        root = Path(__file__).resolve().parents[1]
        sources = root / "App/Sources"
        model = (sources / "AppModel.swift").read_text(encoding="utf8")
        composer = (sources / "Composer.swift").read_text(encoding="utf8")
        transcribe = model.partition("func transcribe(")[2].partition("// MARK: - Toasts")[0]
        start, _, result = transcribe.partition("try await service.decode")
        success, _, failure = result.partition("} catch {")
        with self.subTest("only the original chat can automatically transcribe"):
            self.assertIn("chat == desk.chat, let target = desk.transcriptionDestination(for: chat)", model)
            self.assertIn("await transcribe(voice, for: target)", model)
        with self.subTest("manual retry is bound before scheduling"):
            self.assertRegex(composer, r"let target = desk\.transcriptionDestination\(for: voice.chat\).*?\s+"
                                       r"Task \{ await model\.transcribe\(voice, for: target\) \}")
        with self.subTest("fresh chat and draft identity"):
            workspace = (root.parent / "macOS/Sources/AntonMac/Workspace.swift").read_text(encoding="utf8")
            target = workspace.partition("func transcriptionDestination(")[2].partition("\n    }")[0]
            self.assertIn("state.failures == 0", target)
            self.assertIn("recordingDestination(for: place(for: source))", target)
        with self.subTest("request and receipt check both the recording and its original visit"):
            self.assertIn("target == desk.transcriptionDestination(for: voice.chat)", start)
            self.assertIn("unsentVoice.contains", start)
            self.assertIn("voice.computer == desk.service?.api.pairing.baseURL", start)
            self.assertIn("current()", start.partition("guard !isTranscribing")[2])
            self.assertIn("guard current() else { return }", success.partition("let text =")[0])
            self.assertIn("guard current() else { return }", failure.partition("let problem =")[0])
        with self.subTest("do not announce private words in a different chat"):
            self.assertIn('if desk.chat == voice.chat { show(words("You")', success)
            self.assertIn("await desk.dictate(text, into: voice.chat)", success)

    def test_missing_voice_has_a_separate_row_not_a_new_draft_destination(self) -> None:
        root = Path(__file__).resolve().parents[1]
        workspace = (root.parent / "macOS/Sources/AntonMac/Workspace.swift").read_text(encoding="utf8")
        composer = (root / "App/Sources/Composer.swift").read_text(encoding="utf8")
        with self.subTest("only a fresh, populated team list and known archive list establish absence"):
            missing = workspace.partition("func missingRecordingSource(")[2].partition("\n    }")[0]
            for check in ("online", "state.failures == 0", "!snapshot.teams.isEmpty", "let archived = snapshot.archived",
                          "snapshot.team(id) == nil", "!archived.contains(id)"):
                self.assertIn(check, missing)
        with self.subTest("display fallback does not authorize transcription into the main chat"):
            self.assertIn("missingRecordingSource(source) ? .jarvis : place(for: source)", workspace)
            self.assertIn("desk.recordingRow(for: $0.chat) == chat", composer)
            target = workspace.partition("func transcriptionDestination(")[2].partition("\n    }")[0]
            self.assertIn("!missingRecordingSource(source)", target)
            self.assertNotIn("recordingRow(", target)
        with self.subTest("missing and archived have different actions"):
            row = composer.partition("private func unsent(")[2].partition("private func chip(")[0]
            self.assertIn("desk.missingRecordingSource(voice.chat)", row)
            self.assertIn('"The conversation no longer exists"', row)
            self.assertIn('"The thread is archived"', row)
            refresh, _, retry = row.partition("if missing {")[2].partition("} else {")
            self.assertIn("await desk.refresh()", refresh)
            self.assertNotIn("transcribe(", refresh)
            self.assertIn("model.transcribe(voice, for: target)", retry)
            self.assertIn("model.discard(voice)", row)

    def test_late_thread_creation_only_opens_the_confirmed_thread_on_the_original_visit(self) -> None:
        root = Path(__file__).resolve().parents[1]
        workspace = (root.parent / "macOS/Sources/AntonMac/Workspace.swift").read_text(encoding="utf8")
        method = workspace.partition("func newThread(in project:")[2].partition("\n    }")[0]
        before, _, reply = method.partition("await runControl")
        with self.subTest("keep the request and its original navigation"):
            self.assertIn("visit = navigation", before)
            self.assertIn("newThread(project: folder, requestID: request)", reply)
        with self.subTest("consume only successful requests even if the owner has left"):
            confirmed, clear, navigate = reply.partition("threadRequest = nil")
            self.assertTrue(clear)
            self.assertIn("identity == generation", confirmed)
            self.assertIn("!created.isEmpty", confirmed)
            self.assertIn("visit == navigation", navigate.partition("await open(")[0])
        with self.subTest("return an opened chat only if still selected after loading"):
            self.assertIn("-> ChatID?", before)
            self.assertIn("chat == target", reply.partition("await open(target)")[2])
        with self.subTest("an ignored result must not replace the iPhone path"):
            listing = (root / "App/Sources/ChatListView.swift").read_text(encoding="utf8")
            button = listing.partition("private func startThread(")[2].partition("\n    }")[0]
            self.assertIn("let origin = path", button.partition("Task {")[0])
            self.assertIn("let opened = await desk.newThread(in: project, from: menu)", button)
            self.assertIn("path == origin", button.partition("await desk.newThread(in: project, from: menu) { path == origin }")[2])
            self.assertIn("path = [opened]", button)
            self.assertNotIn("path = [desk.chat]", button)

    def test_selecting_the_main_chat_from_the_list_cancels_the_model_open_before_it_changes_the_path(self) -> None:
        """The list and main conversation both have desk.chat == .jarvis, but distinct iOS paths."""
        root = Path(__file__).resolve().parents[1]
        listing = (root / "App/Sources/ChatListView.swift").read_text(encoding="utf8")
        workspace = (root.parent / "macOS/Sources/AntonMac/Workspace.swift").read_text(encoding="utf8")
        method = workspace.partition("func newThread(in project:")[2].partition("\n    }")[0]
        with self.subTest("the phone can withdraw navigation without cancelling creation"):
            self.assertIn("await desk.newThread(in: project, from: menu) { path == origin }", listing)
        with self.subTest("check the phone path before publishing the new model chat"):
            after = method.partition("threadRequest = nil")[2].partition("await open(target)")[0]
            self.assertIn("stillSelected()", after)

    def test_queued_thread_creation_requires_the_computer_and_project_shown_in_the_menu(self) -> None:
        root = Path(__file__).resolve().parents[1]
        shared = root.parent / "macOS/Sources/AntonMac"
        workspace = (shared / "Workspace.swift").read_text(encoding="utf8")
        method = workspace.partition("func newThread(in project:")[2].partition("let request =")[0]
        with self.subTest("reject before reserving a request or contacting the host"):
            self.assertIn("ThreadMenu(connection: generation, visit: navigation)", workspace)
            self.assertIn("from menu: ThreadMenu,", method)
            self.assertIn("menu == threadMenu", method)
            self.assertIn("state.snapshot?.projects.contains(project) == true", method)
        with self.subTest("iPhone captures both kinds of choices when rendering"):
            listing = (root / "App/Sources/ChatListView.swift").read_text(encoding="utf8")
            buttons = listing.partition("private var newThreadButton:")[2].partition("private func startThread(")[0]
            self.assertIn("let menu = desk.threadMenu", buttons.partition("if let projects")[0])
            self.assertIn("startThread(in: $0, from: menu)", buttons)
            self.assertIn("startThread(from: menu)", buttons)
        with self.subTest("Mac captures the menu for the keyboard command and both sidebar buttons"):
            mac = (shared / "AntonMac.swift").read_text(encoding="utf8")
            self.assertEqual(mac.count("let menu = model.threadMenu"), 2)
            self.assertEqual(mac.count("await model.newThread(from: menu)"), 2)
            self.assertIn("await model.newThread(in: project, from: menu)", mac)

    def test_pairing_again_invalidates_pending_search_and_history_before_checking_the_new_key(self) -> None:
        shared = Path(__file__).resolve().parents[2] / "macOS/Sources/AntonMac"
        workspace = (shared / "Workspace.swift").read_text(encoding="utf8")
        pair = workspace.partition("func pair(_ text: String) async")[2].partition("func disconnect()")[0]
        before, _, after = pair.partition("try await candidate.snapshot()")
        with self.subTest("an already paired workspace withdraws search hits and pending opens"):
            self.assertIn("closeSearch()", before)
            close = workspace.partition("func closeSearch()")[2].partition("\n    }")[0]
            for reset in ("searchRequest = nil", "searchHits = []", "searching = false", "searchIssue = nil"):
                self.assertIn(reset, close)
        with self.subTest("withdraw pending pages without leaving a page already on screen"):
            self.assertIn("paging = nil", before)
            same_host = after.partition("if service?.api.pairing.baseURL == link.baseURL")[2].partition("} else {")[0]
            self.assertIn("generation = UUID()", same_host)
            self.assertNotRegex(before + same_host, r"showLatest\(\)|forget\(\)|leaveTrail\(\)|previous = nil")
        with self.subTest("late successes and refusals both require their own request"):
            page = workspace.partition("private func page(until")[2].partition("\n    }")[0]
            self.assertEqual(page.count("guard paging == request"), 2)
            for method in ("searchConversations", "openSearchHit"):
                body = workspace.partition(f"func {method}(")[2].partition("\n    }")[0]
                self.assertIn("searchRequest == request", body.partition("} catch {")[2])
            self.assertIn("let id = UUID()", (shared / "SearchPage.swift").read_text(encoding="utf8"))
