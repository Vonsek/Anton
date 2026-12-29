import AppKit
import Foundation
import JarvisKit
import SwiftUI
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

    enum Reply { case accepted, staleClock, ignored, denied }
    private var reply = Reply.accepted
    private var hold = false
    private var gate: CheckedContinuation<Void, Never>?
    private(set) var changes: [URLRequest] = []

    func respond(_ reply: Reply, hold: Bool = false) { self.reply = reply; self.hold = hold }
    func advanceClock() { now += 1 }
    func release() { gate?.resume(); gate = nil }
    var waiting: Bool { gate != nil }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        if request.httpMethod == "POST" {
            changes.append(request)
            let response = reply
            if hold {
                hold = false
                await withCheckedContinuation { gate = $0 }
            }
            if response == .denied { return (401, Data()) }
            if response != .staleClock { now += 1 }
            if response != .ignored {
                switch request.url?.path {
                case "/api/resource-mode":
                    struct Body: Decodable { let mode: String }
                    mode = try JSONDecoder().decode(Body.self, from: request.httpBody ?? Data()).mode
                case "/api/pause-heavy": paused = true
                case "/api/resume-heavy": paused = false
                default: return (404, Data())
                }
            }
            return (200, Data(#"{"ok":true}"#.utf8))
        }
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

    @MainActor
    func testModeAndOwnerPauseUseRealWindowsCommandsAndOnlyResumeOwnerPauses() async throws {
        let host = ResourceHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let current = try XCTUnwrap(model.resourceControls)
        XCTAssertEqual(current.settings.availability, .ready)
        await model.changeResources(.mode(.performance), from: current)
        let performance = try XCTUnwrap(model.resourceControls)
        XCTAssertEqual(performance.settings.mode, .performance)
        await model.changeResources(.ownerPause(true), from: current)
        await model.changeResources(.ownerPause(true), from: performance)
        let paused = try XCTUnwrap(model.resourceControls)
        XCTAssertEqual(paused.settings.availability, .paused)
        await model.changeResources(.ownerPause(false), from: paused)
        await host.offer(automatic: true)
        await model.refresh()
        let pressure = try XCTUnwrap(model.resourceControls)
        XCTAssertEqual(pressure.settings.availability, .waiting)
        await model.changeResources(.ownerPause(false), from: pressure)
        let changes = await host.changes
        XCTAssertEqual(changes.compactMap { $0.url?.path }, ["/api/resource-mode", "/api/pause-heavy", "/api/resume-heavy"])
        let bodies = try changes.map { try JSONDecoder().decode([String: String].self, from: XCTUnwrap($0.httpBody)) }
        XCTAssertEqual(bodies, [["mode": "performance"], [:], [:]])
    }

    @MainActor
    func testAcceptedChangeRequiresAFreshMatchingDashboardBeforeUnlocking() async throws {
        let host = ResourceHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let current = try XCTUnwrap(model.resourceControls)
        await host.respond(.staleClock)
        await model.changeResources(.mode(.quiet), from: current)
        XCTAssertTrue(model.awaitingResources)
        XCTAssertFalse(model.canChangeResources)
        XCTAssertEqual(model.resourceControls?.settings.mode, .balanced)
        await model.changeResources(.mode(.quiet), from: current)
        let attempts = await host.changes
        XCTAssertEqual(attempts.count, 1)
        await host.advanceClock()
        await model.refresh()
        XCTAssertTrue(model.canChangeResources)
        XCTAssertFalse(model.awaitingResources)
        let quiet = try XCTUnwrap(model.resourceControls)
        XCTAssertEqual(quiet.settings.mode, .quiet)
        await host.respond(.ignored)
        await model.changeResources(.ownerPause(true), from: quiet)
        XCTAssertNotNil(model.resourceIssue)
        XCTAssertEqual(model.resourceControls?.settings.pausedHeavy, false)
        XCTAssertTrue(model.canChangeResources)
    }

    @MainActor
    func testDenialFromAnEarlierPairingCannotDisconnectOrControlTheNewHost() async throws {
        let host = ResourceHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let original = try XCTUnwrap(model.resourceControls)
        await host.respond(.denied, hold: true)
        let first = Task { await model.changeResources(.mode(.quiet), from: original) }
        for _ in 0..<200 {
            if await host.waiting { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        let waiting = await host.waiting
        model.disconnect()
        await model.pair(link.replacingOccurrences(of: "pc.", with: "second."))
        await host.release()
        await first.value
        await model.changeResources(.ownerPause(true), from: original)
        XCTAssertTrue(waiting)
        XCTAssertEqual(model.host, "second.example.test")
        XCTAssertTrue(model.online)
        XCTAssertNil(model.alert)
        XCTAssertNil(model.resourceIssue)
        XCTAssertFalse(model.awaitingResources)
        let attempts = await host.changes
        XCTAssertEqual(attempts.count, 1)
    }

    @MainActor
    func testUnsupportedResourcesNeverInventControlsOrBreakChat() async {
        let older = Workspace(vault: MemoryVault(), transport: FixtureHost())
        await older.pair(link)
        XCTAssertNil(older.resourceControls)
        XCTAssertFalse(older.canChangeResources)
        XCTAssertTrue(older.online)
        let future = ResourceHost()
        await future.offer(mode: "future")
        let model = Workspace(vault: MemoryVault(), transport: future)
        await model.pair(link)
        XCTAssertNil(model.resourceControls)
        XCTAssertTrue(model.online)
    }

    @MainActor
    func testResourceSettingsPreviewUsesTheNarrowSettingsWidth() async throws {
        _ = NSApplication.shared
        let host = ResourceHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let box = CGRect(x: 0, y: 0, width: 420, height: 194)
        for (language, paused, dark) in [("en", false, true), ("de", false, false), ("ar", true, true)] {
            await host.offer(mode: "performance", paused: paused)
            await model.refresh()
            let words = Words(language)
            let panel = VStack { ResourceSettingsView(model: model) }
                .environment(\.words, words)
                .environment(\.colorScheme, dark ? .dark : .light)
                .environment(\.layoutDirection, words.choice.rtl ? .rightToLeft : .leftToRight)
                .padding(28).frame(width: box.width, height: box.height)
                .background(Palette(dark: dark).surface)
            let root = NSHostingView(rootView: panel)
            let window = NSWindow(contentRect: box, styleMask: .borderless, backing: .buffered, defer: false)
            window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
            window.contentView = root
            defer { window.contentView = nil }
            root.frame = box
            root.layoutSubtreeIfNeeded()
            try await Task.sleep(for: .milliseconds(200))
            root.layoutSubtreeIfNeeded()
            root.displayIfNeeded()
            let bitmap = try XCTUnwrap(root.bitmapImageRepForCachingDisplay(in: box))
            root.cacheDisplay(in: box, to: bitmap)
            let png = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
            XCTAssertGreaterThan(png.count, 3_000)
            if let folder = ProcessInfo.processInfo.environment["ANTON_SCREENSHOTS"] {
                let output = URL(fileURLWithPath: folder, isDirectory: true)
                try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
                try png.write(to: output.appendingPathComponent("resources-\(language).png"), options: .atomic)
            }
        }
    }
}
