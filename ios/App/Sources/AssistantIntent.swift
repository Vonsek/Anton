import AppIntents
import JarvisKit
import SwiftUI

@MainActor @Observable
final class ShortcutNavigation {
    static let shared = ShortcutNavigation()
    var route = AssistantShortcut()
}

struct OpenAssistantIntent: AppIntent {
    static let title: LocalizedStringResource = "Öppna huvudchatten"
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
            phrases: ["Prata med \(.applicationName)", "Öppna huvudchatten i \(.applicationName)"],
            shortTitle: "Prata med Anton",
            systemImageName: "bubble.left"
        )
    }
}
