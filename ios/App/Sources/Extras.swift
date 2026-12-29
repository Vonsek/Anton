import Foundation

/// The widget and the share extension are optional. A sideloading tool can leave
/// them out or sign the app without the shared folders they need. Everything else
/// in the app works without them.
enum Extras {
    static let widget = embeds("AntonStatus") && StatusAttributes.file != nil
    static let sharing = embeds("AntonShare") && SharedDraft.available

    private static func embeds(_ name: String) -> Bool {
        guard let folder = Bundle.main.builtInPlugInsURL else { return false }
        return FileManager.default.fileExists(atPath: folder.appendingPathComponent(name + ".appex").path)
    }
}
