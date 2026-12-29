import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

/// A host may briefly repeat the last request after accepting the decision.
private actor ApprovalHost: HostTransport {
    private var needs: [String]
    private let project: [String]
    private var accept = true
    private(set) var decisions: [URLRequest] = []

    init(needs: [String], project: [String] = []) {
        self.needs = needs
        self.project = project
    }

    func present(_ next: [String]) { needs = next }
    func acceptDecisions(_ value: Bool) { accept = value }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        let json: String
        switch request.url?.path {
        case "/api/state":
            json = """
            {"teams":[{"id":"home","jarvis":true},{"id":"p","name":"Atlas","launched":true}],
             "jarvis_team":"home","needs":[\(needs.joined(separator: ","))],"jarvis":[]}
            """
        case "/api/team":
            json = """
            {"id":"p","name":"Atlas","launched":true,"perms":[\(project.joined(separator: ","))]}
            """
        case "/api/decide":
            decisions.append(request)
            guard accept else { return (409, Data()) }
            json = #"{"ok":true}"#
        default: return (404, Data())
        }
        return (200, Data(json.utf8))
    }
}

final class ApprovalTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)
    private let home = #"{"id":"choice","team":"home","member":"m","tool":"Preview","detail":"Open draft","at":1200}"#
    private let project = #"{"id":"other","team":"p","member":"w","tool":"Preview","detail":"Open plan","at":1300}"#

    private func need(_ permission: String) -> String {
        #"{"kind":"approve","perm":\#(permission)}"#
    }

    @MainActor
    func testDecisionIdentitySurvivesRefreshButExpiresWithThePairing() async throws {
        let host = ApprovalHost(needs: [need(home)])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let first = try XCTUnwrap(model.approval)
        await model.refresh()
        XCTAssertEqual(model.approval, first, "A redraw must not invalidate an unchanged request")
        model.disconnect()
        await model.pair(link.replacingOccurrences(of: "pc.", with: "second."))
        let second = try XCTUnwrap(model.approval)
        XCTAssertEqual(first.id, second.id)
        XCTAssertNotEqual(first, second, "The first PC's button cannot authorize an identical request on the next PC")
        await model.decide(first, allow: true)
        let writes = await host.decisions
        XCTAssertTrue(writes.isEmpty)
        XCTAssertEqual(model.approval, second)
    }

    @MainActor
    func testApprovalMustBelongToTheChatInBothSnapshotAndProjectDetail() async throws {
        let misplaced = #"{"kind":"approve","team":"home","perm":\#(project)}"#
        let incomplete = need(#"{"team":"home","tool":"Preview"}"#)
        let unidentified = need(#"{"team":"home","id":"blank","tool":" "}"#)
        let host = ApprovalHost(needs: [misplaced, incomplete, unidentified], project: [home, project])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertNil(model.approval)
        XCTAssertFalse(model.chatsNeedingAttention.contains(.jarvis))
        await model.open(.team("p"))
        XCTAssertEqual(model.approval?.id, "other")
        let writes = await host.decisions
        XCTAssertTrue(writes.isEmpty)
    }

    private struct Decision: Decodable, Equatable {
        let id: String
        let allow: Bool
    }

    private func sent(_ host: ApprovalHost) async throws -> [Decision] {
        let requests = await host.decisions
        return try requests.map { request in
            try JSONDecoder().decode(Decision.self, from: XCTUnwrap(request.httpBody))
        }
    }

    @MainActor
    func testAcceptedDecisionAdvancesPastARepeatedSnapshotWithoutReplaying() async throws {
        let next = home.replacingOccurrences(of: "choice", with: "next")
        let host = ApprovalHost(needs: [need(home), need(next)])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let first = try XCTUnwrap(model.approval)
        await model.refresh()
        await model.decide(first, allow: true)
        let second = try XCTUnwrap(model.approval)
        XCTAssertEqual(second.id, "next")
        XCTAssertTrue(model.chatsNeedingAttention.contains(.jarvis))
        await model.decide(first, allow: false)
        XCTAssertEqual(model.approval, second)
        await model.decide(second, allow: false)
        await model.refresh()
        XCTAssertNil(model.approval)
        XCTAssertTrue(model.chatsNeedingAttention.isEmpty)
        let writes = try await sent(host)
        XCTAssertEqual(writes, [Decision(id: "choice", allow: true), Decision(id: "next", allow: false)])
    }

    @MainActor
    func testChangedDetailsAndChatSwitchInvalidateTheEarlierButton() async throws {
        let host = ApprovalHost(needs: [need(home)])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let first = try XCTUnwrap(model.approval)
        await host.present([need(home.replacingOccurrences(of: "draft", with: "plan"))])
        await model.refresh()
        let changed = try XCTUnwrap(model.approval)
        XCTAssertNotEqual(first, changed)
        await model.decide(first, allow: true)
        await model.open(.team("p"))
        await model.decide(changed, allow: false)
        let writes = await host.decisions
        XCTAssertTrue(writes.isEmpty)
    }

    @MainActor
    func testAListAnswersAnotherConversationButNotAChangedRequest() async throws {
        let host = ApprovalHost(needs: [need(project)], project: [project])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertNil(model.approval, "the main chat has nothing to approve")
        let shown = try XCTUnwrap(model.state.urgentNeeds.first.flatMap { model.listedApproval(for: $0) })
        await host.present([need(project.replacingOccurrences(of: "plan", with: "draft"))])
        await model.refresh()
        await model.decideListed(shown, allow: true)
        let early = await host.decisions
        XCTAssertTrue(early.isEmpty)
        let changed = try XCTUnwrap(model.state.urgentNeeds.first.flatMap { model.listedApproval(for: $0) })
        await model.decideListed(changed, allow: true)
        let sent = await host.decisions
        XCTAssertEqual(sent.count, 1)
    }

    @MainActor
    func testALongRequestIsAllowedOnlyWhereItsWholeTextIsShown() async throws {
        let long = project.replacingOccurrences(of: #""Open plan""#, with: #""Open…","full":"Open plan and delete it""#)
        let host = ApprovalHost(needs: [need(long)], project: [long])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let listed = try XCTUnwrap(model.state.urgentNeeds.first.flatMap { model.listedApproval(for: $0) })
        await model.decideListed(listed, allow: true)
        let early = await host.decisions
        XCTAssertTrue(early.isEmpty)
        await model.open(.team("p"))
        let shown = try XCTUnwrap(model.approval)
        XCTAssertEqual(shown.permission.full, "Open plan and delete it")
        await model.decide(shown, allow: true)
        let writes = try await sent(host)
        XCTAssertEqual(writes, [Decision(id: "other", allow: true)])
    }

    @MainActor
    func testANotificationOnlyDeniesARequestThatStillWaits() async throws {
        let host = ApprovalHost(needs: [need(project)])
        let vault = MemoryVault()
        await Workspace(vault: vault, transport: host).pair(link)
        // The system can start the app only to deliver the answer.
        let model = Workspace(vault: vault, transport: host)
        let gone = await model.denyFromNotification("gone")
        XCTAssertTrue(gone)
        await host.acceptDecisions(false)
        let lost = await model.denyFromNotification("other")
        XCTAssertFalse(lost, "the notification must come back")
        await host.acceptDecisions(true)
        let answered = await model.denyFromNotification("other")
        XCTAssertTrue(answered)
        let writes = try await sent(host)
        XCTAssertEqual(writes, Array(repeating: Decision(id: "other", allow: false), count: 2))
    }

    @MainActor
    func testRejectedProjectDecisionCanBeRetriedManually() async throws {
        let host = ApprovalHost(needs: [need(project)], project: [project])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        let prompt = try XCTUnwrap(model.approval)
        await host.acceptDecisions(false)
        await model.decide(prompt, allow: false)
        XCTAssertNotNil(model.alert)
        XCTAssertEqual(model.approval, prompt)
        await host.acceptDecisions(true)
        await model.decide(prompt, allow: false)
        XCTAssertNil(model.alert)
        XCTAssertNil(model.approval)
        XCTAssertTrue(model.chatsNeedingAttention.isEmpty)
        let writes = try await sent(host)
        XCTAssertEqual(writes, Array(repeating: Decision(id: "other", allow: false), count: 2))
    }
}
