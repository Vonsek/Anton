import AppKit
import JarvisKit
import SwiftUI
import XCTest
@testable import AntonMac

/// Neither the real host transport nor the Keychain is used in visual checks.
private struct PreviewHost: HostTransport {
    let welcome: Bool
    func load(_ request: URLRequest) async throws -> (Int, Data) {
        guard request.url?.path == "/api/state" else {
            return (200, Data(#"{"ok":true}"#.utf8))
        }
        let chat = welcome ? "[]" : """
        [
          {"id":"a","from":"user","text":"Kan vi ha betan redo till fredag?","at":1750000000000},
          {"id":"b","from":"Anton","text":"Vi har två tester kvar i kalendern. Om de går igenom i dag finns det tid för en sista provkörning på torsdag.\\n\\nJag följer upp båda och säger till om något blockerar oss.","at":1750000001000}
        ]
        """
        let data = """
        {"first_name":"Alex","jarvis_team":"home","teams":[
            {"id":"home","jarvis":true,"launched":true},
            {"id":"p","name":"Atlas","launched":true,"unread":2},
            {"id":"q","name":"Studio","launched":true},
            {"id":"s","name":"October","launched":false}
        ],"jarvis":\(chat)}
        """
        return (200, Data(data.utf8))
    }
}

final class DesktopRenderingTests: XCTestCase {
    @MainActor
    func testStillAvatarMatchesTheConversationBackground() async throws {
        _ = NSApplication.shared
        let box = CGRect(x: 0, y: 0, width: 100, height: 80)
        let view = Horizon(phase: nil, still: true)
            .frame(width: box.width, height: box.height)
            .background(Color.white)
        let root = NSHostingView(rootView: view)
        let window = NSWindow(contentRect: box, styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = root
        root.frame = box
        root.layoutSubtreeIfNeeded()
        _ = try await PlasmaStrip.shared.value
        try await Task.sleep(for: .milliseconds(200))
        root.layoutSubtreeIfNeeded()
        let bitmap = try XCTUnwrap(root.bitmapImageRepForCachingDisplay(in: box))
        root.cacheDisplay(in: box, to: bitmap)
        let corner = try XCTUnwrap(bitmap.colorAt(x: 1, y: 1)?.usingColorSpace(.sRGB))
        let pupil = try XCTUnwrap(bitmap.colorAt(x: bitmap.pixelsWide / 2, y: bitmap.pixelsHigh / 3)?.usingColorSpace(.sRGB))
        XCTAssertGreaterThan(corner.blueComponent, 0.95, "The avatar has an opaque rectangle")
        XCTAssertLessThan(pupil.redComponent, 0.7, "The still avatar is missing")
        window.contentView = nil
    }

    @MainActor
    func testDesktopTitleUsesItsBundledSerif() {
        _ = NSApplication.shared
        _ = Desktop(model: Workspace(vault: MemoryVault(), transport: PreviewHost(welcome: true)))
        let heading = NSFont(name: "InstrumentSerif-Italic", size: 43)
        XCTAssertEqual(heading?.fontName, "InstrumentSerif-Italic")
    }

    @MainActor
    func testPairingWelcomeAndConversationAreRenderable() async throws {
        _ = NSApplication.shared
        for (page, language, scheme) in [
            ("pair", "en", ColorScheme.light),
            ("welcome", "sv", ColorScheme.light),
            ("conversation", "sv", ColorScheme.dark),
            ("rtl", "ar", ColorScheme.dark)
        ] {
            let model = Workspace(vault: MemoryVault(), transport: PreviewHost(welcome: page != "conversation"))
            if page != "pair" {
                await model.pair("https://pc.example.test/?k=" + String(repeating: "a", count: 64))
                XCTAssertTrue(model.paired)
                XCTAssertEqual(model.lines.count, page == "conversation" ? 2 : 0)
            }
            let words = Words(language)
            XCTAssertEqual(words.choice.id, language)
            let size = CGSize(width: 1120, height: 760)
            let body = Desktop(model: model)
                .environment(\.words, words)
                .environment(\.layoutDirection, words.choice.rtl ? .rightToLeft : .leftToRight)
                .environment(\.locale, Locale(identifier: language))
                .environment(\.colorScheme, scheme)
                .frame(width: size.width, height: size.height)
            let root = NSHostingView(rootView: body)
            let bounds = CGRect(origin: .zero, size: size)
            let window = NSWindow(contentRect: bounds, styleMask: .borderless, backing: .buffered, defer: false)
            window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
            window.contentView = root
            root.frame = bounds
            root.layoutSubtreeIfNeeded()
            try await Task.sleep(for: .milliseconds(350))
            root.layoutSubtreeIfNeeded()
            root.displayIfNeeded()
            let image = try XCTUnwrap(root.bitmapImageRepForCachingDisplay(in: bounds))
            root.cacheDisplay(in: bounds, to: image)
            let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            XCTAssertGreaterThan(png.count, 15_000, "Blank screen for \(page)")
            if let folder = ProcessInfo.processInfo.environment["ANTON_SCREENSHOTS"] {
                let output = URL(fileURLWithPath: folder, isDirectory: true)
                try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
                try png.write(to: output.appendingPathComponent(page + ".png"), options: .atomic)
            }
            window.contentView = nil
        }
    }
}
