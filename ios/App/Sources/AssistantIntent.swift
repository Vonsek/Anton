import AppIntents
import JarvisKit
import SwiftUI

@MainActor @Observable
final class ShortcutNavigation {
    static let shared = ShortcutNavigation()
    var route = AssistantShortcut()
}

struct OpenAssistantIntent: AppIntent {
    static let title: LocalizedStringResource = "Open the main conversation"
    static let openAppWhenRun = true

    @MainActor
    func perform() async throws -> some IntentResult {
        ShortcutNavigation.shared.route.request()
        return .result()
    }
}

struct AssistantShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: OpenAssistantIntent(),
            phrases: ["Talk to \(.applicationName)", "Prata med \(.applicationName)"],
            shortTitle: "Talk to Anton",
            systemImageName: "bubble.left"
        )
    }
}
