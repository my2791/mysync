import ActivityKit
import SwiftUI
import WidgetKit

@main
struct ImportWidget: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: ImportAttributes.self) { context in
            VStack(alignment: .leading, spacing: 8) {
                Label("Importing folder", systemImage: "folder.badge.plus").font(.headline)
                status(context)
            }
            .padding()
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    Label("Importing folder", systemImage: "folder.badge.plus").font(.headline)
                }
                DynamicIslandExpandedRegion(.bottom) { status(context) }
            } compactLeading: {
                Image(systemName: "folder.badge.plus").foregroundStyle(.mint)
            } compactTrailing: {
                if context.isStale { Image(systemName: "pause.fill") }
                else { Text(context.state.fraction, format: .percent.precision(.fractionLength(0))).monospacedDigit() }
            } minimal: {
                Image(systemName: "folder.badge.plus").foregroundStyle(.mint)
            }
        }
    }

    private func status(_ context: ActivityViewContext<ImportAttributes>) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            ProgressView(value: context.state.fraction).tint(.mint)
            Text(context.isStale ? "Open myfiles to check progress" : context.state.detail)
                .font(.subheadline).foregroundStyle(.secondary)
        }
    }
}
