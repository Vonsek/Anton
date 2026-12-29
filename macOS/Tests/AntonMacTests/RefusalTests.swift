import Combine
import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

/// Turning access off on the computer, or one failed answer there, must not cost
/// the owner a new pairing or anything that was written.
private actor ChangingHost: HostTransport {
    private var status = 200
    private var clock: Int64 = 1_000_000
    private var text = "Hello"
    func respond(with status: Int) { self.status = status }
    func advance(_ milliseconds: Int64) { clock += milliseconds }
    func change(_ text: String) { self.text = text }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        guard status == 200 else { return (status, Data("Off".utf8)) }
        let state = #"{"jarvis_team":"home","now":\#(clock),"teams":[{"id":"home","jarvis":true}],"jarvis":[{"id":"a","from":"lead","to":"user","text":"\#(text)","at":5}]}"#
        return (200, Data(state.utf8))
    }
}

final class RefusalTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)
    private let renewed = "https://pc.example.test/?k=" + String(repeating: "b", count: 64)

    @MainActor
    func testARefusalKeepsTheKeyAndTheDraftsAndEndsByItself() async {
        for status in [401, 403] {
            let host = ChangingHost(), vault = MemoryVault()
            let model = Workspace(vault: vault, transport: host)
            await model.pair(link)
            model.draft.text = "Not sent yet"
            await host.respond(with: status)
            await model.refresh()
            await model.refresh()
            XCTAssertTrue(model.paired, "\(status)")
            XCTAssertFalse(model.online)
            XCTAssertFalse(model.canSend)
            XCTAssertNotNil(model.refusal)
            XCTAssertNil(model.alert, "a repeated look must not raise the same message again")
            XCTAssertEqual(vault.value?.key, String(repeating: "a", count: 64))
            XCTAssertEqual(vault.draftTexts, ["": "Not sent yet"])
            await host.respond(with: 200)
            await model.refresh()
            XCTAssertTrue(model.online)
            XCTAssertNil(model.refusal)
            XCTAssertEqual(model.draft.text, "Not sent yet")
        }
    }

    @MainActor
    func testRestartingWhileTurnedOffKeepsTheLink() async {
        let host = ChangingHost(), vault = MemoryVault()
        await Workspace(vault: vault, transport: host).pair(link)
        vault.draftTexts = ["": "From yesterday"]
        await host.respond(with: 403)
        let reopened = Workspace(vault: vault, transport: host)
        await reopened.restore()
        XCTAssertTrue(reopened.paired)
        XCTAssertEqual(reopened.refusal, "Turned off on the computer.")
        XCTAssertEqual(reopened.draft.text, "From yesterday")
        XCTAssertNotNil(vault.value)
    }

    @MainActor
    func testPairingAgainAfterAKeychainFailureBringsBackTheDraftsOfThatComputer() async {
        for (address, kept) in [(renewed, "From yesterday"), (link.replacingOccurrences(of: "pc.", with: "second."), "")] {
            let vault = MemoryVault()
            await Workspace(vault: vault, transport: ChangingHost()).pair(link)
            vault.draftTexts = ["": "From yesterday"]
            vault.locked = true
            let model = Workspace(vault: vault, transport: ChangingHost())
            await model.restore()
            XCTAssertFalse(model.paired)
            XCTAssertNotNil(model.alert)
            XCTAssertEqual(vault.draftTexts, ["": "From yesterday"])
            await model.pair(address)
            XCTAssertTrue(model.online)
            XCTAssertEqual(model.draft.text, kept)
        }
    }

    @MainActor
    func testANewKeyForTheSameComputerKeepsDraftsAndAnotherComputerDoesNot() async {
        let host = ChangingHost(), vault = MemoryVault()
        let model = Workspace(vault: vault, transport: host)
        await model.pair(link)
        model.draft.text = "Keep me"
        await model.pair(renewed)
        XCTAssertEqual(vault.value?.key, String(repeating: "a", count: 64), "a working link is never replaced")
        await host.respond(with: 401)
        await model.refresh()
        await model.pair(renewed)
        XCTAssertEqual(vault.value?.key, String(repeating: "a", count: 64), "a refused link is never saved")
        XCTAssertFalse(model.working)
        await host.respond(with: 200)
        await model.pair(renewed)
        XCTAssertEqual(vault.value?.key, String(repeating: "b", count: 64))
        XCTAssertTrue(model.online)
        XCTAssertFalse(model.working)
        XCTAssertEqual(model.draft.text, "Keep me")
        await host.respond(with: 401)
        await model.refresh()
        await host.respond(with: 200)
        await model.pair(link.replacingOccurrences(of: "pc.", with: "second."))
        XCTAssertEqual(model.host, "second.example.test")
        XCTAssertTrue(model.draft.text.isEmpty)
        XCTAssertFalse(model.working)
    }

    @MainActor
    func testOnlyTheClockDoesNotRedrawEveryView() async {
        let host = ChangingHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.refresh()
        var redraws = 0
        let watch = model.$state.dropFirst().sink { _ in redraws += 1 }
        for _ in 0..<5 {
            await host.advance(2_000)
            await model.refresh()
        }
        XCTAssertEqual(redraws, 0)
        await host.advance(30_000)
        await model.refresh()
        XCTAssertEqual(redraws, 1, "relative times still move on")
        await host.advance(2_000)
        await host.change("Changed")
        await model.refresh()
        XCTAssertEqual(redraws, 2)
        XCTAssertEqual(model.lines.last?.text, "Changed")
        watch.cancel()
    }
}
