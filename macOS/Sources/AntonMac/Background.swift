import AppKit
import JarvisKit
import UserNotifications

/// Keeps Anton connected while its window is closed or behind other apps.
@MainActor
final class Background: NSObject, NSApplicationDelegate, UNUserNotificationCenterDelegate {
    static let model = Workspace(vault: MacKeychain(), transport: WindowsHost())
    static let attention = Attention(board: MacNotices())
    private static var showWindow: (() -> Void)?
    static func onShow(_ open: @escaping () -> Void) { showWindow = open }

    private var model: Workspace { Self.model }
    private var pause: Task<Void, Never>?
    private var wanted: ChatID?
    private var awake: NSObjectProtocol?

    /// The Mac's own language until the owner chooses another one.
    static func prepare(_ defaults: UserDefaults = .standard, preferred: [String] = Locale.preferredLanguages) {
        defaults.register(defaults: ["language": Words.closest(to: preferred), Attention.setting: true])
    }

    /// Seconds between two looks at Windows.
    static func pace(watching: Bool, failures: Int, refused: Bool = false) -> Int {
        // The computer has said no. Nothing changes until the owner turns access on there.
        if refused { return watching ? 30 : 60 }
        return watching ? min(15, 2 + failures * 2) : min(60, 20 + failures * 10)
    }

    private var watching: Bool {
        NSApp.isActive && NSApp.windows.contains { $0.isVisible && $0.canBecomeMain && !$0.isMiniaturized }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        UNUserNotificationCenter.current().delegate = self
        PastedImage.removeOld()
        // Without this, macOS stops the timer soon after the window is closed.
        awake = ProcessInfo.processInfo.beginActivity(options: .userInitiatedAllowingIdleSystemSleep, reason: "waiting for replies")
        Task {
            await model.restore()
            while true { await look() }
        }
    }

    private func look() async {
        await model.refresh()
        await openWanted()
        let words = Words(UserDefaults.standard.string(forKey: "language") ?? "en")
        await Self.attention.update(model, watching: watching, words: words)
        let seconds = Self.pace(watching: watching, failures: model.state.failures, refused: model.refusal != nil)
        let rest = Task { _ = try? await Task.sleep(for: .seconds(seconds)) }
        pause = rest
        await rest.value
    }

    func applicationDidBecomeActive(_ notification: Notification) { pause?.cancel() }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows visible: Bool) -> Bool {
        if !visible { Self.showWindow?() }
        return true
    }

    /// A notification can start Anton, before anything is loaded.
    private func openWanted() async {
        guard let chat = wanted, model.state.snapshot != nil else { return }
        wanted = nil
        await model.open(chat)
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
                                            withCompletionHandler completionHandler: @escaping () -> Void) {
        let team = response.notification.request.content.userInfo["team"] as? String
        Task { @MainActor in
            wanted = team.map { ChatID.team($0) } ?? .jarvis
            Self.showWindow?()
            NSApp.activate()
            await openWanted()
        }
        completionHandler()
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                                            withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        // Attention has already left out what the owner can see in the window.
        completionHandler([.banner, .list, .sound])
    }
}
