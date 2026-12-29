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

        let projectFailure = app.buttons["retry.4d5e6f708192.5e6f708192a3"]
        reveal(projectFailure)
        XCTAssertEqual(projectFailure.label, "Try again")
        press(projectFailure)
        XCTAssertTrue(projectFailure.waitForNonExistence(timeout: 15))
        let pausedLead = app.buttons["retry.4d5e6f708192.f10000000001"]
        reveal(pausedLead)
        XCTAssertEqual(pausedLead.label, "Continue", "Retrying the tester left the lead paused")

        // The question shortcut opens the same chat and also includes the thread title.
        let tide = app.buttons["thread.harbor.anton-direct-1a2b3c4d5e6f"]
        reveal(tide)
        XCTAssertTrue(tide.isHittable, "the project row is reachable")
        XCTAssertTrue(tide.label.contains("Compare the tide tables"), "the row includes the thread title")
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

        let memoryMap = app.buttons["Memory map"]
        XCTAssertTrue(memoryMap.waitForExistence(timeout: 10))
        press(memoryMap)
        XCTAssertTrue(app.staticTexts["Message 3"].waitForExistence(timeout: 10), "the latest source opens first")
        let sourceNode = app.buttons["Message 1, Memories 1"]
        XCTAssertTrue(sourceNode.waitForExistence(timeout: 10))
        XCTAssertFalse(sourceNode.isSelected)
        sourceNode.tap()
        let note = app.staticTexts["the tide tables"]
        XCTAssertTrue(note.waitForExistence(timeout: 10))
        XCTAssertTrue(sourceNode.isSelected)
        XCTAssertTrue(app.staticTexts["Message 1"].exists)
        let openMessage = app.buttons["Open message"]
        if !openMessage.isHittable { app.swipeUp() }
        XCTAssertTrue(note.isHittable, "the selected card shows the saved text")
        XCTAssertTrue(openMessage.isHittable)
        shot("12-memory")
        openMessage.tap()
        XCTAssertTrue(openMessage.waitForNonExistence(timeout: 10))
        let source = any("Can you check the tide tables?")
        XCTAssertTrue(source.waitForExistence(timeout: 10))
        XCTAssertTrue(source.isHittable, "the original question is visible without manually scrolling")
        shot("13-source")

        app.navigationBars.buttons.firstMatch.tap()
        let review = app.buttons["review.anton-direct-3c4d5e6f7081"]
        reveal(review)
        XCTAssertEqual(review.label, "Open chat")
        press(review)
        XCTAssertTrue(any("Check the ferry departure.").waitForExistence(timeout: 15))
        XCTAssertTrue(any("Some steps may already be complete.").waitForExistence(timeout: 10))
        let retry = app.buttons["Try again"]
        XCTAssertTrue(retry.waitForExistence(timeout: 10), "Opening the chat did not retry the work")
        press(retry)
        XCTAssertTrue(retry.waitForNonExistence(timeout: 15))

        app.navigationBars.buttons.firstMatch.tap()
        let search = app.searchFields.firstMatch
        for _ in 0..<8 {
            if search.exists && search.isHittable { break }
            app.swipeDown(velocity: .slow)
        }
        XCTAssertTrue(search.isHittable)
        search.tap()
        search.typeText("spring tide")
        let hit = app.buttons.matching(NSPredicate(format: "label CONTAINS %@ AND label CONTAINS %@",
                                                   "Compare the tide tables", "Include the spring tide too.")).firstMatch
        XCTAssertTrue(hit.waitForExistence(timeout: 15))
        shot("14-search")
        hit.tap()
        XCTAssertTrue(hit.waitForNonExistence(timeout: 15))
        let latest = app.buttons["Latest message"]
        XCTAssertTrue(latest.waitForExistence(timeout: 15))
        XCTAssertTrue(thread.waitForExistence(timeout: 10), "the earlier reply belongs to the original tide thread")
        XCTAssertTrue(any("Include the spring tide too.").isHittable)
        XCTAssertTrue(memoryMap.exists)
        XCTAssertFalse(memoryMap.isEnabled, "the live map stays unavailable while reading history")
        XCTAssertFalse(any("See you at nine").exists, "the search page ends at the exact match")
        shot("15-history")
        latest.tap()
        XCTAssertTrue(any("See you at nine").waitForExistence(timeout: 15), "the newer send is in this thread")
        shot("16-latest")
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
