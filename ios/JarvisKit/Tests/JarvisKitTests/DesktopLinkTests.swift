import Foundation
@testable import JarvisKit
import XCTest

final class DesktopLinkTests: XCTestCase {
    let key = String(repeating: "a", count: 64)

    func testWindowsLinkGoesIntoHeaderOnly() throws {
        let link = "https://pc.example.test/?k=\(key)"
        let device = try Pairing.desktopLink(address: link).get()
        XCTAssertEqual(device.baseURL.absoluteString, "https://pc.example.test")
        let request = API(pairing: device).state()
        XCTAssertEqual(request.url?.absoluteString, "https://pc.example.test/api/state")
        XCTAssertEqual(request.value(forHTTPHeaderField: "X-Jarvis-Key"), key)
        XCTAssertFalse(request.url?.absoluteString.contains(key) ?? true)
    }

    func testRejectsPlainTextAndAmbiguousLinks() {
        for template in [
            "http://pc.example.test/?k=", "https://owner@pc.example.test/?k=",
            "https://pc.example.test/path?k=", "https://pc.example.test/?k=short&k=",
            "https://pc.example.test/?other=1&k=", "https://pc.example.test/?k=\(key)#",
            "pc.example.test/?k="
        ] {
            XCTAssertThrowsError(try Pairing.desktopLink(address: template + key).get(),
                                 "Only a single HTTPS pairing link from Windows is valid")
        }
    }
}
