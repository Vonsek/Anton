import SwiftUI
import UIKit

enum ChatPalette {
    private static func adaptive(_ light: UInt32, _ dark: UInt32) -> Color {
        Color(uiColor: UIColor { traits in
            let rgb = traits.userInterfaceStyle == .dark ? dark : light
            return UIColor(red: CGFloat(rgb >> 16) / 255,
                           green: CGFloat((rgb >> 8) & 255) / 255,
                           blue: CGFloat(rgb & 255) / 255, alpha: 1)
        })
    }

    static let paper = adaptive(0xF8F8FB, 0x090A0F)
    static let surface = adaptive(0xFFFFFF, 0x181922)
    static let bubble = adaptive(0xECECF2, 0x21222D)
    static let action = adaptive(0xAC4420, 0xFFAD84)
    static let onAction = adaptive(0xFFFFFF, 0x24160F)
    static let edge = adaptive(0x81818C, 0x757786)
}

@main
struct JarvisApp: App {
    @State private var model: AppModel
    @AppStorage("language") private var language = "en"
    private var words: Words { Words(language) }

    init() {
        // The phone's own language applies until the owner picks another one.
        UserDefaults.standard.register(defaults: ["language": Words.closest()])
        _model = State(initialValue: AppModel())
    }

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .environmentObject(model.desk)
                .environment(\.words, words)
                .environment(\.layoutDirection, words.choice.rtl ? .rightToLeft : .leftToRight)
                .environment(\.locale, Locale(identifier: words.choice.id))
                .tint(ChatPalette.action)
                .font(.custom("Manrope-Medium", size: 16, relativeTo: .body))
        }
        .backgroundTask(.appRefresh(AttentionNotifier.task)) { [model] in
            await model.checkInBackground()
        }
    }
}

struct RootView: View {
    @Environment(AppModel.self) private var model
    @EnvironmentObject private var desk: Workspace
    @Environment(\.words) private var words
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Group {
            if desk.paired { ChatListView() } else { PairingView() }
        }
        .overlay(alignment: .bottom) { ToastView() }
        .task(id: scenePhase) {
            // Poll only while the app is on screen.
            if scenePhase == .active { await model.poll() }
        }
        .onChange(of: scenePhase) { _, phase in
            guard phase == .background else { return }
            model.speaker.stop()
            if desk.paired { model.attention.schedule() }
        }
        .onChange(of: desk.alert) { _, problem in
            guard let problem else { return }
            model.show(words(problem), error: true)
            desk.alert = nil
        }
        // Another computer can take the place of the first one without a disconnect between them.
        .onChange(of: desk.service?.api.pairing.baseURL, initial: true) { _, computer in
            model.connected(to: computer)
        }
    }
}
