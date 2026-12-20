import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

private actor ResourceHost: HostTransport {
    private var mode = "balanced"
    private var paused = false
    private var automatic = false
    private var capacity = true
    private var now: Int64 = 700

    func offer(mode: String = "balanced", paused: Bool = false, automatic: Bool = false, capacity: Bool = true) {
        self.mode = mode
        self.paused = paused
        self.automatic = automatic
        self.capacity = capacity
    }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        guard request.url?.path == "/api/state" else { return (404, Data()) }
        let state = """
        {"teams":[{"id":"home","jarvis":true}],"jarvis_team":"home","jarvis":[],"now":\(now),
         "resources":{"mode":"\(mode)","paused_heavy":\(paused),"pause_heavy_requested":\(paused || automatic),
                       "admit_heavy":\(capacity && !paused && !automatic)}}
        """
        return (200, Data(state.utf8))
    }
}

final class ResourceControlTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)

    @MainActor
    func testWindowsResourceChangesAreVisibleEvenWhenTheConversationIsUnchanged() async throws {
        let host = ResourceHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        // Freeze the host clock so unrelated fields cannot mask dropped controls.
        let baseline = try XCTUnwrap(model.state.snapshot)
        await host.offer(mode: "quiet")
        await model.refresh()
        XCTAssertTrue(baseline != model.state.snapshot, "Mode changes must reach the Mac")
        await host.offer(paused: true)
        await model.refresh()
        let paused = try XCTUnwrap(model.state.snapshot)
        XCTAssertTrue(baseline != paused, "The owner's heavy-work pause disappeared")
        await host.offer(automatic: true)
        await model.refresh()
        let automatic = try XCTUnwrap(model.state.snapshot)
        XCTAssertTrue(paused != automatic, "Only an owner pause can be resumed from Settings")
        await host.offer(capacity: false)
        await model.refresh()
        XCTAssertTrue(automatic != model.state.snapshot, "Waiting for capacity differs from an automatic pause")
        XCTAssertTrue(baseline != model.state.snapshot, "A closed queue cannot be reported as ready")
    }
}
