import SwiftUI

struct Horizon: View {
    let phase: String?
    var still = false
    @Environment(\.accessibilityReduceMotion) private var reduced
    @Environment(\.scenePhase) private var scene
    @State private var flow = PlasmaClock(origin: ProcessInfo.processInfo.systemUptime, speed: 1)
    @State private var strip: PlasmaStrip?
    @State private var unavailable = false

    private var activity: PlasmaPhase { PlasmaPhase(phase) }
    private var frozen: Bool { still || reduced || scene != .active }

    private static let poster: NSImage? = {
        do { return NSImage(contentsOf: try Assets.file("glod-poster.png")) }
        catch {
            NSLog("Could not load the still horizon.")
            return nil
        }
    }()

    var body: some View {
        Group {
            if let strip {
                if frozen {
                    frame(strip, at: 0)
                } else {
                    TimelineView(.animation(minimumInterval: 1.0 / 120)) { _ in
                        frame(strip, at: flow.position(at: ProcessInfo.processInfo.systemUptime))
                    }
                }
            } else if !unavailable {
                Color.clear
            } else if let poster = Self.poster {
                Image(nsImage: poster).resizable().scaledToFit()
                    .mask(EllipticalGradient(stops: [
                        .init(color: .white, location: 0.52),
                        .init(color: .clear, location: 1.0)
                    ], center: .center, endRadiusFraction: 0.5))
            } else {
                Image(systemName: "circle.hexagongrid").resizable().scaledToFit()
            }
        }
        .aspectRatio(1.25, contentMode: .fit)
        .onChange(of: activity, initial: true) { _, next in
            flow = flow.changingSpeed(to: next.speed, at: ProcessInfo.processInfo.systemUptime)
        }
        .task {
            // Thumbnails share the exact same alpha mask as the moving horizon.
            do { strip = try await PlasmaStrip.shared.value }
            catch {
                unavailable = true
                NSLog("Could not load the horizon animation. Using the still version.")
            }
        }
    }

    private func frame(_ strip: PlasmaStrip, at position: Double) -> some View {
        let index = Int(position)
        let fraction = position - Double(index)
        let tint = activity
        return Canvas { context, size in
            let rect = CGRect(origin: .zero, size: size)
            guard let first = strip.image(index: index, phase: tint) else { return }
            context.opacity = 1 - fraction
            context.draw(Image(decorative: first, scale: 1), in: rect)
            guard fraction > 0,
                  let second = strip.image(index: (index + 1) % PlasmaStrip.frames, phase: tint) else { return }
            context.blendMode = .plusLighter
            context.opacity = fraction
            context.draw(Image(decorative: second, scale: 1), in: rect)
        }
    }
}
