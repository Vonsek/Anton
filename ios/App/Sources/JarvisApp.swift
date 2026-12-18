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
    @State private var model = AppModel()

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .tint(ChatPalette.action)
                .font(.custom("Manrope-Medium", size: 16, relativeTo: .body))
        }
    }
}

struct RootView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Group {
            if model.pairing == nil {
                PairingView()
            } else {
                ChatListView()
            }
        }
        .overlay(alignment: .bottom) { ToastView() }
        .onChange(of: scenePhase) { _, phase in
            // Poll only while the app is on screen.
            if phase == .active { model.startPolling() } else { model.stopPolling() }
        }
        .task { model.startPolling() }
    }
}
