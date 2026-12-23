import XCTest

/// The installed app against the recorded host: pairing, threads by project, the
/// live line, a message and a decision. Every step leaves a screenshot.
@MainActor
final class PhoneFlowTests: XCTestCase {
    // By its ID the Simulator starts the app itself. Xcode's launcher can hang on a slow machine.
    private var app: XCUIApplication { XCUIApplication(bundleIdentifier: "org.antonlocal.app") }

    func testPairingThreadsMessagesAndDecisions() throws {
        guard let link = ProcessInfo.processInfo.environment["SAMPLE_LINK"] else { throw XCTSkip("No sample host") }
        continueAfterFailure = false
        let start = app
        start.launchArguments = ["-language", "en"]
        start.launch()
        let field = app.secureTextFields.firstMatch
        // A second attempt starts with the pairing from the first one.
        if field.waitForExistence(timeout: 30) {
            shot("1-pairing")
            reveal(field)
            field.tap()
            field.typeText(link + "\n")
        }

        let request = button("Show the whole request")
        XCTAssertTrue(request.waitForExistence(timeout: 30), "the paired app shows what waits for an answer")
        shot("2-start")
        let tide = button("Compare the tide tables")
        reveal(tide)
        XCTAssertTrue(app.staticTexts["harbor"].exists, "the thread is listed under its project")
        shot("3-threads")

        tide.tap()
        let live = button("Anton is running tests")
        XCTAssertTrue(live.waitForExistence(timeout: 15))
        live.tap()
        XCTAssertTrue(any("Editing tides.ts").waitForExistence(timeout: 10))
        shot("4-thread")

        let box = app.textViews.firstMatch.exists ? app.textViews.firstMatch : app.textFields.firstMatch
        box.tap()
        box.typeText("See you at nine")
        shot("5-writing")
        app.buttons["Send"].tap()
        XCTAssertTrue(any("See you at nine").waitForExistence(timeout: 15))
        XCTAssertFalse(any("Sending…").waitForExistence(timeout: 4), "the host confirmed the message")
        shot("6-sent")

        app.navigationBars.buttons.firstMatch.tap()
        reveal(request, up: false)
        request.tap()
        let allow = app.buttons["Allow"]
        XCTAssertTrue(allow.waitForExistence(timeout: 15))
        press(allow)
        XCTAssertTrue(any("--speed 3").waitForExistence(timeout: 15), "the next request is shown whole")
        shot("7-request")
        press(app.buttons["Deny"])
        XCTAssertTrue(allow.waitForNonExistence(timeout: 15))
        shot("8-answered")

        app.navigationBars.buttons.firstMatch.tap()
        let main = button("Open the main conversation")
        reveal(main, up: false)
        main.tap()
        XCTAssertTrue(any("I started a thread for the tide tables").waitForExistence(timeout: 15), "the main chat opens")
        shot("9-main-chat")
        XCTAssertTrue(any("tide --month 3").exists, "VoiceOver reads the code too, not only: " + any("I started a thread").label)

        // The bubble is one element for VoiceOver, so look for its link from the first line down.
        let answer = any("I started a thread for the tide tables"), thread = any("March matches the printed table")
        let corner = answer.coordinate(withNormalizedOffset: .zero), width = answer.frame.width
        for y in stride(from: 8.0, through: 92, by: 12) where !thread.exists {
            corner.withOffset(CGVector(dx: width * 0.6, dy: y)).tap()
            _ = thread.waitForExistence(timeout: 2)
        }
        XCTAssertTrue(thread.exists, "a name in an answer opens its thread")
        shot("10-linked")
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(answer.waitForExistence(timeout: 15), "Back returns to the chat with the link")
        shot("11-back")
    }

    /// The buttons of a request wait for a moment, so that a tap never lands on the next one.
    private func press(_ element: XCUIElement) {
        let ready = expectation(for: NSPredicate(format: "isEnabled == true"), evaluatedWith: element)
        wait(for: [ready], timeout: 10)
        element.tap()
    }

    private func button(_ text: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
    }

    private func any(_ text: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
    }

    /// A row behind the composer or the title bar counts as hittable, so compare its place too.
    private func reveal(_ element: XCUIElement, up: Bool = true) {
        let height = app.frame.height
        for _ in 0..<12 {
            if element.exists, element.isHittable, (height * 0.13...height * 0.72).contains(element.frame.midY) { return }
            up ? app.swipeUp(velocity: .slow) : app.swipeDown(velocity: .slow)
        }
    }

    private func shot(_ name: String) {
        guard let folder = ProcessInfo.processInfo.environment["SCREENSHOTS"] else { return }
        let file = URL(fileURLWithPath: folder).appendingPathComponent("iphone-\(name).png")
        do { try XCUIScreen.main.screenshot().pngRepresentation.write(to: file) }
        catch { XCTFail("Could not write \(file.lastPathComponent)") }
    }
}
