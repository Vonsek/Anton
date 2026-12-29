import AppKit
import JarvisKit
import SwiftUI
import XCTest
@testable import AntonMac

/// Invented conversations whose waiting items a test can change.
private actor DeskHost: HostTransport {
    private var needs = ""
    private var answer = "Ready"
    private var project = "harbor"
    private var failure: URLError.Code?
    private(set) var allowed = [String]()
    private(set) var retries = [URLRequest]()
    private var afterRetry = ""
    func replaceOnRetry(with need: String) { afterRetry = need }
    func wait(_ needs: String...) { self.needs = needs.joined(separator: ",") }
    func reply(_ text: String) { answer = text }
    func group(_ name: String) { project = name }
    func fail(_ code: URLError.Code?) { failure = code }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        if let failure { throw URLError(failure) }
        if request.url?.path == "/api/retry" {
            retries.append(request)
            needs = afterRetry
            afterRetry = ""
            return (200, Data(#"{"ok":true}"#.utf8))
        }
        if request.url?.path == "/api/decide" {
            struct Decision: Decodable { let id: String, allow: Bool }
            let decision = try JSONDecoder().decode(Decision.self, from: request.httpBody ?? Data())
            if decision.allow { allowed.append(decision.id) }
            return (200, Data(#"{"ok":true}"#.utf8))
        }
        guard request.url?.path == "/api/state" else {
            return (200, Data(#"{"ok":true,"id":"t1","launched":true,"messages":[]}"#.utf8))
        }
        let text = String(decoding: try JSONEncoder().encode(answer), as: UTF8.self)
        let place = project.isEmpty ? "null" : "\"\(project)\""
        return (200, Data("""
        {"jarvis_team":"home","needs":[\(needs)],"now":1750000009000,"teams":[
          {"id":"home","jarvis":true,"launched":true,"thread":false},
          {"id":"t1","name":"Compare the tide tables","launched":true,"thread":true,"project":\(place),"lead_busy":true,"last":{"from":"user","text":"Go","at":9}},
          {"id":"t2","name":"Plan the ferry trip","launched":true,"thread":true,"unread":1,"last":{"from":"Anton","text":"Nine","at":8}},
          {"id":"t3","name":"Paint the lamp room","launched":true,"thread":true,"project":"lighthouse","last":{"from":"Anton","text":"Done","at":7}},
          {"id":"t4","name":"Check the harbor clock","launched":true,"thread":true,"project":\(place),"last":{"from":"Anton","text":"Done","at":6}},
          {"id":"p","name":"Atlas","launched":true,"thread":false}
        ],"jarvis":[{"id":"a","from":"user","to":"Anton","text":"How do I read the **tide** table?","at":1750000000000},
                    {"id":"b","from":"Anton","to":"user","text":\(text),"at":1750000001000}]}
        """.utf8))
    }
}

@MainActor
private final class Board: NoticeBoard {
    var shown = [Notice](), removed = [String](), count = 0, asked = 0, visible = true
    func ask() async -> Bool { asked += 1; return true }
    func previews() async -> Bool { visible }
    func show(_ notice: Notice) async { shown.append(notice) }
    func remove(_ ids: [String]) { removed += ids }
    func badge(_ count: Int) { self.count = count }
}

/// Only the pasteboard of a drag matters here.
private final class Drag: NSObject, NSDraggingInfo {
    let draggingPasteboard: NSPasteboard
    init(_ board: NSPasteboard) { draggingPasteboard = board }
    var draggingDestinationWindow: NSWindow? { nil }
    var draggingSourceOperationMask: NSDragOperation { .copy }
    var draggingLocation: NSPoint { .zero }
    var draggedImageLocation: NSPoint { .zero }
    var draggedImage: NSImage? { nil }
    var draggingSource: Any? { nil }
    var draggingSequenceNumber: Int { 1 }
    var draggingFormation: NSDraggingFormation = .default
    var animatesToDestination = false
    var numberOfValidItemsForDrop = 1
    var springLoadingHighlight: NSSpringLoadingHighlight { .none }
    func slideDraggedImage(to screenPoint: NSPoint) {}
    func resetSpringLoading() {}
    func enumerateDraggingItems(options: NSDraggingItemEnumerationOptions, for view: NSView?, classes: [AnyClass],
                                searchOptions: [NSPasteboard.ReadingOptionKey: Any],
                                using block: @escaping (NSDraggingItem, Int, UnsafeMutablePointer<ObjCBool>) -> Void) {}
}

/// The card that asks for approval, as a conversation shows it.
private struct RequestCard: View {
    @ObservedObject var model: Workspace
    var body: some View {
        if let request = model.approval { PermissionView(request: request, model: model) }
    }
}

/// Gets clicks like the window in front, although the test process is not the active app.
private final class FrontWindow: NSWindow {
    override var canBecomeKey: Bool { true }
    override var isKeyWindow: Bool { true }
}

final class DesktopUseTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)
    private let answer = """
    # Reading the table
    Each row is **one day**. Follow these steps:

    - Find the date
    - Add one hour in *summer*

    1. High water comes first
    2. Low water is six hours later

    ## Example
    ```swift
    let high = tide.first { $0.level > 2.4 }
    print(high?.time ?? "none", terminator: " is the first high water of the day in the harbor by the old lighthouse\\n")
    ```
    Use `--month 3` for March.
    """

    private func need(_ kind: String, team: String = "t2", at: Int, detail: String = "The ferry leaves at nine.") -> String {
        switch kind {
        case "approve": return #"{"kind":"approve","at":\#(at),"perm":{"id":"ask","team":"\#(team)","member":"m","tool":"terminalen","detail":"\#(detail)","at":\#(at)}}"#
        case "fix": return #"{"kind":"fix","team":"\#(team)","member":"m","detail":"\#(detail)","at":\#(at)}"#
        default: return #"{"kind":"reply","team":"\#(team)","from":"Anton","detail":"\#(detail)","count":1,"at":\#(at)}"#
        }
    }

    @MainActor
    private func paired(_ host: DeskHost) async -> Workspace {
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertTrue(model.paired)
        return model
    }

    @MainActor
    private func settings(_ on: Bool = true) throws -> UserDefaults {
        let name = "anton-tests-" + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        defaults.set(on, forKey: Attention.setting)
        return defaults
    }

    // MARK: Notifications

    @MainActor
    func testOnlySomethingNewIsAnnouncedAndOnlyOnce() async throws {
        let host = DeskHost(), board = Board()
        let attention = Attention(board: board, defaults: try settings())
        await host.wait(need("reply", at: 10))
        let model = await paired(host)
        func look(watching: Bool = false) async {
            await model.refresh()
            await attention.update(model, watching: watching, words: Words("en"))
        }
        await look()
        XCTAssertTrue(board.shown.isEmpty, "a reply from before the start is not news")
        XCTAssertEqual(board.count, 1)
        await host.wait(need("reply", at: 20))
        await look()
        await look()
        XCTAssertEqual(board.shown.map(\.body), ["The ferry leaves at nine."])
        XCTAssertEqual(board.shown.first?.title, "Plan the ferry trip")
        XCTAssertEqual(board.shown.first?.chat, .team("t2"))
        await host.wait()
        await look()
        XCTAssertEqual(board.count, 0)
        XCTAssertEqual(board.removed, ["reply-t2"], "a reply read on another device leaves Notification Center")
        await host.wait(need("reply", at: 20))
        await look()
        XCTAssertEqual(board.shown.count, 1, "the same reply can be listed again after a restart on Windows")
        await host.wait(need("reply", at: 30))
        await look(watching: true)
        await look()
        XCTAssertEqual(board.shown.count, 1, "the owner was looking when it arrived")
        XCTAssertEqual(board.count, 1)
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(board.asked, 1)
        model.disconnect()
        await attention.update(model, watching: false, words: Words("en"))
        XCTAssertEqual(board.count, 0)
        await host.wait(need("reply", at: 40))
        await model.pair(link)
        await attention.update(model, watching: false, words: Words("en"))
        XCTAssertEqual(board.shown.count, 1, "a new pairing starts silently too")
    }

    @MainActor
    func testTheTextNamesTheReasonButNeverAnApprovedCommandOrAHiddenPreview() async throws {
        let host = DeskHost(), board = Board()
        let attention = Attention(board: board, defaults: try settings())
        let model = await paired(host)
        await attention.update(model, watching: false, words: Words("en"))
        await host.wait(need("approve", at: 10, detail: "delete the chart"), need("fix", team: "home", at: 11, detail: "The model limit is reached"))
        await model.refresh()
        await attention.update(model, watching: false, words: Words("en"))
        XCTAssertEqual(board.shown.map(\.body), ["Waiting for approval", "The model limit is reached"])
        XCTAssertEqual(board.shown.last?.chat, .jarvis)
        XCTAssertEqual(board.count, 2)

        board.shown = []
        board.visible = false
        await host.wait(need("fix", team: "t1", at: 20, detail: "The model limit is reached"), need("reply", at: 21))
        await model.refresh()
        await attention.update(model, watching: false, words: Words("sv"))
        XCTAssertEqual(board.shown.map(\.title), ["Anton", "Anton"])
        XCTAssertEqual(board.shown.map(\.body), ["Behöver dig", "Nytt svar"])
    }

    @MainActor
    func testSwitchedOffNotificationsStillCountInTheDock() async throws {
        let host = DeskHost(), board = Board()
        let attention = Attention(board: board, defaults: try settings(false))
        let model = await paired(host)
        await attention.update(model, watching: false, words: Words("en"))
        await host.wait(need("reply", at: 10))
        await model.refresh()
        await attention.update(model, watching: false, words: Words("en"))
        XCTAssertTrue(board.shown.isEmpty)
        XCTAssertEqual(board.asked, 0)
        XCTAssertEqual(board.count, 1)
    }

    @MainActor
    func testClosingTheWindowKeepsAntonRunningAndTheDockOpensItAgain() {
        let app = NSApplication.shared, background = Background()
        var opened = 0
        Background.onShow { opened += 1 }
        XCTAssertFalse(background.applicationShouldTerminateAfterLastWindowClosed(app))
        _ = background.applicationShouldHandleReopen(app, hasVisibleWindows: true)
        XCTAssertEqual(opened, 0)
        _ = background.applicationShouldHandleReopen(app, hasVisibleWindows: false)
        XCTAssertEqual(opened, 1)
        XCTAssertEqual(Background.pace(watching: true, failures: 0), 2)
        XCTAssertEqual(Background.pace(watching: false, failures: 0), 20)
        XCTAssertEqual(Background.pace(watching: false, failures: 50), 60)
        XCTAssertEqual(Background.pace(watching: true, failures: 50), 15)
        XCTAssertEqual(Background.pace(watching: true, failures: 1, refused: true), 30)
        XCTAssertEqual(Background.pace(watching: false, failures: 1, refused: true), 60)
    }

    @MainActor
    func testTheFirstStartFollowsTheMacAndALaterChoiceStays() throws {
        let defaults = try settings()
        defer { Background.prepare(defaults, preferred: ["en"]) }
        Background.prepare(defaults, preferred: ["sv-SE", "en-US"])
        XCTAssertEqual(defaults.string(forKey: "language"), "sv")
        defaults.set("de", forKey: "language")
        Background.prepare(defaults, preferred: ["sv-SE"])
        XCTAssertEqual(defaults.string(forKey: "language"), "de")
    }

    // MARK: Answers

    @MainActor
    func testAnAnswerShowsHeadingsListsAndCode() async throws {
        let host = DeskHost()
        await host.reply(answer)
        let model = await paired(host)
        for (name, language, dark) in [("answer", "en", false), ("answer-dark", "sv", true), ("answer-rtl", "ar", false)] {
            _ = try await picture(Desktop(model: model), language: language, dark: dark, save: name)
        }
        let size = CGSize(width: 500, height: 160)
        let heading = try await picture(MessageBody(text: "## Tide", mine: false), size: size)
        let plain = try await picture(MessageBody(text: "Tide", mine: false), size: size)
        let typed = try await picture(MessageBody(text: "## Tide", mine: true), size: size)
        XCTAssertNotEqual(heading, plain)
        XCTAssertNotEqual(heading, typed, "the owner's own text stays as typed")
        let link = try await picture(MessageBody(text: "[Tide](#anton-direct-1a2b3c)", mine: false), size: size)
        XCTAssertNotEqual(link, plain, "a link to a conversation is visible")
    }

    @MainActor
    func testTheCodeButtonCopiesOnlyTheCode() async throws {
        let size = CGSize(width: 420, height: 90)
        let window = self.window(MessageBody(text: "```\nlet tide = 2\n```", mine: false), size: size, front: true)
        defer { window.close() }
        window.orderFrontRegardless()
        try await settle(window)
        XCTAssertTrue(MessageBody.copy("before"))
        // The block fills the width and is centered in the height, with its button at the right.
        for y in stride(from: 10.0, through: 80, by: 10) {
            try await click(window, CGPoint(x: size.width - 20, y: y))
            if NSPasteboard.general.string(forType: .string) != "before" { break }
        }
        let hit = window.contentView?.hitTest(CGPoint(x: size.width - 20, y: size.height / 2))
        XCTAssertEqual(NSPasteboard.general.string(forType: .string), "let tide = 2",
                       "clicked \(hit.map { "\(type(of: $0)) \($0.gestureRecognizers)" } ?? "nothing")")
    }

    @MainActor
    func testImmediateSecondClickCannotRetryAReplacementAtTheSamePosition() async throws {
        let first = need("fix", team: "home", at: 1200)
        for paused in [false, true] {
            let host = DeskHost()
            await host.wait(first)
            let next = paused ? first.replacingOccurrences(of: #""fix""#, with: #""paused""#)
                              : need("fix", team: "home", at: 1215)
            await host.replaceOnRetry(with: next)
            let model = await paired(host)
            let original = try XCTUnwrap(model.directInterruption)
            let window = self.window(Conversation(model: model), size: CGSize(width: 700, height: 500), front: true)
            defer { window.close() }
            window.orderFrontRegardless()
            try await settle(window)
            try await Task.sleep(for: .milliseconds(600))
            // Locate the first button at the right edge of the conversation banner.
            var hit: CGPoint?
            for y in stride(from: 490.0, through: 410, by: -8) where hit == nil {
                let point = CGPoint(x: 615, y: y)
                try await click(window, point)
                if await host.retries.count == 1 { hit = point }
            }
            let point = try XCTUnwrap(hit)
            let replacement = try XCTUnwrap(model.directInterruption)
            XCTAssertNotEqual(original, replacement)
            XCTAssertEqual(replacement.paused, paused)
            XCTAssertFalse(model.working)
            window.contentView?.layoutSubtreeIfNeeded()
            try await click(window, point)
            let early = await host.retries
            XCTAssertEqual(early.count, 1)
            XCTAssertEqual(model.directInterruption, replacement)
            try await Task.sleep(for: .milliseconds(600))
            try await click(window, point)
            let late = await host.retries
            XCTAssertEqual(late.count, 2)
            struct Body: Decodable { let at: Int64; let member: String; let paused: Bool? }
            let body = try JSONDecoder().decode(Body.self, from: XCTUnwrap(late.last?.httpBody))
            XCTAssertEqual(body.member, "m")
            XCTAssertEqual(body.at, paused ? 1200 : 1215)
            XCTAssertEqual(body.paused == true, paused)
        }
    }

    @MainActor
    func testAPressMeantForOneRequestDoesNotAllowTheNext() async throws {
        func ask(_ id: String) -> String {
            #"{"kind":"approve","team":"home","at":10,"perm":{"id":"\#(id)","team":"home","member":"m","tool":"terminalen","detail":"tide","at":10}}"#
        }
        let host = DeskHost()
        await host.wait(ask("one"))
        let model = await paired(host)
        let window = self.window(RequestCard(model: model), size: CGSize(width: 420, height: 200), front: true)
        defer { window.close() }
        window.orderFrontRegardless()
        try await settle(window)
        try await Task.sleep(for: .milliseconds(600))
        // Allow is the first button from the left at the bottom of the card.
        var allow: CGPoint?
        for y in stride(from: 8.0, through: 192, by: 8) where allow == nil {
            try await click(window, CGPoint(x: 45, y: y))
            try await Task.sleep(for: .milliseconds(60))
            if await host.allowed == ["one"] { allow = CGPoint(x: 45, y: y) }
        }
        let point = try XCTUnwrap(allow, "Allow works once the request has been on screen")

        await host.wait(ask("two"))
        await model.refresh()
        XCTAssertEqual(model.approval?.id, "two")
        try await settle(window)
        try await Task.sleep(for: .milliseconds(600))
        await host.wait(ask("three"))
        await model.refresh()
        let changed = Date()
        try await Task.sleep(for: .milliseconds(30))
        window.contentView?.layoutSubtreeIfNeeded()
        try await click(window, point)
        let passed = Date().timeIntervalSince(changed)
        try await Task.sleep(for: .milliseconds(100))
        let early = await host.allowed
        XCTAssertEqual(early, ["one"], "the owner was reading another request \(passed) seconds ago")
        XCTAssertEqual(model.approval?.id, "three")

        try await Task.sleep(for: .milliseconds(700))
        try await click(window, point)
        try await Task.sleep(for: .milliseconds(200))
        let late = await host.allowed
        XCTAssertEqual(late, ["one", "three"])
    }

    @MainActor
    func testTheConversationScrollsWithThePointerOverWideCode() async throws {
        let wide = "```\n" + String(repeating: "tide ", count: 80) + "\n```\n"
        let window = self.window(ScrollView { MessageBody(text: wide + String(repeating: "Line\n", count: 60), mine: false) },
                                 size: CGSize(width: 420, height: 300))
        defer { window.close() }
        window.orderFrontRegardless()
        try await settle(window)
        let root = try XCTUnwrap(window.contentView)
        let page = try XCTUnwrap(find(NSScrollView.self, in: root))
        let code = try XCTUnwrap(find(NSScrollView.self, in: try XCTUnwrap(page.documentView)), "wide code scrolls sideways")
        let point = code.convert(CGPoint(x: code.bounds.midX, y: code.bounds.midY), to: nil)
        let wheel = try XCTUnwrap(CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: -60, wheel2: 0, wheel3: 0))
        let start = page.contentView.bounds.origin.y
        for _ in 0..<3 {
            root.hitTest(point)?.scrollWheel(with: try XCTUnwrap(NSEvent(cgEvent: wheel)))
            try await Task.sleep(for: .milliseconds(120))
        }
        XCTAssertNotEqual(page.contentView.bounds.origin.y, start)
    }

    @MainActor
    func testTheReasonForALostConnectionIsShown() async throws {
        var pictures = [Data]()
        for code in [URLError.Code.timedOut, .cannotFindHost] {
            let host = DeskHost()
            let model = await paired(host)
            await host.fail(code)
            await model.refresh()
            await model.refresh()
            XCTAssertFalse(model.online)
            pictures.append(try await picture(Desktop(model: model), save: pictures.isEmpty ? "offline" : nil))
        }
        XCTAssertNotEqual(pictures[0], pictures[1])
    }

    @MainActor
    func testTheSidebarGroupsThreadsByProject() async throws {
        let host = DeskHost()
        let model = await paired(host)
        XCTAssertEqual(model.state.threadGroups.map(\.project), [nil, "harbor", "lighthouse"])
        XCTAssertEqual(model.state.threadGroups.map(\.rows.count), [1, 2, 1])
        let grouped = try await picture(Desktop(model: model), save: "groups")
        await host.group("quay")
        await model.refresh()
        let renamed = try await picture(Desktop(model: model))
        XCTAssertNotEqual(grouped, renamed, "the project name is the heading of its threads")
    }

    // MARK: Files

    @MainActor
    func testOneDroppedFileIsAttachedAndOtherDropsAreExplained() async throws {
        let model = await paired(DeskHost())
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let chart = folder.appendingPathComponent("chart.txt"), notes = folder.appendingPathComponent("notes.txt")
        for file in [chart, notes] { try Data("tide".utf8).write(to: file) }

        let window = self.window(Conversation(model: model), size: CGSize(width: 700, height: 500))
        defer { window.close() }
        try await settle(window)
        let root = try XCTUnwrap(window.contentView)
        let catcher = try XCTUnwrap(find(CatcherView.self, in: root))
        XCTAssertEqual(catcher.convert(catcher.bounds, to: root), root.bounds, "a drop works anywhere in the conversation")
        XCTAssertFalse(root.hitTest(NSPoint(x: 300, y: 40)) is CatcherView, "clicks reach the composer")

        let board = NSPasteboard(name: .init("anton-tests-drop"))
        defer { board.releaseGlobally() }
        func drop(_ items: [NSPasteboardWriting]) -> Bool {
            board.clearContents()
            board.writeObjects(items)
            let drag = Drag(board)
            guard catcher.draggingEntered(drag) == .copy else { return false }
            defer { catcher.draggingEnded(drag) }
            return catcher.performDragOperation(drag)
        }
        XCTAssertTrue(drop([chart as NSURL]))
        XCTAssertEqual(model.draft.file?.standardizedFileURL, chart.standardizedFileURL)
        XCTAssertNil(model.alert)
        XCTAssertTrue(drop([chart as NSURL, notes as NSURL]))
        XCTAssertEqual(model.alert, "Share one file, image or link at a time.")
        XCTAssertEqual(model.draft.file?.lastPathComponent, "chart.txt")
        XCTAssertTrue(drop([notes as NSURL]))
        XCTAssertNil(model.alert)
        XCTAssertEqual(model.draft.file?.lastPathComponent, "notes.txt", "a new file replaces the earlier one")
        XCTAssertTrue(drop([folder as NSURL]))
        XCTAssertNotNil(model.alert)
        XCTAssertFalse(drop(["only text" as NSString]))
        model.edit(try XCTUnwrap(model.lines.first))
        XCTAssertFalse(drop([chart as NSURL]), "an edited message keeps its files")
        XCTAssertNil(model.draft.file)
    }

    @MainActor
    func testAPastedImageIsAttachedAndTextIsLeftToTheTextField() async throws {
        let model = await paired(DeskHost())
        let window = self.window(Conversation(model: model), size: CGSize(width: 700, height: 500))
        defer { window.close() }
        try await settle(window)
        let paste = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: .command, timestamp: 0, windowNumber: window.windowNumber,
            context: nil, characters: "v", charactersIgnoringModifiers: "v", isARepeat: false, keyCode: 9))
        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: 12, pixelsHigh: 8, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
            isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        let board = NSPasteboard.general

        board.clearContents()
        board.setString("Tide", forType: .string)
        board.setData(bitmap.tiffRepresentation, forType: .tiff)
        _ = window.performKeyEquivalent(with: paste)
        XCTAssertNil(model.draft.file, "copied text can carry a picture of itself")

        board.clearContents()
        board.setData(bitmap.tiffRepresentation, forType: .tiff)
        XCTAssertTrue(window.performKeyEquivalent(with: paste))
        let file = try XCTUnwrap(model.draft.file)
        XCTAssertEqual(file.lastPathComponent, "image.png")
        XCTAssertEqual(NSBitmapImageRep(data: try Data(contentsOf: file))?.pixelsWide, 12)
        _ = try await picture(Desktop(model: model), save: "attached")
        PastedImage.removeOld()
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
    }

    // MARK: Helpers

    @MainActor
    private func find<T: NSView>(_ kind: T.Type, in view: NSView) -> T? {
        if let view = view as? T { return view }
        for child in view.subviews { if let found = find(kind, in: child) { return found } }
        return nil
    }

    @MainActor
    private func window(_ view: some View, size: CGSize, language: String = "en", dark: Bool = false,
                        front: Bool = false) -> NSWindow {
        _ = NSApplication.shared
        let words = Words(language)
        let root = NSHostingView(rootView: view
            .environment(\.words, words)
            .environment(\.layoutDirection, words.choice.rtl ? .rightToLeft : .leftToRight)
            .environment(\.locale, Locale(identifier: language))
            .environment(\.colorScheme, dark ? .dark : .light)
            .frame(width: size.width, height: size.height)
            .background(Palette(dark: dark).surface))
        let frame = CGRect(origin: .zero, size: size)
        let window = front ? FrontWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
            : NSWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        window.contentView = root
        return window
    }

    @MainActor
    private func settle(_ window: NSWindow) async throws {
        window.contentView?.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(350))
        window.contentView?.layoutSubtreeIfNeeded()
        window.contentView?.displayIfNeeded()
    }

    /// Goes through the window, because SwiftUI's buttons listen with gesture recognizers.
    /// The release is queued first, so a view that waits for it cannot stop the test.
    @MainActor
    private func click(_ window: NSWindow, _ point: CGPoint) async throws {
        func event(_ kind: NSEvent.EventType) throws -> NSEvent {
            try XCTUnwrap(NSEvent.mouseEvent(
                with: kind, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
        }
        let app = NSApplication.shared
        app.postEvent(try event(.leftMouseUp), atStart: false)
        window.sendEvent(try event(.leftMouseDown))
        try await Task.sleep(for: .milliseconds(40))
        if let release = app.nextEvent(matching: .leftMouseUp, until: nil, inMode: .default, dequeue: true) {
            window.sendEvent(release)
        }
        try await Task.sleep(for: .milliseconds(40))
    }

    @MainActor
    private func picture(_ view: some View, size: CGSize = CGSize(width: 1120, height: 760), language: String = "en",
                         dark: Bool = false, save name: String? = nil) async throws -> Data {
        let window = self.window(view, size: size, language: language, dark: dark)
        defer { window.contentView = nil }
        try await settle(window)
        let root = try XCTUnwrap(window.contentView)
        let bitmap = try XCTUnwrap(root.bitmapImageRepForCachingDisplay(in: root.bounds))
        root.cacheDisplay(in: root.bounds, to: bitmap)
        let png = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        if let name, let folder = ProcessInfo.processInfo.environment["ANTON_SCREENSHOTS"] {
            let output = URL(fileURLWithPath: folder, isDirectory: true)
            try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            try png.write(to: output.appendingPathComponent(name + ".png"), options: .atomic)
        }
        return png
    }
}
