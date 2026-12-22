import XCTest
@testable import JarvisKit

final class APITests: XCTestCase {
    let api = API(pairing: Fixture.pairing)

    func body(_ r: URLRequest) throws -> [String: Any] {
        let data = try XCTUnwrap(r.httpBody)
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    func testEveryNewMessageCarriesItsOwnDeliveryID() throws {
        for chat in [ChatID.jarvis, .team("fixture")] {
            let first = api.say("Hello", to: chat)
            let second = api.say("Hello", to: chat)
            let key = try XCTUnwrap(first.value(forHTTPHeaderField: "Idempotency-Key"))
            let other = try XCTUnwrap(second.value(forHTTPHeaderField: "Idempotency-Key"))
            XCTAssertNotNil(UUID(uuidString: key))
            XCTAssertNotEqual(key, other)
            XCTAssertFalse(try XCTUnwrap(first.url).absoluteString.contains(key))
            XCTAssertEqual(try body(first)["text"] as? String, "Hello")
        }
    }

    func testRetriedMessagesReuseTheSpecifiedDeliveryID() {
        let delivery = UUID()
        for chat in [ChatID.jarvis, .team("fixture")] {
            let request = api.say("Hello", to: chat, files: ["photo.jpg"], deliveryID: delivery)
            XCTAssertEqual(request.value(forHTTPHeaderField: "Idempotency-Key"), delivery.uuidString)
        }
    }

    func testEveryRequestCarriesTheKeyInAHeaderNotTheURL() {
        let all = [api.state(), api.team("abc"), api.say("hej", to: .jarvis), api.read(team: "t"),
                   api.decide(permission: "p", allow: true), api.retry(member: "m"), api.start(team: "t"),
                   api.voice(wav: Data([1, 2]))]
        for r in all {
            XCTAssertEqual(r.value(forHTTPHeaderField: "X-Jarvis-Key"), Fixture.key)
            XCTAssertFalse(r.url!.absoluteString.contains(Fixture.key), "the key never goes in the URL")
        }
    }

    func testEditTargetsOriginalMessageAndIncludesPriorValue() throws {
        let line = try JSONDecoder().decode(ChatLine.self, from: Data(#"{"id":"u1","from":"user","text":"old","at":1}"#.utf8))
        XCTAssertEqual(line.id, "u1")
        let request = api.edit(.jarvis, id: try XCTUnwrap(line.id), expected: line.text, text: "new")
        XCTAssertEqual(request.url?.path, "/api/edit")
        XCTAssertEqual(request.value(forHTTPHeaderField: "X-Jarvis-Key"), Fixture.key)
        let content = try JSONDecoder().decode([String:String].self, from: XCTUnwrap(request.httpBody))
        XCTAssertEqual(content, ["team":"jarvis", "id":"u1", "expected":"old", "text":"new"])
    }

    func testSharedFileGoesToAssistantWithHeaderAndExplicitPath() throws {
        let bytes = Data([1, 2, 3])
        let request = api.upload(bytes, named: "a & b.png")
        XCTAssertEqual(request.url?.query, "name=a%20%26%20b.png")
        XCTAssertEqual(request.httpBody, bytes)
        XCTAssertEqual(request.value(forHTTPHeaderField: API.keyHeader), Fixture.key)
        let message = try body(api.say("", to: .jarvis, files: ["upload.png"]))
        XCTAssertEqual(message["files"] as? [String], ["upload.png"])
        XCTAssertNil(message["team"])
        XCTAssertNil(try body(api.say("Hej", to: .jarvis))["files"])
    }

    func testStateAndTeamURLs() {
        XCTAssertEqual(api.state().url?.absoluteString, "https://pc.example.ts.net/api/state")
        XCTAssertEqual(api.state().httpMethod, "GET")
        XCTAssertEqual(api.team("a1b2c3d4e5f6").url?.absoluteString, "https://pc.example.ts.net/api/team?id=a1b2c3d4e5f6")
        XCTAssertEqual(api.team("a b&c").url?.absoluteString, "https://pc.example.ts.net/api/team?id=a%20b%26c")
    }

    func testBaseURLWithPortAndPath() {
        let p = Pairing(baseURL: URL(string: "http://192.168.1.20:8787/jarvis")!, key: Fixture.key)
        XCTAssertEqual(API(pairing: p).state().url?.absoluteString, "http://192.168.1.20:8787/jarvis/api/state")
    }

    func testSayToJarvisSendsOnlyTheText() throws {
        let r = api.say("Gör knapparna större", to: .jarvis)
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.path, "/api/say")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Content-Type"), "application/json")
        let b = try body(r)
        XCTAssertEqual(b["text"] as? String, "Gör knapparna större")
        XCTAssertNil(b["team"], "no team means Jarvis on the desktop")
        XCTAssertNil(b["to"])
    }

    func testSayToATeamGoesToItsLead() throws {
        let b = try body(api.say("Bredda vägarna", to: .team("a1b2c3d4e5f6")))
        XCTAssertEqual(b["team"] as? String, "a1b2c3d4e5f6")
        XCTAssertEqual(b["to"] as? String, "lead")
    }

    func testProjectRetryIdentifiesTheDisplayedFailure() throws {
        for version: Int64 in [1776000000123, 1776000000138] {
            let json = #"{"id":"worker","status":"error","at":\#(version)}"#
            let member = try JarvisJSON.decoder.decode(MemberInfo.self, from: Data(json.utf8))
            let request = api.retry(member: member)
            XCTAssertEqual(request.url?.path, "/api/retry")
            XCTAssertEqual(try body(request)["member"] as? String, "worker")
            XCTAssertEqual(try body(request)["at"] as? Int64, version)
        }
    }

    func testProjectRetryOnAnOlderHostOmitsUnknownTime() throws {
        let json = #"{"id":"worker","status":"error"}"#
        let member = try JarvisJSON.decoder.decode(MemberInfo.self, from: Data(json.utf8))
        let request = api.retry(member: member)
        XCTAssertEqual(try body(request)["member"] as? String, "worker")
        XCTAssertNil(try body(request)["at"])
    }

    func testActions() throws {
        let d = api.decide(permission: "p1", allow: false)
        XCTAssertEqual(d.url?.path, "/api/decide")
        XCTAssertEqual(try body(d)["id"] as? String, "p1")
        XCTAssertEqual(try body(d)["allow"] as? Bool, false)
        XCTAssertEqual(try body(api.decide(permission: "p1", allow: true))["allow"] as? Bool, true)
        XCTAssertEqual(try body(api.retry(member: "m1"))["member"] as? String, "m1")
        XCTAssertEqual(api.read(team: "t1").url?.path, "/api/read")
        XCTAssertEqual(try body(api.read(team: "t1"))["team"] as? String, "t1")
        XCTAssertEqual(try body(api.start(team: "t1"))["team"] as? String, "t1")
    }

    func testVoiceUploadsRawWAV() {
        let wav = WAV.make(pcm: [0, 1, -1], sampleRate: 16000)
        let r = api.voice(wav: wav)
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.path, "/api/voice")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Content-Type"), "audio/wav")
        XCTAssertEqual(r.httpBody, wav)
        XCTAssertGreaterThanOrEqual(r.timeoutInterval, 60, "speech-to-text can take a while")
    }
}

final class ResponseTests: XCTestCase {
    func testStatusCodesBecomeReadableErrors() throws {
        XCTAssertThrowsError(try Response.check(status: 401, body: Data("<html>".utf8))) {
            XCTAssertEqual($0 as? JarvisError, .unauthorized)
            XCTAssertTrue(($0 as? JarvisError)?.needsPairing ?? false)
        }
        let off = "Mobilappen är avstängd i Jarvis (Inställningar › Kopplingar)."
        XCTAssertThrowsError(try Response.check(status: 403, body: Data(off.utf8))) {
            XCTAssertEqual($0 as? JarvisError, .switchedOff(off))
            XCTAssertEqual(($0 as? JarvisError)?.message, "The connection was refused. Check your settings on Windows.")
        }
        XCTAssertThrowsError(try Response.check(status: 400, body: Fixture.data("action-error"))) {
            XCTAssertEqual($0 as? JarvisError, .server("Skriv något först"))
        }
        XCTAssertThrowsError(try Response.check(status: 404, body: Data("Hittas inte".utf8))) {
            XCTAssertEqual($0 as? JarvisError, .badStatus(404))
        }
        XCTAssertNoThrow(try Response.check(status: 200, body: Data()))
    }

    func testGarbageIsADecodingError() {
        XCTAssertThrowsError(try Response.decode(JarvisState.self, status: 200, body: Data("nope".utf8))) {
            XCTAssertEqual($0 as? JarvisError, .decoding)
        }
    }

    func testPairingPointsAtTheCurrentDesktopApp() {
        XCTAssertEqual(PairingError.badKey.message, "This link is invalid. Copy a new link from Windows.")
    }

    func testNetworkErrorsAreExplained() {
        XCTAssertEqual(JarvisError.wrap(URLError(.timedOut)), .offline("The computer is not answering. Check that it is awake and Anton is running."))
        XCTAssertEqual(JarvisError.wrap(URLError(.cannotFindHost)), .offline("Cannot find the computer. Check that Tailscale is on."))
        XCTAssertEqual(JarvisError.wrap(JarvisError.unauthorized), .unauthorized)
        if case .offline = JarvisError.wrap(NSError(domain: "x", code: 1)) {} else { XCTFail("unknown errors count as offline") }
    }
}
