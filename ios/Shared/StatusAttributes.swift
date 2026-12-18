import Foundation
import JarvisKit
import ActivityKit

struct StatusAttributes: ActivityAttributes {
    typealias ContentState = PublicStatus
    static let kind = "AntonStatus"
    static var file: URL? {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: "group.org.antonlocal.app")?
            .appendingPathComponent("status-v1.json")
    }
}
