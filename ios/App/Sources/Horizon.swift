import AVFoundation
import SwiftUI
import JarvisKit

/// One silent player for the visible header. Message history uses the poster.
private final class DiskView: UIView {
    private let queue = AVQueuePlayer()
    private let video = AVPlayerLayer()
    private var looper: AVPlayerLooper?

    override init(frame: CGRect) {
        super.init(frame: frame)
        guard let source = Bundle.main.url(forResource: "glod", withExtension: "mp4") else { return }
        queue.isMuted = true
        queue.preventsDisplaySleepDuringVideoPlayback = false
        video.player = queue
        video.videoGravity = .resizeAspect
        layer.addSublayer(video)
        looper = AVPlayerLooper(player: queue, templateItem: AVPlayerItem(url: source))
    }

    required init?(coder: NSCoder) { nil }

    override func layoutSubviews() {
        super.layoutSubviews()
        video.frame = bounds
    }

    func play(at speed: Float) {
        guard looper != nil else { return }
        if queue.rate != speed { queue.rate = speed }
    }

    func stop() { queue.pause() }
}

private struct DiskLoop: UIViewRepresentable {
    let speed: Float
    func makeUIView(context: Context) -> DiskView { DiskView(frame: .zero) }
    func updateUIView(_ view: DiskView, context: Context) { view.play(at: speed) }
    static func dismantleUIView(_ view: DiskView, coordinator: ()) { view.stop() }
}

struct GlodPoster: View {
    // Image("glod-poster") only looks in the asset catalog, and this is a file in the bundle.
    private static let still = UIImage(named: "glod-poster.png") ?? UIImage()

    var body: some View {
        Image(uiImage: Self.still)
            .resizable()
            .aspectRatio(1.25, contentMode: .fit)
            .accessibilityHidden(true)
    }
}

/// Reuse the still as a light mask. The movie and poster have the same orbit,
/// so no second video decoder is needed for alpha. Keep the pupil opaque.
struct DiskMask: View {
    var body: some View {
        GeometryReader { geo in
            let diameter = geo.size.width * 0.365
            ZStack {
                GlodPoster().luminanceToAlpha()
                Circle().fill(.black)
                    .frame(width: diameter, height: diameter)
                    .blur(radius: geo.size.width * 0.012)
            }
            .frame(width: geo.size.width, height: geo.size.height)
        }
    }
}

struct Horizon: View {
    @Environment(AppModel.self) private var model
    @EnvironmentObject private var desk: Workspace
    @Environment(\.words) private var words
    @Environment(\.accessibilityReduceMotion) private var reduced
    @Environment(\.scenePhase) private var scene
    var compact = false

    private var phase: String {
        if model.isRecording { return "Lyssnar" }
        if model.isTranscribing { return "Analyserar" }
        guard let snapshot = desk.state.snapshot else { return "Redo" }
        if snapshot.needs.contains(where: { $0.kind == .approve }) { return "Väntar på dig" }
        if let action = snapshot.jarvisSummary?.phase ?? snapshot.teams.compactMap(\.phase).first {
            return action
        }
        if snapshot.teams.contains(where: { $0.leadBusy }) { return "Tänker" }
        return snapshot.needs.contains(where: { $0.kind == .fix }) ? "Fel" : "Redo"
    }

    private var phaseLabel: String {
        switch phase {
        case "Lyssnar": return words("Listening")
        case "Analyserar": return words("Analyzing")
        case "Söker": return words("Searching")
        case "Tänker": return words("Thinking…")
        case "Arbetar": return words("Working")
        case "Kontrollerar": return words("Checking")
        case "Väntar på dig": return words("Waiting")
        case "Fel": return words("Error")
        default: return words("Ready")
        }
    }

    private var hue: Double {
        switch phase {
        case "Lyssnar": return 146
        case "Analyserar": return 190
        case "Söker": return 232
        case "Tänker": return 211
        case "Arbetar": return -12
        case "Kontrollerar": return 109
        case "Väntar på dig": return 14
        case "Fel": return -26
        default: return 0
        }
    }

    var body: some View {
        let moving = !reduced && scene == .active
        let metering = moving && model.isRecording
        TimelineView(.animation(minimumInterval: 1.0 / 24, paused: !metering)) { _ in
            GlodPoster()
                .overlay {
                    if moving {
                        DiskLoop(speed: phase == "Redo" ? 1 : phase == "Väntar på dig" ? 0.68 : 1.36)
                    }
                }
                .mask { DiskMask() }
                .hueRotation(.degrees(hue))
                .animation(reduced ? nil : .easeInOut(duration: 0.5), value: hue)
                .scaleEffect(metering ? 1 + 0.12 * model.recordingLevel() : 1)
        }
        .frame(maxWidth: compact ? 62 : 410)
        .accessibilityValue(phaseLabel)
    }
}
