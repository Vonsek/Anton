import Foundation
import XCTest
@testable import JarvisKit

enum Fixture {
    static func data(_ name: String) throws -> Data {
        let url = try XCTUnwrap(Bundle.module.url(forResource: name, withExtension: "json", subdirectory: "Fixtures"), "missing fixture \(name)")
        return try Data(contentsOf: url)
    }

    static func state(_ name: String = "state") throws -> JarvisState {
        try Response.decode(JarvisState.self, status: 200, body: data(name))
    }

    static func team(_ name: String = "team") throws -> TeamDetail {
        try Response.decode(TeamDetail.self, status: 200, body: data(name))
    }

    static let key = "testkeytestkeytestkeytestkey0000"
    static let pairing = Pairing(baseURL: URL(string: "https://pc.example.ts.net")!, key: key)
}
