import SwiftUI

struct LanguageCatalog: Decodable {
    struct Choice: Decodable, Identifiable {
        let id: String
        let name: String
        let rtl: Bool
    }
    let languages: [Choice]
    let messages: [String: [String]]
    static let shared: LanguageCatalog = {
        do {
            let resource = try Assets.file("translations.json")
            let catalog = try JSONDecoder().decode(Self.self, from: Data(contentsOf: resource))
            guard catalog.languages.first?.id == "en",
                  catalog.messages.values.allSatisfy({ $0.count == catalog.languages.count }) else {
                throw CocoaError(.fileReadCorruptFile)
            }
            return catalog
        } catch {
            NSLog("Anton could not load its bundled language catalog. Using English.")
            return Self(languages: [Choice(id: "en", name: "English", rtl: false)], messages: [:])
        }
    }()
}

enum Assets {
    static func file(_ name: String) throws -> URL {
        if let bundled = Bundle.main.url(forResource: name, withExtension: nil) { return bundled }
        #if DEBUG
        let source = URL(fileURLWithPath: #filePath)
        let root = source.deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        return root.appendingPathComponent(name.hasSuffix(".json") ? "locales" : "assets")
            .appendingPathComponent(name)
        #else
        throw CocoaError(.fileNoSuchFile)
        #endif
    }
}

struct Words {
    private let catalog: LanguageCatalog
    private let index: Int
    var choice: LanguageCatalog.Choice { catalog.languages[index] }

    init(_ code: String, catalog: LanguageCatalog = .shared) {
        self.catalog = catalog
        index = catalog.languages.firstIndex(where: { $0.id == code }) ?? 0
    }

    /// The catalog language closest to the device's own preferences.
    static func closest(to preferred: [String] = Locale.preferredLanguages, catalog: LanguageCatalog = .shared) -> String {
        func primary(_ tag: String) -> Substring { tag.prefix { $0 != "-" && $0 != "_" } }
        for tag in preferred {
            if let match = catalog.languages.first(where: { primary($0.id) == primary(tag) }) { return match.id }
        }
        return "en"
    }

    func callAsFunction(_ key: String) -> String {
        guard let row = catalog.messages[key], row.indices.contains(index), !row[index].isEmpty
        else { return key }
        return row[index]
    }

    /// The host sends a few fixed phrases in Swedish whatever language is chosen,
    /// such as the name of a tool or why an agent stopped. Other text is unchanged.
    func host(_ text: String) -> String {
        guard let swedish = catalog.languages.firstIndex(where: { $0.id == "sv" }) else { return text }
        // Several keys can share one Swedish phrase. Pick the same one every time.
        let row = catalog.messages.values.filter { $0[swedish] == text }.min { ($0[0].count, $0[0]) < ($1[0].count, $1[0]) }
        return row?[index] ?? text
    }

    /// The tool of a request, as a heading.
    func tool(_ name: String) -> String {
        let shown = host(name)
        return shown.prefix(1).uppercased() + shown.dropFirst()
    }

    func knows(_ key: String) -> Bool { catalog.messages[key] != nil }

    func status(_ value: String?) -> String {
        switch value {
        case "off": return self("Stopped")
        case "error", "failed": return self("Error")
        case "working", "in_progress", "inprogress": return self("Working")
        case "missing": return self("Unavailable")
        case "paused": return self("Paused")
        case "waiting", "blocked": return self("Waiting")
        case "offline": return self("Offline")
        case "review": return self("In review")
        case "done": return self("Done")
        case "todo", "pending", "planned": return self("Planned")
        case "idle": return self("Ready")
        default: return value ?? ""
        }
    }
}

private enum WordsKey: EnvironmentKey {
    static let defaultValue = Words("en")
}

extension EnvironmentValues {
    var words: Words {
        get { self[WordsKey.self] }
        set { self[WordsKey.self] = newValue }
    }
}

struct LanguagePicker: View {
    @AppStorage("language") private var language = "en"
    @Environment(\.words) private var words
    var body: some View {
        Picker(words("Language"), selection: $language) {
            ForEach(LanguageCatalog.shared.languages) { item in
                Text(verbatim: item.name).tag(item.id)
            }
        }
        .fixedSize()
        .accessibilityLabel(words("Language"))
    }
}
