import AppKit
import JarvisKit
import SwiftUI
import XCTest
@testable import AntonMac

final class ConversationSearchTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)

    @MainActor
    func testSidebarExposesTheLocalizedConversationSearchControl() async throws {
        let first = try await sidebar(search: "Search conversations")
        let same = try await sidebar(search: "Search conversations")
        let changed = try await sidebar(search: "Find a message")
        XCTAssertTrue(first == same, "The sidebar comparison must exclude the animated header")
        XCTAssertTrue(first != changed, "The Mac sidebar has no visible localized conversation search control")
    }

    @MainActor
    private func sidebar(search: String) async throws -> Data {
        _ = NSApplication.shared
        let model = Workspace(vault: MemoryVault(), transport: FixtureHost())
        await model.pair(link)
        let catalog = LanguageCatalog(languages: [.init(id: "en", name: "English", rtl: false)],
                                      messages: ["Search conversations": [search]])
        let box = CGRect(x: 0, y: 0, width: 890, height: 610)
        let desktop = Desktop(model: model)
            .environment(\.words, Words("en", catalog: catalog))
            .environment(\.colorScheme, .dark)
            .frame(width: box.width, height: box.height)
        let root = NSHostingView(rootView: desktop)
        let window = NSWindow(contentRect: box, styleMask: .borderless, backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: .darkAqua)
        window.contentView = root
        defer { window.contentView = nil }
        root.frame = box
        root.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(260))
        root.layoutSubtreeIfNeeded()
        root.displayIfNeeded()
        let panel = CGRect(x: 0, y: root.isFlipped ? 76 : box.height - 316, width: 214, height: 240)
        let bitmap = try XCTUnwrap(root.bitmapImageRepForCachingDisplay(in: panel))
        root.cacheDisplay(in: panel, to: bitmap)
        let png = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        XCTAssertGreaterThan(png.count, 1_500)
        return png
    }
}
