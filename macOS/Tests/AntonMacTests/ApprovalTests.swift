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
        let writes = await host.decisions
        XCTAssertTrue(writes.isEmpty)
    }

    @MainActor
    func testApprovalMustBelongToTheChatInBothSnapshotAndProjectDetail() async throws {
        let misplaced = #"{"kind":"approve","team":"home","perm":\#(project)}"#
        let incomplete = need(#"{"team":"home","tool":"Preview"}"#)
        let host = ApprovalHost(needs: [misplaced, incomplete], project: [home, project])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertNil(model.approval)
        XCTAssertFalse(model.chatsNeedingAttention.contains(.jarvis))
        await model.open(.team("p"))
        XCTAssertEqual(model.approval?.id, "other")
        let writes = await host.decisions
        XCTAssertTrue(writes.isEmpty)
    }
}
