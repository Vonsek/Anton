import ActivityKit
import SwiftUI
import WidgetKit
import JarvisKit

private struct StatusEntry: TimelineEntry {
    var date: Date
    var value: PublicStatus?
}

private struct StatusProvider: TimelineProvider {
    func placeholder(in context: Context) -> StatusEntry { StatusEntry(date: .now) }

    private func latest() -> StatusEntry {
        guard let url = StatusAttributes.file, FileManager.default.fileExists(atPath: url.path) else {
            return StatusEntry(date: .now)
        }
        do {
            let value = try JSONDecoder().decode(PublicStatus.self, from: Data(contentsOf: url))
            return StatusEntry(date: .now, value: value)
        } catch {
            return StatusEntry(date: .now)
        }
    }

    func getSnapshot(in context: Context, completion: @escaping (StatusEntry) -> Void) {
        completion(latest())
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<StatusEntry>) -> Void) {
        completion(Timeline(entries: [latest()], policy: .never))
    }
}

private struct StatusCard: View {
    let value: PublicStatus?
    // Extensions cannot read the app's own choice, so they follow the phone.
    private let words = Words(Words.closest())
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label("Anton", systemImage: "circle.hexagongrid").font(.headline).foregroundStyle(.orange)
            if let value {
                Text(words("{count} working").replacingOccurrences(of: "{count}", with: "\(value.working)")).font(.title3.bold())
                Text(words("{count} waiting for you").replacingOccurrences(of: "{count}", with: "\(value.needs)")).font(.subheadline)
                (Text(words("Updated") + " · ") + Text(value.at, style: .relative))
                    .font(.caption2).foregroundStyle(.secondary)
            } else {
                Text(words("Turn on the widget in Anton's settings.")).font(.caption)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .environment(\.locale, Locale(identifier: words.choice.id))
        .environment(\.layoutDirection, words.choice.rtl ? .rightToLeft : .leftToRight)
        .privacySensitive()
    }
}

private struct HomeStatus: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: StatusAttributes.kind, provider: StatusProvider()) { entry in
            StatusCard(value: entry.value).containerBackground(.background, for: .widget)
        }
        .configurationDisplayName("Anton")
        .description(Words(Words.closest())("The latest confirmed status from your computer."))
        .supportedFamilies([.systemSmall, .systemMedium])
    }
}

private struct LiveStatus: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: StatusAttributes.self) { context in
            StatusCard(value: context.state).padding()
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.center) { StatusCard(value: context.state) }
            } compactLeading: {
                Image(systemName: "circle.hexagongrid").foregroundStyle(.orange)
            } compactTrailing: {
                Text(context.isStale ? "–" : "\(context.state.working)").privacySensitive()
            } minimal: {
                Image(systemName: "circle.hexagongrid").foregroundStyle(.orange)
            }
        }
    }
}

@main
struct StatusWidgets: WidgetBundle {
    var body: some Widget { HomeStatus(); LiveStatus() }
}
