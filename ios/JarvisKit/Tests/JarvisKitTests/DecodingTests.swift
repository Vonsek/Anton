import XCTest
@testable import JarvisKit

final class DecodingTests: XCTestCase {
    func testGlodUsesOptionalFieldsFromThePairedPC() throws {
        let data = Data(#"{"first_name":"Robin","teams":[{"phase":"Analyserar"}]}"#.utf8)
        let state = try Response.decode(JarvisState.self, status: 200, body: data)
        XCTAssertEqual(state.firstName, "Robin")
        XCTAssertEqual(state.teams.first?.phase, "Analyserar")
        XCTAssertNil(try Fixture.state().firstName)
        XCTAssertNil(try Fixture.state().teams.first?.phase)
    }

    func testStateDecodesTeamsNeedsFeedAndJarvisChat() throws {
        let s = try Fixture.state()
        XCTAssertEqual(s.teams.count, 3)
        XCTAssertEqual(s.jarvisTeam, "0f9e8d7c6b5a")
        XCTAssertEqual(s.now, 1_765_900_200_000)
        XCTAssertEqual(s.jarvis.count, 3)
        XCTAssertEqual(s.jarvis[1].from, "lead")
        XCTAssertEqual(s.jarvis[1].to, "user")
        XCTAssertEqual(s.feed.count, 2)
        XCTAssertEqual(s.feed[0].teamName, "spelet")
    }

    func testTeamSummaryFields() throws {
        let s = try Fixture.state()
        let t = try XCTUnwrap(s.team("a1b2c3d4e5f6"))
        XCTAssertEqual(t.name, "spelet")
        XCTAssertTrue(t.launched)
        XCTAssertEqual(t.status, "waiting")
        XCTAssertEqual(t.working, 1)
        XCTAssertEqual(t.members, 3)
        XCTAssertEqual(t.unread, 2)
        XCTAssertFalse(t.isJarvis)
        XCTAssertFalse(t.leadBusy)
        XCTAssertEqual(t.activity, "Kör cargo test")
        XCTAssertEqual(t.last?.from, "lead")
        XCTAssertNil(t.last?.to, "the preview line has no recipient")

        let j = try XCTUnwrap(s.jarvisSummary)
        XCTAssertTrue(j.isJarvis)
        XCTAssertTrue(j.leadBusy)
        XCTAssertNil(j.activity)

        let off = try XCTUnwrap(s.team("112233445566"))
        XCTAssertFalse(off.launched)
        XCTAssertNil(off.last)
    }

    func testNeedsOfEveryKind() throws {
        let s = try Fixture.state()
        XCTAssertEqual(s.needs.map(\.kind), [.approve, .fix, .reply])

        let a = s.needs[0]
        XCTAssertEqual(a.teamName, "spelet")
        XCTAssertEqual(a.permission?.id, "p00000000001")
        XCTAssertEqual(a.permission?.tool, "terminalen")
        XCTAssertEqual(a.permission?.detail, "cargo test --release")
        XCTAssertEqual(a.team, "a1b2c3d4e5f6", "an approval takes its team from the permission")

        let f = s.needs[1]
        XCTAssertEqual(f.member, "m00000000002")
        XCTAssertEqual(f.memberName, "tester")
        XCTAssertEqual(f.detail, "Agenten svarade inte i tid. Försök igen.")

        let r = s.needs[2]
        XCTAssertEqual(r.from, "lead")
        XCTAssertEqual(r.count, 2)

        XCTAssertEqual(Set(s.needs.map(\.id)).count, 3, "every need has its own id")
    }

    func testEmptyStateWithoutJarvisTeam() throws {
        let s = try Fixture.state("state-empty")
        XCTAssertTrue(s.teams.isEmpty)
        XCTAssertNil(s.jarvisTeam)
        XCTAssertNil(s.jarvisSummary)
    }

    func testUnknownFieldsAndKindsDoNotBreakDecoding() throws {
        let s = try Fixture.state("state-future")
        XCTAssertEqual(s.teams.first?.status, "sleeping")
        XCTAssertEqual(s.needs.first?.kind, .unknown)
        XCTAssertTrue(s.feed.isEmpty, "a missing list falls back to empty")
        XCTAssertNil(s.jarvisTeam)
    }

    func testBoardTotalsAreIndependentOfDailyList() throws {
        let json = #"{"goal":{"total":8,"done":3,"working":2,"planned":2,"review":1,"percent":38},"tasks":[]}"#
        let team = try Response.decode(TeamDetail.self, status: 200, body: Data(json.utf8))
        XCTAssertEqual(team.goal?.total, 8)
        XCTAssertEqual(team.goal?.percent, 38)
        XCTAssertNil(try Fixture.team().goal)
    }

    func testWidgetContainsOnlyAggregatesAndTime() throws {
        let json = #"{"teams":[{"name":"PrivateProject","working":2},{"working":1,"jarvis":true}],"needs":[{"detail":"SecretText"}]}"#
        let snapshot = try Response.decode(JarvisState.self, status: 200, body: Data(json.utf8))
        let status = PublicStatus(snapshot, at: Date(timeIntervalSince1970: 100))
        XCTAssertEqual(status.working, 3)
        XCTAssertEqual(status.needs, 1)
        let encoded = try JSONEncoder().encode(status)
        let object = try JSONDecoder().decode([String: Double].self, from: encoded)
        XCTAssertEqual(Set(object.keys), ["working","needs","at"])
    }

    func testOpeningAntonFromSiriReplacesTheTeamOnce() {
        var route = AssistantShortcut()
        var path: [ChatID] = [.team("active")]
        XCTAssertFalse(route.consume(into: &path))
        XCTAssertEqual(path, [.team("active")])
        route.request()
        route.request()
        XCTAssertTrue(route.consume(into: &path))
        XCTAssertEqual(path, [.jarvis])
        path.removeAll()
        XCTAssertFalse(route.consume(into: &path))
        XCTAssertTrue(path.isEmpty)
    }

    func testRoadmapDecodesConfirmationSeparatelyFromBoardStatus() throws {
        let json = #"{"team":"Desktop","number":2,"title":"Compile","status":"done","tested_revision":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","running":false}"#
        let step = try Response.decode(NamedRoadmap.Step.self, status: 200, body: Data(json.utf8))
        XCTAssertEqual(step.testedRevision, String(repeating: "a", count: 40))
        XCTAssertEqual(step.running, false)
    }

    func testNamedRoadmapDoesNotUseTheDailyFeed() throws {
        let json = #"{"roadmap":{"title":"Beta","total":1,"done":1,"milestones":[{"title":"Build","acceptance":"Binary","done":1,"tasks":[{"team":"Desktop","number":2,"title":"Compile","owner":null,"status":"done"}]}]},"tasks":[]}"#
        let team = try Response.decode(TeamDetail.self, status: 200, body: Data(json.utf8))
        XCTAssertEqual(team.roadmap?.milestones.first?.tasks.first?.team, "Desktop")
        XCTAssertEqual(team.roadmap?.done, 1)
        XCTAssertNil(try Fixture.team().roadmap)
    }

    func testTeamDetail() throws {
        let d = try Fixture.team()
        XCTAssertEqual(d.id, "a1b2c3d4e5f6")
        XCTAssertEqual(d.members.count, 3)
        XCTAssertTrue(d.members[0].isLead)
        XCTAssertEqual(d.members[2].error, "Agenten svarade inte i tid. Försök igen.")
        XCTAssertNil(d.members[1].error)
        XCTAssertEqual(d.messages.count, 5)
        XCTAssertEqual(d.tasks.map(\.number), [1, 2])
        XCTAssertNil(d.tasks[1].who)
        XCTAssertEqual(d.logs.count, 1)
        XCTAssertEqual(d.perms.first?.id, "p00000000001")
    }

    func testActionAndVoiceReplies() throws {
        let ok = try Response.decode(ActionReply.self, status: 200, body: Fixture.data("action-ok"))
        XCTAssertTrue(ok.ok)
        XCTAssertEqual(ok.message, "Skickat")
        let v = try Response.decode(VoiceReply.self, status: 200, body: Fixture.data("voice"))
        XCTAssertEqual(v.text, "Gör knapparna större")
    }

    func testNullForANonOptionalFieldFallsBack() throws {
        let json = #"{"teams":[{"id":"x","name":null,"unread":null,"lead_busy":null}],"now":1}"#
        let s = try Response.decode(JarvisState.self, status: 200, body: Data(json.utf8))
        XCTAssertEqual(s.teams.first?.name, "")
        XCTAssertEqual(s.teams.first?.unread, 0)
        XCTAssertEqual(s.teams.first?.leadBusy, false)
    }
}
