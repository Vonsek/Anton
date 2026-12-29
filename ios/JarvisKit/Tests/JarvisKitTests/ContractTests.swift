import XCTest
@testable import JarvisKit

/// Examples of what the Windows host sends and expects, with invented content.
/// `contract-fields.json` lists every field the app reads. The same list is meant
/// for a test on the Windows side, so a renamed field fails before an installation.
final class ContractTests: XCTestCase {
    private func object(_ name: String) throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: Fixture.data("contract-" + name)) as? [String: Any])
    }

    private func decode<T: Decodable>(_ type: T.Type, _ name: String) throws -> T {
        try Response.decode(type, status: 200, body: Fixture.data("contract-" + name))
    }

    private func has(_ path: ArraySlice<String>, in value: Any?) -> Bool {
        guard let key = path.first else { return value != nil }
        let list = key.hasSuffix("[]")
        guard let next = (value as? [String: Any])?[list ? String(key.dropLast(2)) : key] else { return false }
        guard list else { return has(path.dropFirst(), in: next) }
        return (next as? [Any])?.contains { has(path.dropFirst(), in: $0) } == true
    }

    func testExamplesHoldEveryFieldTheAppReads() throws {
        let fields = try object("fields")
        for (name, files) in ["state": ["state"], "team": ["project", "thread"], "history": ["history"], "search": ["search"]] {
            let examples = try files.map(object)
            for path in try XCTUnwrap(fields[name] as? [String]) {
                let parts = path.split(separator: ".").map(String.init)[...]
                XCTAssertTrue(examples.contains { has(parts, in: $0) }, "\(name): \(path)")
            }
        }
    }

    func testRecordedPrivateNotesSurviveDecodingOnlyInTheirOwnChat() throws {
        let fields = try object("fields")
        let privatePaths = try XCTUnwrap(fields["private_messages"] as? [String])
        XCTAssertFalse(privatePaths.isEmpty)
        for name in ["thread", "history"] {
            let example = try object(name)
            for path in privatePaths {
                XCTAssertTrue(has(path.split(separator: ".").map(String.init)[...], in: example), "\(name): \(path)")
            }
        }

        let state = try decode(JarvisState.self, "state")
        let thread = try decode(TeamDetail.self, "thread")
        struct Page: Decodable { let messages: [ChatLine] }
        XCTAssertEqual(try decode(Page.self, "history").messages, thread.messages)
        let project = try decode(TeamDetail.self, "project")
        XCTAssertTrue(project.messages.allSatisfy { $0.saved.isEmpty })
        var app = AppState()
        app.snapshot = state
        app.connection = .online
        for (chat, source, text) in [(ChatID.jarvis, "a10000000001", "the tide tables"),
                                     (.team(thread.id), "b10000000003", "the spring tide")] {
            app.openChat = chat
            app.detail = chat == .jarvis ? nil : thread
            let map = try XCTUnwrap(ChatMemoryMap(state: app))
            let visible = map.page(onlyMemories: true).nodes
            XCTAssertEqual(visible.map(\.id.messageID), [source])
            let note = try XCTUnwrap(visible.first?.notes.first)
            XCTAssertEqual(note.text, text)
            XCTAssertNil(note.replaced)
            XCTAssertFalse(note.removed)
            XCTAssertEqual(note.mapSource, true)
        }
    }

    func testRecordedChoicesKeepTheirAnswerTextAndOrdinaryErrorsRemainRetryable() throws {
        let state = try decode(JarvisState.self, "state")
        let main = try XCTUnwrap(state.jarvisSummary?.asks.first)
        let thread = try XCTUnwrap(state.team("anton-direct-1a2b3c4d5e6f")?.asks.first)
        XCTAssertEqual(main.id, "a20000000001")
        XCTAssertTrue(main.recommended)
        XCTAssertEqual(main.at, 0)
        let pdf = try XCTUnwrap(main.options.first)
        XCTAssertEqual(pdf.detail, "Ready to print")
        XCTAssertEqual(main.answer(pdf), "> How should I share the tide tables?\n\nPDF")
        XCTAssertEqual(thread.id, "b20000000001")
        XCTAssertFalse(thread.recommended)
        XCTAssertEqual(thread.at, 0)
        XCTAssertNil(thread.answer(pdf))
        let local = try XCTUnwrap(thread.options.last)
        XCTAssertEqual(local.detail, "Harbor clock")
        XCTAssertEqual(thread.answer(local), "> Which times should I use?\n\nLocal time")
        let failure = try XCTUnwrap(state.needs.first { $0.kind == .fix })
        XCTAssertFalse(failure.interrupted)
    }

    func testStateShowsThreadsByProjectAndTheLiveWork() throws {
        var app = AppState()
        app.snapshot = try decode(JarvisState.self, "state")
        let state = try XCTUnwrap(app.snapshot)
        XCTAssertEqual(state.firstName, "Robin")
        XCTAssertTrue(state.supportsReadThrough)
        XCTAssertEqual(state.projects.map(\.name), ["harbor", "lighthouse"])
        XCTAssertEqual(state.resources?.mode, .balanced)
        XCTAssertEqual(state.resources?.availability, .ready)
        XCTAssertEqual(state.jarvis.map(\.id), ["a10000000001", "a10000000002", "a10000000003"])

        let links = Present.lines(for: .jarvis, state: state, detail: nil).flatMap { MessageBlock.links(in: $0.shown) }
        XCTAssertEqual(links.map(\.title), ["the tide tables"])
        XCTAssertNotNil(state.team(try XCTUnwrap(links.first?.link.team)))
        XCTAssertEqual(state.archived?.count, 1)

        XCTAssertEqual(app.threadGroups.map(\.project), [nil, "harbor"])
        XCTAssertEqual(app.threadGroups[0].rows.map(\.name), ["Plan the ferry trip"])
        XCTAssertEqual(app.threadGroups[1].rows.map(\.name), [untitledThread, "Compare the tide tables"])
        XCTAssertEqual(app.rows.filter { !$0.isJarvis && !$0.isThread }.map(\.name), ["Lighthouse"])

        let tide = try XCTUnwrap(app.threadGroups[1].rows.last)
        XCTAssertTrue(tide.busy)
        XCTAssertEqual(tide.live?.key, "Running tests")
        XCTAssertEqual(tide.live?.elapsed(at: state.now), "2 min")
        XCTAssertEqual(app.rows.first?.live?.kind, "thinking")
        XCTAssertNil(app.rows.last?.live, "a project that waits for a decision is not working")
    }

    func testNeedsCarryTheWholeRequestAndTheTimeOfTheError() throws {
        let needs = try decode(JarvisState.self, "state").needs
        XCTAssertEqual(needs.map(\.kind), [.approve, .approve, .fix, .reply, .reply])
        XCTAssertEqual(needs[0].permission?.needsOpening, false)
        XCTAssertEqual(needs[1].permission?.needsOpening, true)
        XCTAssertEqual(needs[1].permission?.full?.contains("--speed 3"), true)
        XCTAssertEqual(needs[1].team, needs[1].permission?.team)
        XCTAssertGreaterThan(needs[2].at, 0)
        XCTAssertEqual(needs[3].count, 1)
    }

    func testThreadAndProjectDetails() throws {
        let state = try decode(JarvisState.self, "state")
        let thread = try decode(TeamDetail.self, "thread")
        XCTAssertEqual(thread.live?.recent.map(\.object), ["march.csv", "tides.ts", nil])
        XCTAssertEqual(thread.members.map(\.status), ["working"])
        XCTAssertNil(thread.roadmap)
        XCTAssertFalse(thread.roadmapError)
        XCTAssertNil(thread.goal?.percent)
        let lines = Present.lines(for: .team(thread.id), state: state, detail: thread)
        XCTAssertEqual(lines.map(\.sender), [briefSender, "Anton", "Du"])
        XCTAssertEqual(MessageBlock.links(in: lines[1].shown).map(\.link.message), ["a10000000001"])

        let project = try decode(TeamDetail.self, "project")
        XCTAssertEqual(project.perms, state.needs.compactMap(\.permission))
        XCTAssertEqual(project.members.last?.at, state.needs[2].at)
        XCTAssertEqual(project.tasks.map(\.number), [1, 2])
        XCTAssertEqual(project.goal?.percent, 50)
        XCTAssertEqual(Present.lines(for: .team(project.id), state: state, detail: project).count, 2, "traffic between agents stays out")
        let progress = try XCTUnwrap(RoadmapProgress(XCTUnwrap(project.roadmap)))
        XCTAssertEqual([progress.done, progress.total, progress.tested, progress.running, progress.missing], [1, 3, 1, 1, 1])
        XCTAssertEqual(progress.stages[0].items.map(\.step.teamMissing), [false, false, true])

        let page = try decode(HistoryPage.self, "history")
        XCTAssertEqual(try page.rows(for: .team(thread.id), hostTeam: thread.id, until: "b10000000003", lead: "Anton", direct: true).count, 3)
    }

    func testRepliesAndRefusals() throws {
        let replies = try object("replies")
        func reply<T: Decodable>(_ type: T.Type, _ name: String) throws -> T {
            let example = try XCTUnwrap(replies[name] as? [String: Any], name)
            let body = try JSONSerialization.data(withJSONObject: XCTUnwrap(example["body"]))
            return try Response.decode(type, status: XCTUnwrap(example["status"] as? Int), body: body)
        }
        XCTAssertEqual(try reply(ActionReply.self, "say").messageID, "a10000000004")
        XCTAssertEqual(try reply(ActionReply.self, "say again").messageID, "a10000000004")
        XCTAssertEqual(try reply(ActionReply.self, "new-thread").message, "anton-direct-2b3c4d5e6f70")
        XCTAssertTrue(try reply(ActionReply.self, "read").ok)
        XCTAssertEqual(try reply(VoiceReply.self, "voice").text, "What is left this week?")
        let reason = "This error is no longer current. Refresh to see the latest status."
        XCTAssertThrowsError(try reply(ActionReply.self, "old error")) {
            XCTAssertEqual($0 as? JarvisError, .server(reason))
            XCTAssertEqual(($0 as? JarvisError)?.message, reason, "the owner sees why the host said no")
        }
        XCTAssertThrowsError(try reply(ActionReply.self, "wrong site")) {
            XCTAssertEqual(($0 as? JarvisError)?.needsPairing, false)
        }
        XCTAssertThrowsError(try reply(ActionReply.self, "full queue")) { XCTAssertEqual($0 as? JarvisError, .busy) }
    }

    func testEveryRequestMatchesWhatTheHostReads() throws {
        let api = API(pairing: Fixture.pairing)
        let id = try XCTUnwrap(UUID(uuidString: "0B8D9A52-6A3E-4C0F-9F5D-2F6F3F0A1C11"))
        let tide = ChatID.team("anton-direct-1a2b3c4d5e6f"), thread = "anton-direct-1a2b3c4d5e6f"
        let built: [String: URLRequest] = [
            "state": api.state(), "team": api.team(thread), "search": api.search("spring tide"),
            "history": api.history(team: thread, until: "b10000000003"),
            "say": api.say("Hello", to: .jarvis, deliveryID: id),
            "say in a thread": api.say("Hello", to: tide, deliveryID: id),
            "say with a file": api.say("", to: .jarvis, files: ["C:/Work/chart.png"], deliveryID: id),
            "edit": api.edit(.jarvis, id: "a10000000003", expected: "Good.", text: "Great."),
            "read": api.read(team: thread, through: "b10000000002"),
            "decide": api.decide(permission: "6f70819203a4", allow: false),
            "retry": api.retry(member: "5e6f708192a3", at: 1_766_400_150_000),
            "stop-work": api.stopWork(team: "4d5e6f708192"),
            "start": api.start(team: "4d5e6f708192"),
            "new-thread": api.newThread(requestID: id),
            "new-thread in a project": api.newThread(project: "C:/Work/harbor", requestID: id),
            "archive-thread": api.archiveThread(thread),
            "resource-mode": api.setResourceMode(.quiet),
            "pause-heavy": api.setHeavyWorkPaused(true), "resume-heavy": api.setHeavyWorkPaused(false),
            "upload": api.upload(Data([1]), named: "tide chart.png", to: tide),
            "voice": api.voice(wav: Data([1])),
        ]
        let expected = try object("requests")
        XCTAssertEqual(Set(built.keys), Set(expected.keys))
        for (name, request) in built {
            let example = try XCTUnwrap(expected[name] as? [String: Any], name)
            let url = try XCTUnwrap(request.url)
            XCTAssertEqual(request.httpMethod, example["method"] as? String, name)
            XCTAssertEqual(url.path + (url.query(percentEncoded: true).map { "?" + $0 } ?? ""), example["path"] as? String, name)
            for (header, value) in example["headers"] as? [String: String] ?? [:] {
                XCTAssertEqual(request.value(forHTTPHeaderField: header), value, name)
            }
            guard let body = example["body"] else { continue }
            let sent = try JSONSerialization.jsonObject(with: XCTUnwrap(request.httpBody))
            XCTAssertEqual(sent as? NSDictionary, body as? NSDictionary, name)
        }
    }

    func testLightMarkdownBecomesHeadingsListsAndCode() {
        XCTAssertEqual(MessageBlock.parse("Done.\n\n## Next\n- One\n  * Two\n\n```swift\nlet a = 1\n# not a title\n```\nEnd #1"), [
            .text("Done."), .heading("Next"), .text("• One\n  • Two"), .code("let a = 1\n# not a title"), .text("End #1"),
        ])
        XCTAssertEqual(MessageBlock.parse("```\nunfinished"), [.code("unfinished")])
        XCTAssertEqual(MessageBlock.parse("#tag and ```inline```\n-5 degrees"), [.text("#tag and ```inline```\n-5 degrees")])
        XCTAssertEqual(MessageBlock.parse(""), [])
    }
}
