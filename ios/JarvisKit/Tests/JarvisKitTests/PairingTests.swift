import XCTest
@testable import JarvisKit

final class PairingTests: XCTestCase {
    let key = String(repeating: "ab12", count: 16)

    func parse(_ address: String, _ key: String = "") -> Pairing? {
        try? Pairing.parse(address: address, key: key).get()
    }

    func error(_ address: String, _ key: String = "") -> PairingError? {
        if case .failure(let e) = Pairing.parse(address: address, key: key) { return e }
        return nil
    }

    func testTheQRLinkFromTheDesktopHoldsAddressAndKey() {
        let p = parse("https://pc.tail1234.ts.net/?k=\(key)")
        XCTAssertEqual(p?.baseURL.absoluteString, "https://pc.tail1234.ts.net")
        XCTAssertEqual(p?.key, key)
        XCTAssertEqual(p?.displayAddress, "pc.tail1234.ts.net")
    }

    func testTheLinkKeyWinsOverTheTypedOne() {
        XCTAssertEqual(parse("https://pc.ts.net/?k=\(key)", "something-else-entirely-xx")?.key, key)
    }

    func testTypedAddressAndKey() {
        let p = parse("  pc.tail1234.ts.net  ", "  \(key)\n")
        XCTAssertEqual(p?.baseURL.absoluteString, "https://pc.tail1234.ts.net", "Tailscale names default to https")
        XCTAssertEqual(p?.key, key)
    }

    func testLocalAddressesDefaultToHTTP() {
        XCTAssertEqual(parse("192.168.1.20:8787", key)?.baseURL.absoluteString, "http://192.168.1.20:8787")
        XCTAssertEqual(parse("100.101.102.103", key)?.baseURL.absoluteString, "http://100.101.102.103")
        XCTAssertEqual(parse("datorn.local:8787", key)?.baseURL.absoluteString, "http://datorn.local:8787")
        XCTAssertEqual(parse("datorn", key)?.baseURL.absoluteString, "http://datorn")
    }

    func testExplicitSchemeAndTrailingSlashes() {
        XCTAssertEqual(parse("HTTPS://PC.ts.net///", key)?.baseURL.absoluteString, "https://PC.ts.net")
        XCTAssertEqual(parse("http://pc.ts.net:8080/", key)?.baseURL.absoluteString, "http://pc.ts.net:8080")
    }

    func testBadInput() {
        XCTAssertEqual(error(""), .missingAddress)
        XCTAssertEqual(error("   "), .missingAddress)
        XCTAssertEqual(error("pc.ts.net"), .missingKey)
        XCTAssertEqual(error("pc.ts.net", "short"), .badKey)
        XCTAssertEqual(error("pc.ts.net", "has spaces in the key ok?"), .badKey)
        XCTAssertEqual(error("ftp://pc.ts.net", key), .badAddress)
        XCTAssertEqual(error("https://", key), .badAddress)
        XCTAssertFalse(PairingError.badKey.message.isEmpty)
    }

    func testKeyRules() {
        XCTAssertTrue(Pairing.isValidKey(key))
        XCTAssertTrue(Pairing.isValidKey("abc_def-ghi_jkl-mno_pq"))
        XCTAssertFalse(Pairing.isValidKey("åäöåäöåäöåäöåäöåäöåäöåäö"))
        XCTAssertFalse(Pairing.isValidKey(String(repeating: "a", count: 19)))
    }

    func testPairingRoundTripsThroughCodable() throws {
        let p = try XCTUnwrap(parse("https://pc.ts.net/?k=\(key)"))
        let back = try JSONDecoder().decode(Pairing.self, from: JSONEncoder().encode(p))
        XCTAssertEqual(back, p)
    }
}
